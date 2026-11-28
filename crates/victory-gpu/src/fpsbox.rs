//! Performance HUD drawn into the top-left corner of every presented frame.
//!
//! Draws two compact lines directly onto the swap chain's back buffer right
//! before `Present`:
//! - Line 1: FPS and frame time (`7.7 FPS | 129.9 MS`)
//! - Line 2: System CPU %, GPU busy %, and local VRAM (`CPU 58% | GPU 84% | VRAM 9.1/9.4G`)
//!
//! The title's own render target is untouched, so frame captures and readbacks
//! stay clean. Four fixed upload buffers are allocated once per `(format, scale)`
//! and cycled on 1 Hz telemetry updates (well beyond the 3 swap-chain back
//! buffers), so steady-state frames perform zero heap or D3D12 allocations and
//! only issue a single sub-millisecond `CopyTextureRegion`. On by default;
//! `VICTORY_FPS_COUNTER=0` disables it.

use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::Threading::GetSystemTimes;

/// Sentinel for `PACKED` before the first 1-second sample arrives.
const UNSET: u64 = u64::MAX;

/// Sentinel for unavailable PC latency measurement.
const LAT_UNKNOWN: u32 = u32::MAX;

/// Encoded sentinel for unavailable CPU/GPU percentage (7-bit field).
const PCT_UNKNOWN: u8 = 127;

/// Encoded sentinel for unavailable VRAM value in tenths of GiB (10-bit field).
const VRAM_UNKNOWN: u16 = 1023;

/// Number of pre-allocated ring buffers (>= swap chain back buffers + 1, with
/// extra headroom for 4 Hz shader-compilation counter updates).
const RING_SLOTS: usize = 8;

/// Maximum character columns reserved in each pre-allocated ring buffer.
const MAX_COLS: usize = 48;

/// Maximum text lines reserved in each pre-allocated ring buffer (2 telemetry
/// lines + optional shader compilation line).
const MAX_LINES: usize = 3;

const PAD: u32 = 3;
const GLYPH_W: u32 = 5;
const GLYPH_H: u32 = 7;
const COL_ADV: u32 = 6;
const LINE_GAP: u32 = 3;

/// Latest telemetry snapshot packed losslessly into one 64-bit word.
static PACKED: AtomicU64 = AtomicU64::new(UNSET);

/// Latest 1 Hz end-to-end PC latency in whole milliseconds (`LAT_UNKNOWN` if none).
static LATENCY_MS: AtomicU32 = AtomicU32::new(LAT_UNKNOWN);

/// Monotonic process clock for frame-start -> present latency sampling.
static EPOCH: OnceLock<Instant> = OnceLock::new();
static LAST_TITLE_PRESENT_US: AtomicU64 = AtomicU64::new(0);
static FRAME_TAG: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];
static FRAME_START_US: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];
static LAT_SUM_US: AtomicU64 = AtomicU64::new(0);
static LAT_COUNT: AtomicU64 = AtomicU64::new(0);

fn now_us() -> u64 {
    let origin = *EPOCH.get_or_init(Instant::now);
    origin.elapsed().as_micros() as u64
}

/// Records when the title finished CPU recording for `frame` and handed it to
/// the presentation queue; the previous call's timestamp approximates when CPU
/// work for `frame` began.
pub(crate) fn note_title_present(frame: u64) {
    if !on() {
        return;
    }
    let now = now_us();
    let prev = LAST_TITLE_PRESENT_US.swap(now, Ordering::Relaxed);
    // Guard against startup / long pauses (> 5 s) skewing the first sample.
    let start = if prev > 0 && now.saturating_sub(prev) < 5_000_000 {
        prev
    } else {
        now
    };
    let slot = (frame as usize) & 63;
    FRAME_START_US[slot].store(start, Ordering::Relaxed);
    FRAME_TAG[slot].store(frame, Ordering::Release);
}

/// Records when `frame` finished `IDXGISwapChain::Present` on the host, adding
/// its measured CPU-start-to-Present duration to the 1 Hz latency accumulator.
pub(crate) fn note_host_present(frame: u64) {
    if !on() {
        return;
    }
    let slot = (frame as usize) & 63;
    if FRAME_TAG[slot].load(Ordering::Acquire) != frame {
        return;
    }
    let start = FRAME_START_US[slot].load(Ordering::Relaxed);
    let dt = now_us().saturating_sub(start);
    if dt > 0 && dt < 5_000_000 {
        LAT_SUM_US.fetch_add(dt, Ordering::Relaxed);
        LAT_COUNT.fetch_add(1, Ordering::Relaxed);
    }
}

/// Computes end-to-end PC latency (ms) from measured CPU-start-to-Present time,
/// asynchronous GPU execution overlap (when `Present` returns ahead of GPU
/// completion), and DLSS Frame Generation real-frame pacing holdback
/// (`base_ms * (mult - 1) / mult`, i.e. `+0.5 * base_ms` for 2x FG).
fn compute_latency_ms(
    measured_present_ms: Option<f64>,
    base_ms: f64,
    gpu_busy: f64,
    async_gpu: bool,
    fg_mult: f64,
) -> Option<u32> {
    let cpu_to_present = measured_present_ms.unwrap_or(base_ms);
    if !cpu_to_present.is_finite() || cpu_to_present <= 0.0 {
        return None;
    }
    let gpu_ahead = if async_gpu && base_ms.is_finite() && base_ms > 0.0 && gpu_busy.is_finite() && gpu_busy >= 0.0 {
        (base_ms * (gpu_busy / 100.0)).clamp(0.0, base_ms)
    } else {
        0.0
    };
    let fg_holdback = if fg_mult > 1.0 && base_ms.is_finite() && base_ms > 0.0 {
        base_ms * ((fg_mult - 1.0) / fg_mult)
    } else {
        0.0
    };
    Some((cpu_to_present + gpu_ahead + fg_holdback).round().clamp(1.0, 9_999.0) as u32)
}

/// Previous `GetSystemTimes` sample `(idle, kernel, user)` for 1 Hz CPU %.
static PREV_CPU: Mutex<Option<(u64, u64, u64)>> = Mutex::new(None);

/// One second's telemetry snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stats {
    fps_tenths: u16,
    ms_tenths: u16,
    cpu_pct: u8,
    gpu_pct: u8,
    vram_used_dg: u16,
    vram_budget_dg: u16,
}

impl Stats {
    fn pack(self) -> u64 {
        let fps = u64::from(self.fps_tenths.min(9_999));
        let ms = u64::from(self.ms_tenths);
        let cpu = u64::from(self.cpu_pct.min(PCT_UNKNOWN));
        let gpu = u64::from(self.gpu_pct.min(PCT_UNKNOWN));
        let used = u64::from(self.vram_used_dg.min(VRAM_UNKNOWN));
        let budget = u64::from(self.vram_budget_dg.min(VRAM_UNKNOWN));
        fps | (ms << 14) | (cpu << 30) | (gpu << 37) | (used << 44) | (budget << 54)
    }

    fn unpack(bits: u64) -> Option<Self> {
        if bits == UNSET {
            return None;
        }
        Some(Self {
            fps_tenths: (bits & 0x3FFF) as u16,
            ms_tenths: ((bits >> 14) & 0xFFFF) as u16,
            cpu_pct: ((bits >> 30) & 0x7F) as u8,
            gpu_pct: ((bits >> 37) & 0x7F) as u8,
            vram_used_dg: ((bits >> 44) & 0x3FF) as u16,
            vram_budget_dg: ((bits >> 54) & 0x3FF) as u16,
        })
    }
}

/// Whether the overlay is drawn.
fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_FPS_COUNTER").is_none_or(|v| v != "0"))
}

fn filetime_u64(ft: FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

fn cpu_percent_delta(prev: (u64, u64, u64), cur: (u64, u64, u64)) -> u8 {
    let idle = cur.0.saturating_sub(prev.0);
    let kernel = cur.1.saturating_sub(prev.1);
    let user = cur.2.saturating_sub(prev.2);
    // Win32 `kernel` time includes `idle` time.
    let total = kernel.saturating_add(user);
    if total == 0 {
        return PCT_UNKNOWN;
    }
    let busy = total.saturating_sub(idle);
    ((busy.saturating_mul(100) + total / 2) / total).min(100) as u8
}

/// Samples host CPU utilization (0..=100%) across the interval since the
/// previous call using Win32 `GetSystemTimes` (~1 us, called once per second).
fn sample_cpu_pct() -> u8 {
    let (mut idle, mut kernel, mut user) = (
        FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 },
        FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 },
        FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 },
    );
    // SAFETY: plain pointers to stack-allocated FILETIME structs.
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return PCT_UNKNOWN;
    }
    let cur = (filetime_u64(idle), filetime_u64(kernel), filetime_u64(user));
    let mut prev = PREV_CPU.lock().unwrap_or_else(|e| e.into_inner());
    let pct = prev.map_or(PCT_UNKNOWN, |p| cpu_percent_delta(p, cur));
    *prev = Some(cur);
    pct
}

fn bytes_to_tenths_gib(bytes: u64) -> u16 {
    ((bytes.saturating_mul(10).saturating_add(1u64 << 29)) >> 30).min(u64::from(VRAM_UNKNOWN - 1)) as u16
}

/// Records the latest 1 Hz telemetry sample from the presenter's meter,
/// returning the computed end-to-end PC latency in milliseconds (when available).
pub(crate) fn record(
    fps: f64,
    ms: f64,
    base_ms: f64,
    fg_mult: f64,
    async_gpu: bool,
    gpu_busy: f64,
    video_memory: Option<[u64; 4]>,
) -> Option<u32> {
    let lat_sum = LAT_SUM_US.swap(0, Ordering::Relaxed);
    let lat_cnt = LAT_COUNT.swap(0, Ordering::Relaxed);
    let measured_ms = (lat_cnt > 0).then(|| lat_sum as f64 / lat_cnt as f64 / 1000.0);
    let latency = compute_latency_ms(measured_ms, base_ms, gpu_busy, async_gpu, fg_mult);
    {
        // For the run logs: the same latency the overlay shows, every 5 s.
        static SAID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        if let Some(lat) = latency
            && SAID.fetch_add(1, Ordering::Relaxed) % 5 == 0
        {
            tracing::info!(fps, base_ms, fg_mult, latency_ms = lat, "overlay latency");
        }
    }
    if !on() || !fps.is_finite() || fps < 0.0 {
        return latency;
    }
    let fps_tenths = (fps * 10.0).round().clamp(0.0, 9_999.0) as u16;
    let ms_tenths = if ms.is_finite() && ms >= 0.0 {
        (ms * 10.0).round().clamp(0.0, f64::from(u16::MAX)) as u16
    } else {
        0
    };
    let cpu_pct = sample_cpu_pct();
    let gpu_pct = if gpu_busy.is_finite() && gpu_busy >= 0.0 {
        gpu_busy.round().clamp(0.0, 100.0) as u8
    } else {
        PCT_UNKNOWN
    };
    let (vram_used_dg, vram_budget_dg) = match video_memory {
        Some([budget, used, ..]) if budget > 0 => {
            (bytes_to_tenths_gib(used), bytes_to_tenths_gib(budget))
        }
        _ => (VRAM_UNKNOWN, VRAM_UNKNOWN),
    };
    let stats = Stats {
        fps_tenths,
        ms_tenths,
        cpu_pct,
        gpu_pct,
        vram_used_dg,
        vram_budget_dg,
    };
    LATENCY_MS.store(latency.unwrap_or(LAT_UNKNOWN), Ordering::Relaxed);
    PACKED.store(stats.pack(), Ordering::Relaxed);
    latency
}

/// A glyph's seven rows, five dots each (bit 4 is the left one).
fn glyph(c: char) -> [u8; 7] {
    match c {
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111],
        '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        '.' => [0, 0, 0, 0, 0, 0b01100, 0b01100],
        ':' => [0, 0b01100, 0b01100, 0, 0b01100, 0b01100, 0],
        '/' => [0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000],
        '|' => [0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        '-' => [0, 0, 0, 0b11111, 0, 0, 0],
        '%' => [0b11001, 0b11010, 0b00010, 0b00100, 0b01000, 0b01011, 0b10011],
        '(' => [0b00010, 0b00100, 0b01000, 0b01000, 0b01000, 0b00100, 0b00010],
        ')' => [0b01000, 0b00100, 0b00010, 0b00010, 0b00010, 0b00100, 0b01000],
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'D' => [0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        'G' => [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        'N' => [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        'X' => [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001],
        _ => [0; 7],
    }
}

/// Formats the two HUD lines for `stats` using the current FG multiplier and latency.
fn format_lines(stats: Stats) -> (String, String) {
    let fg = crate::streamline::last_fg_multiplier();
    let fg_unfocused = fg < 2 && crate::streamline::fg_armed_without_focus();
    format_lines_with(
        stats,
        fg,
        fg_unfocused,
        LATENCY_MS.load(Ordering::Relaxed),
    )
}

fn format_lines_with(stats: Stats, fg: u32, fg_unfocused: bool, lat_ms: u32) -> (String, String) {
    let mut line1 = if fg >= 2 {
        format!(
            "{}.{} FPS ({fg}X FG) | {}.{} MS",
            stats.fps_tenths / 10,
            stats.fps_tenths % 10,
            stats.ms_tenths / 10,
            stats.ms_tenths % 10,
        )
    } else if fg_unfocused {
        format!(
            "{}.{} FPS (FG: NO FOCUS) | {}.{} MS",
            stats.fps_tenths / 10,
            stats.fps_tenths % 10,
            stats.ms_tenths / 10,
            stats.ms_tenths % 10,
        )
    } else {
        format!(
            "{}.{} FPS | {}.{} MS",
            stats.fps_tenths / 10,
            stats.fps_tenths % 10,
            stats.ms_tenths / 10,
            stats.ms_tenths % 10,
        )
    };
    if lat_ms < LAT_UNKNOWN {
        use std::fmt::Write as _;
        let _ = write!(line1, " | LAT {lat_ms}MS");
    }
    let cpu = if stats.cpu_pct <= 100 {
        format!("{}%", stats.cpu_pct)
    } else {
        "--".to_owned()
    };
    let gpu = if stats.gpu_pct <= 100 {
        format!("{}%", stats.gpu_pct)
    } else {
        "--".to_owned()
    };
    let vram = if stats.vram_used_dg < VRAM_UNKNOWN && stats.vram_budget_dg < VRAM_UNKNOWN {
        format!(
            "{}.{}/{}.{}G",
            stats.vram_used_dg / 10,
            stats.vram_used_dg % 10,
            stats.vram_budget_dg / 10,
            stats.vram_budget_dg % 10,
        )
    } else {
        "--".to_owned()
    };
    let line2 = format!("CPU {cpu} | GPU {gpu} | VRAM {vram}");
    (line1, line2)
}

/// Formats the optional shader-compilation status line while pipelines are
/// compiling in the background.
fn format_compile_line(waiting: u64, peak: u64) -> String {
    if peak >= waiting && peak > 0 {
        let pct = ((peak - waiting) * 100) / peak;
        format!("SHADERS: {waiting} LEFT ({pct}%)")
    } else {
        format!("SHADERS: {waiting} LEFT")
    }
}

/// Bytes a pixel of a swap chain format this layer presents in, or none.
fn pixel_bytes(format: DXGI_FORMAT) -> Option<usize> {
    match format {
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_R10G10B10A2_UNORM => Some(4),
        DXGI_FORMAT_R16G16B16A16_FLOAT => Some(8),
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum Tone {
    Bg,
    Border,
    Primary,
    Secondary,
    Alert,
}

/// Encodes one pixel of `format` for `tone`.
fn encode_pixel(format: DXGI_FORMAT, tone: Tone, out: &mut [u8]) {
    let (r, g, b): (f32, f32, f32) = match tone {
        Tone::Bg => (0.03, 0.03, 0.04),
        Tone::Border => (0.22, 0.24, 0.28),
        Tone::Primary => (1.0, 0.92, 0.16),
        Tone::Secondary => (0.86, 0.95, 1.0),
        Tone::Alert => (1.0, 0.62, 0.16),
    };
    let byte = |v: f32| (v * 255.0).round() as u8;
    match format {
        DXGI_FORMAT_R8G8B8A8_UNORM => out.copy_from_slice(&[byte(r), byte(g), byte(b), 255]),
        DXGI_FORMAT_B8G8R8A8_UNORM => out.copy_from_slice(&[byte(b), byte(g), byte(r), 255]),
        DXGI_FORMAT_R10G10B10A2_UNORM => {
            let ten = |v: f32| (v * 1023.0).round() as u32;
            out.copy_from_slice(&(ten(r) | ten(g) << 10 | ten(b) << 20 | 3 << 30).to_le_bytes());
        }
        _ => {
            for (i, v) in [r, g, b, 1.0].into_iter().enumerate() {
                out[i * 2..i * 2 + 2].copy_from_slice(&half(v).to_le_bytes());
            }
        }
    }
}

/// A value from 0 to 1 as a 16-bit float.
fn half(v: f32) -> u16 {
    let bits = v.clamp(0.0, 1.0).to_bits();
    if v <= 0.0 {
        return 0;
    }
    let exponent = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    if exponent <= 0 {
        return 0;
    }
    ((exponent as u32) << 10 | (bits >> 13) & 0x3FF) as u16
}

/// Pixel dimensions for an N-line HUD of `cols` characters at `scale`.
fn box_pixels(cols: usize, lines: usize, scale: u32) -> (u32, u32) {
    let cols = cols.clamp(1, MAX_COLS) as u32;
    let lines = lines.clamp(1, MAX_LINES) as u32;
    let dots_w = 2 * PAD + cols * COL_ADV - 1;
    let dots_h = 2 * PAD + lines * GLYPH_H + (lines - 1) * LINE_GAP;
    (dots_w * scale, dots_h * scale)
}

/// Rasterizes 1–3 `(text, tone)` lines directly into a mapped upload buffer of
/// stride `pitch`. Returns the active `(width, height)` in pixels.
fn rasterize_into(
    lines: &[(&str, Tone)],
    scale: u32,
    format: DXGI_FORMAT,
    bytes: usize,
    pitch: usize,
    out: &mut [u8],
) -> (u32, u32) {
    let cols = lines
        .iter()
        .map(|(text, _)| text.chars().count())
        .max()
        .unwrap_or(1)
        .clamp(1, MAX_COLS);
    let count = lines.len().clamp(1, MAX_LINES);
    let (w, h) = box_pixels(cols, count, scale);
    let mut bg = [0u8; 8];
    let mut border = [0u8; 8];
    let mut primary = [0u8; 8];
    let mut secondary = [0u8; 8];
    let mut alert = [0u8; 8];
    encode_pixel(format, Tone::Bg, &mut bg[..bytes]);
    encode_pixel(format, Tone::Border, &mut border[..bytes]);
    encode_pixel(format, Tone::Primary, &mut primary[..bytes]);
    encode_pixel(format, Tone::Secondary, &mut secondary[..bytes]);
    encode_pixel(format, Tone::Alert, &mut alert[..bytes]);

    // Fill background and a 1-dot outer frame.
    let border_px = scale as usize;
    let (wu, hu) = (w as usize, h as usize);
    for y in 0..hu {
        let row_start = y * pitch;
        let is_edge_y = y < border_px || y + border_px >= hu;
        for x in 0..wu {
            let color = if is_edge_y || x < border_px || x + border_px >= wu {
                &border[..bytes]
            } else {
                &bg[..bytes]
            };
            let at = row_start + x * bytes;
            out[at..at + bytes].copy_from_slice(color);
        }
    }

    // Paint all text lines.
    for (line_idx, &(text, tone)) in lines.iter().take(MAX_LINES).enumerate() {
        let color = match tone {
            Tone::Primary => &primary[..bytes],
            Tone::Secondary => &secondary[..bytes],
            Tone::Alert => &alert[..bytes],
            Tone::Bg => &bg[..bytes],
            Tone::Border => &border[..bytes],
        };
        let line_y_dot = PAD + line_idx as u32 * (GLYPH_H + LINE_GAP);
        for (i, c) in text.chars().take(MAX_COLS).enumerate() {
            let rows = glyph(c);
            for (row, bits) in rows.into_iter().enumerate() {
                if bits == 0 {
                    continue;
                }
                for col in 0..GLYPH_W {
                    if (bits >> (4 - col)) & 1 == 0 {
                        continue;
                    }
                    let x0 = (PAD + i as u32 * COL_ADV + col) * scale;
                    let y0 = (line_y_dot + row as u32) * scale;
                    for y in y0..y0 + scale {
                        let row_start = y as usize * pitch;
                        for x in x0..x0 + scale {
                            let at = row_start + x as usize * bytes;
                            out[at..at + bytes].copy_from_slice(color);
                        }
                    }
                }
            }
        }
    }

    (w, h)
}

/// One pre-allocated mapped upload buffer in the HUD ring.
struct RingSlot {
    buffer: ID3D12Resource,
    ptr: *mut u8,
}

// SAFETY: a free-threaded D3D12 upload buffer and its persistent mapped pointer,
// accessed strictly under `RING`.
unsafe impl Send for RingSlot {}

/// Fixed-capacity ring of pre-allocated HUD buffers for one `(format, scale)`.
struct Ring {
    format: DXGI_FORMAT,
    scale: u32,
    pitch: u32,
    slot_bytes: usize,
    slots: Vec<RingSlot>,
    active: usize,
    active_w: u32,
    active_h: u32,
    last_key: (u64, u64, u64, u32, u32),
    last_raster: Option<std::time::Instant>,
}

static RING: Mutex<Option<Ring>> = Mutex::new(None);

/// Copies the HUD box onto `back`, a back buffer of `width` by `height` pixels
/// of `format` that `list` holds as a copy's destination.
pub(crate) fn draw(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    (width, height, format): (u32, u32, DXGI_FORMAT),
) {
    if !on() {
        return;
    }
    let Some(bytes) = pixel_bytes(format) else {
        return;
    };
    let packed = PACKED.load(Ordering::Relaxed);
    let stats = Stats::unpack(packed);
    let (waiting, peak) = crate::pipeline::compile_progress();
    if stats.is_none() && waiting == 0 {
        return;
    }
    // Proportional scaling from 720p (2) through 1080p (2), 1440p (3), 4K (4).
    let scale = (height / 480).clamp(2, 6);
    let mut guard = RING.lock().unwrap_or_else(|e| e.into_inner());
    let need_alloc = guard
        .as_ref()
        .is_none_or(|r| r.format != format || r.scale != scale);
    if need_alloc {
        let (max_w, max_h) = box_pixels(MAX_COLS, MAX_LINES, scale);
        let pitch = (max_w as usize * bytes)
            .next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT as usize);
        let slot_bytes = pitch * max_h as usize;
        let mut slots = Vec::with_capacity(RING_SLOTS);
        for _ in 0..RING_SLOTS {
            let Some((buffer, ptr)) = host.shared_buffer(slot_bytes as u64) else {
                return;
            };
            slots.push(RingSlot { buffer, ptr });
        }
        *guard = Some(Ring {
            format,
            scale,
            pitch: pitch as u32,
            slot_bytes,
            slots,
            active: RING_SLOTS - 1,
            active_w: 0,
            active_h: 0,
            last_key: (UNSET, u64::MAX, u64::MAX, 0, LAT_UNKNOWN),
            last_raster: None,
        });
    }
    let Some(ring) = guard.as_mut() else {
        return;
    };
    let fg_mult = crate::streamline::last_fg_multiplier();
    let lat_ms = LATENCY_MS.load(Ordering::Relaxed);
    let key = (packed, waiting, if waiting > 0 { peak } else { 0 }, fg_mult, lat_ms);
    let due = ring.last_key != key
        && (ring.last_key.0 != packed
            || ring.last_key.3 != fg_mult
            || ring.last_key.4 != lat_ms
            || (waiting == 0 && ring.last_key.1 > 0)
            || ring.last_raster.is_none_or(|t| t.elapsed() >= std::time::Duration::from_millis(250)));
    if due {
        ring.active = (ring.active + 1) % ring.slots.len();
        let compile_line = (waiting > 0).then(|| format_compile_line(waiting, peak));
        let telemetry = stats.map(format_lines);
        let mut lines: Vec<(&str, Tone)> = Vec::with_capacity(MAX_LINES);
        if let Some((l1, l2)) = &telemetry {
            lines.push((l1.as_str(), Tone::Primary));
            lines.push((l2.as_str(), Tone::Secondary));
        }
        if let Some(c) = &compile_line {
            lines.push((c.as_str(), Tone::Alert));
        }
        let slot = &ring.slots[ring.active];
        // SAFETY: `slot.ptr` is the persistent mapping of `slot.buffer`, sized
        // `ring.slot_bytes`; `RING_SLOTS == 8` and updates are capped at 4 Hz.
        let out = unsafe { std::slice::from_raw_parts_mut(slot.ptr, ring.slot_bytes) };
        let (aw, ah) = rasterize_into(
            &lines,
            scale,
            format,
            bytes,
            ring.pitch as usize,
            out,
        );
        ring.active_w = aw;
        ring.active_h = ah;
        ring.last_key = key;
        ring.last_raster = Some(std::time::Instant::now());
    }
    let margin = 4 * scale;
    if ring.active_w == 0
        || ring.active_h == 0
        || ring.active_w + 2 * margin > width
        || ring.active_h + 2 * margin > height
    {
        return;
    }
    let slot = &ring.slots[ring.active];
    // SAFETY: an open copy list; `back` is in `COPY_DEST` and the active box
    // fits within both `back` and `slot.buffer` (`active_w <= max_w`,
    // `active_h <= max_h`, `pitch` aligned to 256 bytes).
    unsafe {
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&slot.buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: format,
                        Width: ring.active_w,
                        Height: ring.active_h,
                        Depth: 1,
                        RowPitch: ring.pitch,
                    },
                },
            },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(back),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        list.CopyTextureRegion(&to, margin, margin, 0, &from, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_pack_and_unpack_losslessly() {
        let s = Stats {
            fps_tenths: 103,
            ms_tenths: 971,
            cpu_pct: 64,
            gpu_pct: 88,
            vram_used_dg: 91,
            vram_budget_dg: 94,
        };
        let packed = s.pack();
        assert_ne!(packed, UNSET);
        assert_eq!(Stats::unpack(packed), Some(s));
        assert_eq!(Stats::unpack(UNSET), None);
    }

    #[test]
    fn hud_lines_format_all_metrics_and_placeholders() {
        let full = Stats {
            fps_tenths: 77,
            ms_tenths: 1299,
            cpu_pct: 58,
            gpu_pct: 84,
            vram_used_dg: 91,
            vram_budget_dg: 94,
        };
        let (l1, l2) = format_lines_with(full, 1, false, LAT_UNKNOWN);
        assert_eq!(l1, "7.7 FPS | 129.9 MS");
        assert_eq!(l2, "CPU 58% | GPU 84% | VRAM 9.1/9.4G");
        assert!(l1.len() <= MAX_COLS && l2.len() <= MAX_COLS);

        let (l1_fg, _) = format_lines_with(
            Stats {
                fps_tenths: 284,
                ms_tenths: 352,
                ..full
            },
            2,
            false,
            142,
        );
        assert_eq!(l1_fg, "28.4 FPS (2X FG) | 35.2 MS | LAT 142MS");
        assert!(l1_fg.len() <= MAX_COLS);

        let (l1_nofocus, _) = format_lines_with(full, 1, true, 95);
        assert_eq!(l1_nofocus, "7.7 FPS (FG: NO FOCUS) | 129.9 MS | LAT 95MS");
        assert!(l1_nofocus.len() <= MAX_COLS);

        let (l1_lat, _) = format_lines_with(full, 1, false, 95);
        assert_eq!(l1_lat, "7.7 FPS | 129.9 MS | LAT 95MS");
        assert!(l1_lat.len() <= MAX_COLS);

        // Latency calculation: base pipeline + async GPU overlap + 2x FG holdback.
        assert_eq!(compute_latency_ms(Some(80.0), 70.0, 50.0, true, 1.0), Some(115));
        assert_eq!(compute_latency_ms(Some(80.0), 70.0, 50.0, true, 2.0), Some(150));
        assert_eq!(compute_latency_ms(Some(80.0), 70.0, 50.0, false, 1.0), Some(80));

        let partial = Stats {
            fps_tenths: 300,
            ms_tenths: 333,
            cpu_pct: PCT_UNKNOWN,
            gpu_pct: 100,
            vram_used_dg: VRAM_UNKNOWN,
            vram_budget_dg: VRAM_UNKNOWN,
        };
        let (l1, l2) = format_lines_with(partial, 1, false, LAT_UNKNOWN);
        assert_eq!(l1, "30.0 FPS | 33.3 MS");
        assert_eq!(l2, "CPU -- | GPU 100% | VRAM --");
    }

    #[test]
    fn cpu_delta_and_vram_rounding_are_exact() {
        // 100 ticks kernel (includes 40 idle) + 20 user => total 120, busy 80 => 67%.
        assert_eq!(cpu_percent_delta((10, 50, 10), (50, 150, 30)), 67);
        assert_eq!(cpu_percent_delta((0, 100, 0), (100, 200, 0)), 0);
        assert_eq!(cpu_percent_delta((0, 100, 0), (0, 200, 100)), 100);
        assert_eq!(cpu_percent_delta((5, 5, 5), (5, 5, 5)), PCT_UNKNOWN);
        assert_eq!(bytes_to_tenths_gib(9_314u64 << 20), 91);
        assert_eq!(bytes_to_tenths_gib(9_672u64 << 20), 94);
        assert_eq!(bytes_to_tenths_gib(12u64 << 30), 120);
    }

    #[test]
    fn rasterizer_paints_frame_and_both_lines_into_aligned_buffer() {
        for c in "0123456789.:/|-()%ACDEFGHILMNOPRSTUV".chars() {
            assert!(glyph(c).iter().any(|&r| r != 0), "missing glyph for {c}");
        }
        assert_eq!(format_compile_line(1420, 3283), "SHADERS: 1420 LEFT (56%)");
        assert_eq!(format_compile_line(42, 0), "SHADERS: 42 LEFT");
        let scale = 2;
        let (max_w, max_h) = box_pixels(MAX_COLS, MAX_LINES, scale);
        let pitch = (max_w as usize * 4)
            .next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT as usize);
        let mut buf = vec![0u8; pitch * max_h as usize];
        let (w, h) = rasterize_into(
            &[
                ("10.3 FPS | 97.1 MS", Tone::Primary),
                ("CPU 64% | GPU 88% | VRAM 9.1/9.4G", Tone::Secondary),
            ],
            scale,
            DXGI_FORMAT_R8G8B8A8_UNORM,
            4,
            pitch,
            &mut buf,
        );
        assert_eq!((w, h), box_pixels(33, 2, scale));
        // Top-left corner pixel is the border tone.
        let mut expected_border = [0u8; 4];
        encode_pixel(DXGI_FORMAT_R8G8B8A8_UNORM, Tone::Border, &mut expected_border);
        assert_eq!(&buf[0..4], &expected_border);
        // Line 1 glyph 0 ("1") column 2 row 0 is primary yellow.
        let mut expected_primary = [0u8; 4];
        encode_pixel(DXGI_FORMAT_R8G8B8A8_UNORM, Tone::Primary, &mut expected_primary);
        let x = ((PAD + 2) * scale) as usize;
        let y = (PAD * scale) as usize;
        assert_eq!(&buf[y * pitch + x * 4..y * pitch + x * 4 + 4], &expected_primary);
        // 3-line rasterization with shader compilation line fits inside the pre-allocated slot.
        let (w3, h3) = rasterize_into(
            &[
                ("10.3 FPS | 97.1 MS", Tone::Primary),
                ("CPU 64% | GPU 88% | VRAM 9.1/9.4G", Tone::Secondary),
                ("SHADERS: 1420 LEFT (56%)", Tone::Alert),
            ],
            scale,
            DXGI_FORMAT_R8G8B8A8_UNORM,
            4,
            pitch,
            &mut buf,
        );
        assert_eq!((w3, h3), box_pixels(33, 3, scale));
    }

    #[test]
    fn pixels_are_in_the_formats_the_layer_presents_in() {
        let mut four = [0u8; 4];
        encode_pixel(DXGI_FORMAT_R8G8B8A8_UNORM, Tone::Primary, &mut four);
        assert_eq!(four, [255, 235, 41, 255]);
        encode_pixel(DXGI_FORMAT_B8G8R8A8_UNORM, Tone::Primary, &mut four);
        assert_eq!(four, [41, 235, 255, 255]);
        encode_pixel(DXGI_FORMAT_R10G10B10A2_UNORM, Tone::Primary, &mut four);
        let v = u32::from_le_bytes(four);
        assert_eq!((v & 1023, v >> 10 & 1023, v >> 20 & 1023, v >> 30), (1023, 941, 164, 3));
        let mut eight = [0u8; 8];
        encode_pixel(DXGI_FORMAT_R16G16B16A16_FLOAT, Tone::Primary, &mut eight);
        assert_eq!(u16::from_le_bytes([eight[0], eight[1]]), 0x3C00, "1.0 as a half");
        assert_eq!(u16::from_le_bytes([eight[6], eight[7]]), 0x3C00);
        assert_eq!(half(0.5), 0x3800);
        assert_eq!(half(0.0), 0);
        assert_eq!(pixel_bytes(DXGI_FORMAT_R16G16B16A16_FLOAT), Some(8));
        assert_eq!(pixel_bytes(DXGI_FORMAT_D32_FLOAT), None);
    }
}
