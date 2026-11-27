//! `amd_fidelityfx_loader_xbox.dll`: intercepts the console FidelityFX SDK
//! upscaler API (five exports over typed descriptor chains) and routes it to
//! NVIDIA Streamline DLSS 4 Super Resolution + Multi-Frame Generation
//! (`victory_gpu::external`).
//!
//! When NVIDIA Streamline is not configured (`VICTORY_DLSS=off` or no
//! `sl.interposer.dll` in `VICTORY_STREAMLINE_DIR` / `<exe_dir>\streamline`),
//! this module stays out of the HLE registry and the title's own console
//! FidelityFX DLL runs unchanged.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::BTreeMap;
use std::ffi::{c_char, c_void};
use std::mem::size_of;
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use victory_gpu::external::{DlssMode, TitleDlssDispatch};
use victory_gpu::object::Object;

use crate::{HleModule, hle_export};

// FFX API return codes (`ffx_api.h`).
const OK: u32 = 0;
const UNKNOWN_TYPE: u32 = 2;
const RUNTIME_ERROR: u32 = 3;
const NO_PROVIDER: u32 = 4;
const PARAMETER: u32 = 6;

// FFX API descriptor types (`ffx_api.h` + `ffx_upscale.h`).
const QUERY_GET_VERSIONS: u64 = 4;
const QUERY_GET_PROVIDER_VERSION: u64 = 6;
const CREATE_UPSCALE: u64 = 0x1_0000;
const DISPATCH_UPSCALE: u64 = 0x1_0001;
const QUERY_UPSCALE_RATIO: u64 = 0x1_0002;
const QUERY_RENDER_RESOLUTION: u64 = 0x1_0003;
const QUERY_JITTER_PHASE_COUNT: u64 = 0x1_0004;
const QUERY_JITTER_OFFSET: u64 = 0x1_0005;
const DISPATCH_GENERATE_REACTIVE: u64 = 0x1_0006;
const CONFIGURE_KEYVALUE: u64 = 0x1_0007;
const QUERY_GPU_MEMORY_USAGE: u64 = 0x1_0008;
const QUERY_GPU_MEMORY_USAGE_V2: u64 = 0x1_0009;
const QUERY_RESOURCE_REQUIREMENTS: u64 = 0x1_000a;

const PROVIDER_ID: u64 = 0x444c_5353_0004_0102;
const PROVIDER_VERSION_NAME: &std::ffi::CStr = c"4.1.2";

#[repr(C)]
#[derive(Clone, Copy)]
struct Header {
    kind: u64,
    next: *mut Header,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CreateUpscale {
    header: Header,
    flags: u32,
    max_render: [u32; 2],
    max_output: [u32; 2],
    message: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Resource {
    resource: *mut c_void,
    description: [u32; 8],
    state: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DispatchUpscale {
    header: Header,
    list: *mut c_void,
    resources: [Resource; 7],
    jitter: [f32; 2],
    motion_scale: [f32; 2],
    render_size: [u32; 2],
    upscale_size: [u32; 2],
    enable_sharpening: u32,
    sharpness: f32,
    frame_time_delta: f32,
    pre_exposure: f32,
    reset: u32,
    camera_near: f32,
    camera_far: f32,
    camera_fov: f32,
    view_space_to_meters: f32,
    flags: u32,
}

#[repr(C)]
struct QueryGetVersions {
    header: Header,
    create_kind: u64,
    device: *mut c_void,
    count: *mut u64,
    ids: *mut u64,
    names: *mut *const c_char,
}

#[repr(C)]
struct QueryProviderVersion {
    header: Header,
    id: u64,
    name: *const c_char,
}

#[repr(C)]
struct QueryUpscaleRatio {
    header: Header,
    quality_mode: u32,
    out_ratio: *mut f32,
}

#[repr(C)]
struct QueryRenderResolution {
    header: Header,
    display_width: u32,
    display_height: u32,
    quality_mode: u32,
    out_render_width: *mut u32,
    out_render_height: *mut u32,
}

#[repr(C)]
struct QueryJitterPhaseCount {
    header: Header,
    render_width: u32,
    display_width: u32,
    out_phase_count: *mut i32,
}

#[repr(C)]
struct QueryJitterOffset {
    header: Header,
    index: i32,
    phase_count: i32,
    out_x: *mut f32,
    out_y: *mut f32,
}

#[repr(C)]
struct EffectMemoryUsage {
    total_usage_in_bytes: u64,
    aliasable_usage_in_bytes: u64,
}

#[repr(C)]
struct QueryGpuMemoryUsage {
    header: Header,
    usage: *mut EffectMemoryUsage,
}

#[repr(C)]
struct QueryGpuMemoryUsageV2 {
    header: Header,
    device: *mut c_void,
    max_render: [u32; 2],
    max_output: [u32; 2],
    flags: u32,
    usage: *mut EffectMemoryUsage,
}

#[repr(C)]
struct QueryResourceRequirements {
    header: Header,
    required_resources: u64,
    optional_resources: u64,
}

const _: () = {
    assert!(size_of::<CreateUpscale>() == 0x30);
    assert!(size_of::<Resource>() == 0x30);
    assert!(size_of::<DispatchUpscale>() == 0x1b0);
};

struct Context {
    viewport: u32,
    flags: u32,
    max_render: [u32; 2],
    max_output: [u32; 2],
    live: Mutex<bool>,
    first_dispatch: std::sync::Once,
}

static NEXT_HANDLE: AtomicUsize = AtomicUsize::new(0x444c_5353_0001);
static NEXT_VIEWPORT: AtomicU32 = AtomicU32::new(0);
static CONTEXTS: Mutex<BTreeMap<usize, Arc<Context>>> = Mutex::new(BTreeMap::new());

macro_rules! once {
    ($level:ident, $($arg:tt)*) => {{
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::$level!($($arg)*));
    }};
}

/// Initializes NVIDIA Streamline DLSS from environment (`VICTORY_STREAMLINE_DIR`,
/// `VICTORY_DLSS`, `VICTORY_DLSS_FG`). Call once before the HLE registry is built.
pub fn init_from_env(exe_dir: Option<&Path>) -> bool {
    victory_gpu::external::dlss_init(exe_dir)
}

/// Whether this HLE module is serving `amd_fidelityfx_loader_xbox.dll`.
pub fn serving() -> bool {
    victory_gpu::external::dlss_enabled()
}

fn host_state(ffx_state: u32, is_output: bool) -> u32 {
    match ffx_state {
        0x1 | 0x80 => 0,  // COMMON / PRESENT
        0x2 => 0x8,       // UNORDERED_ACCESS
        0x4 => 0x40,      // NON_PIXEL_SHADER_RESOURCE
        0x8 => 0x80,      // PIXEL_SHADER_RESOURCE
        0xc => 0xc0,      // PIXEL + NON_PIXEL
        0x10 => 0x800,    // COPY_SOURCE
        0x20 => 0x400,    // COPY_DEST
        0x40 => 0x40,     // GENERIC_READ -> NON_PIXEL_SHADER_RESOURCE
        0x100 => 0x4,     // RENDER_TARGET
        0x200 => 0x10,    // DEPTH_WRITE
        _ if is_output => 0x8,
        _ => 0x40,
    }
}

fn fits(extent: [u32; 2], maximum: [u32; 2]) -> bool {
    extent[0] != 0 && extent[1] != 0 && extent[0] <= maximum[0] && extent[1] <= maximum[1]
}

fn dispatch_output(
    render: [u32; 2],
    output: [u32; 2],
    max_render: [u32; 2],
    max_output: [u32; 2],
) -> Option<[u32; 2]> {
    let output = if output == [0, 0] { max_output } else { output };
    (fits(render, max_render) && fits(output, max_output) && fits(render, output)).then_some(output)
}

fn halton(mut index: i32, base: i32) -> f32 {
    let mut f = 1.0f32;
    let mut r = 0.0f32;
    let fb = base as f32;
    while index > 0 {
        f /= fb;
        r += f * (index % base) as f32;
        index /= base;
    }
    r
}

fn jitter_phase_count(render_width: u32, display_width: u32) -> i32 {
    let ratio = (display_width as f32 / render_width.max(1) as f32).max(1.0);
    (8.0 * ratio * ratio).ceil() as i32
}

fn jitter_offset(index: i32, phase_count: i32) -> (f32, f32) {
    let phases = phase_count.max(1);
    let idx = index.rem_euclid(phases) + 1;
    (halton(idx, 2) - 0.5, halton(idx, 3) - 0.5)
}

fn effective_mode(title_quality_mode: u32) -> DlssMode {
    victory_gpu::external::dlss_forced_mode()
        .unwrap_or_else(|| DlssMode::from_ffx_quality(title_quality_mode))
}

extern "C" fn ffxCreateContext(
    context: *mut *mut c_void,
    desc: *mut Header,
    _memory: *const c_void,
) -> u32 {
    if context.is_null() || desc.is_null() {
        return PARAMETER;
    }
    // SAFETY: valid FFX descriptor header from title.
    let kind = unsafe { (*desc).kind };
    if kind != CREATE_UPSCALE {
        once!(
            warn,
            kind = format_args!("{kind:#x}"),
            "FidelityFX->DLSS: only upscaling contexts are served; refusing non-upscale effect"
        );
        return NO_PROVIDER;
    }
    // SAFETY: `kind == CREATE_UPSCALE`.
    let create = unsafe { desc.cast::<CreateUpscale>().read() };
    if create.max_render[0] == 0
        || create.max_render[1] == 0
        || create.max_output[0] == 0
        || create.max_output[1] == 0
    {
        return PARAMETER;
    }

    let handle = NEXT_HANDLE.fetch_add(0x10, Ordering::Relaxed);
    let viewport = NEXT_VIEWPORT.fetch_add(1, Ordering::Relaxed);
    let ctx = Arc::new(Context {
        viewport,
        flags: create.flags,
        max_render: create.max_render,
        max_output: create.max_output,
        live: Mutex::new(true),
        first_dispatch: std::sync::Once::new(),
    });
    CONTEXTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(handle, ctx);
    // SAFETY: caller passed a writable context handle slot.
    unsafe { *context = handle as *mut c_void };

    tracing::info!(
        viewport,
        max_render = ?create.max_render,
        max_output = ?create.max_output,
        flags = format_args!("{:#x}", create.flags),
        "FidelityFX->DLSS: created upscaler context (NVIDIA Streamline DLSS 4)"
    );
    OK
}

extern "C" fn ffxDestroyContext(context: *mut *mut c_void, _memory: *const c_void) -> u32 {
    if context.is_null() {
        return PARAMETER;
    }
    // SAFETY: caller passed context handle slot.
    let handle = unsafe { *context } as usize;
    let ctx = CONTEXTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&handle);
    let Some(ctx) = ctx else {
        return PARAMETER;
    };
    let mut live = ctx.live.lock().unwrap_or_else(|e| e.into_inner());
    if !*live {
        return PARAMETER;
    }
    *live = false;
    victory_gpu::external::dlss_free_resources(ctx.viewport);
    // SAFETY: clearing caller's handle slot.
    unsafe { *context = std::ptr::null_mut() };
    tracing::info!(viewport = ctx.viewport, "FidelityFX->DLSS: destroyed upscaler context");
    OK
}

extern "C" fn ffxConfigure(_context: *mut *mut c_void, desc: *mut Header) -> u32 {
    if desc.is_null() {
        return PARAMETER;
    }
    // SAFETY: valid FFX descriptor header.
    let kind = unsafe { (*desc).kind };
    if kind == CONFIGURE_KEYVALUE {
        once!(info, "FidelityFX->DLSS: accepted upscale key-value configure call");
        return OK;
    }
    once!(
        info,
        kind = format_args!("{kind:#x}"),
        "FidelityFX->DLSS: accepted configure call"
    );
    OK
}

extern "C" fn ffxQuery(context: *mut *mut c_void, desc: *mut Header) -> u32 {
    if desc.is_null() {
        return PARAMETER;
    }
    // SAFETY: valid FFX descriptor header from title.
    let kind = unsafe { (*desc).kind };
    match kind {
        QUERY_GET_VERSIONS => {
            // SAFETY: `kind == QUERY_GET_VERSIONS`.
            let q = unsafe { &mut *desc.cast::<QueryGetVersions>() };
            if q.count.is_null() {
                return PARAMETER;
            }
            if q.create_kind != CREATE_UPSCALE {
                // SAFETY: caller provided writable count pointer.
                unsafe { *q.count = 0 };
                return OK;
            }
            // SAFETY: caller provided writable pointers per FFX spec.
            unsafe {
                let cap = *q.count;
                *q.count = 1;
                if cap >= 1 {
                    if !q.ids.is_null() {
                        *q.ids = PROVIDER_ID;
                    }
                    if !q.names.is_null() {
                        *q.names = PROVIDER_VERSION_NAME.as_ptr();
                    }
                }
            }
            OK
        }
        QUERY_GET_PROVIDER_VERSION => {
            // SAFETY: `kind == QUERY_GET_PROVIDER_VERSION`.
            let q = unsafe { &mut *desc.cast::<QueryProviderVersion>() };
            q.id = PROVIDER_ID;
            q.name = PROVIDER_VERSION_NAME.as_ptr();
            OK
        }
        QUERY_UPSCALE_RATIO => {
            // SAFETY: `kind == QUERY_UPSCALE_RATIO`.
            let q = unsafe { &mut *desc.cast::<QueryUpscaleRatio>() };
            if q.out_ratio.is_null() {
                return PARAMETER;
            }
            let mode = effective_mode(q.quality_mode);
            // SAFETY: valid output pointer.
            unsafe { *q.out_ratio = mode.ratio() };
            OK
        }
        QUERY_RENDER_RESOLUTION => {
            // SAFETY: `kind == QUERY_RENDER_RESOLUTION`.
            let q = unsafe { &mut *desc.cast::<QueryRenderResolution>() };
            if q.out_render_width.is_null() || q.out_render_height.is_null() {
                return PARAMETER;
            }
            let mode = effective_mode(q.quality_mode);
            let [rw, rh] = victory_gpu::external::dlss_optimal_render_size(
                [q.display_width, q.display_height],
                mode,
            );
            // SAFETY: valid output pointers.
            unsafe {
                *q.out_render_width = rw;
                *q.out_render_height = rh;
            }
            tracing::info!(
                display = ?[q.display_width, q.display_height],
                title_mode = q.quality_mode,
                dlss_mode = mode.name(),
                render = ?[rw, rh],
                "FidelityFX->DLSS: answered render-resolution query"
            );
            OK
        }
        QUERY_JITTER_PHASE_COUNT => {
            // SAFETY: `kind == QUERY_JITTER_PHASE_COUNT`.
            let q = unsafe { &mut *desc.cast::<QueryJitterPhaseCount>() };
            if q.out_phase_count.is_null() {
                return PARAMETER;
            }
            // SAFETY: valid output pointer.
            unsafe { *q.out_phase_count = jitter_phase_count(q.render_width, q.display_width) };
            OK
        }
        QUERY_JITTER_OFFSET => {
            // SAFETY: `kind == QUERY_JITTER_OFFSET`.
            let q = unsafe { &mut *desc.cast::<QueryJitterOffset>() };
            if q.out_x.is_null() || q.out_y.is_null() {
                return PARAMETER;
            }
            let (jx, jy) = jitter_offset(q.index, q.phase_count);
            // SAFETY: valid output pointers.
            unsafe {
                *q.out_x = jx;
                *q.out_y = jy;
            }
            OK
        }
        QUERY_GPU_MEMORY_USAGE => {
            // SAFETY: `kind == QUERY_GPU_MEMORY_USAGE`.
            let q = unsafe { &mut *desc.cast::<QueryGpuMemoryUsage>() };
            if q.usage.is_null() {
                return PARAMETER;
            }
            let vp = if context.is_null() {
                0
            } else {
                // SAFETY: caller passed context slot.
                let handle = unsafe { *context } as usize;
                CONTEXTS
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&handle)
                    .map_or(0, |c| c.viewport)
            };
            let bytes = victory_gpu::external::dlss_vram_estimate(vp);
            // SAFETY: valid output struct pointer.
            unsafe {
                (*q.usage).total_usage_in_bytes = bytes;
                (*q.usage).aliasable_usage_in_bytes = 0;
            }
            OK
        }
        QUERY_GPU_MEMORY_USAGE_V2 => {
            // SAFETY: `kind == QUERY_GPU_MEMORY_USAGE_V2`.
            let q = unsafe { &mut *desc.cast::<QueryGpuMemoryUsageV2>() };
            if q.usage.is_null() {
                return PARAMETER;
            }
            let bytes = victory_gpu::external::dlss_vram_estimate(0);
            // SAFETY: valid output struct pointer.
            unsafe {
                (*q.usage).total_usage_in_bytes = bytes;
                (*q.usage).aliasable_usage_in_bytes = 0;
            }
            OK
        }
        QUERY_RESOURCE_REQUIREMENTS => {
            // SAFETY: `kind == QUERY_RESOURCE_REQUIREMENTS`.
            let q = unsafe { &mut *desc.cast::<QueryResourceRequirements>() };
            // Required: Color (0) | Depth (1) | MV (2).
            q.required_resources = (1 << 0) | (1 << 1) | (1 << 2);
            // Optional: Exposure (3) | Reactive (4) | Transparency (5).
            q.optional_resources = (1 << 3) | (1 << 4) | (1 << 5);
            OK
        }
        _ => {
            once!(
                warn,
                kind = format_args!("{kind:#x}"),
                "FidelityFX->DLSS: unknown query descriptor type"
            );
            UNKNOWN_TYPE
        }
    }
}

extern "C" fn ffxDispatch(context: *mut *mut c_void, desc: *mut Header) -> u32 {
    if desc.is_null() || context.is_null() {
        return PARAMETER;
    }
    // SAFETY: valid FFX descriptor header.
    let kind = unsafe { (*desc).kind };
    if kind == DISPATCH_GENERATE_REACTIVE {
        once!(
            info,
            "FidelityFX->DLSS: ignored optional reactive-mask generation dispatch"
        );
        return OK;
    }
    if kind != DISPATCH_UPSCALE {
        once!(
            warn,
            kind = format_args!("{kind:#x}"),
            "FidelityFX->DLSS: refused non-upscale dispatch"
        );
        return UNKNOWN_TYPE;
    }

    // SAFETY: caller passed context handle slot.
    let handle = unsafe { *context } as usize;
    let ctx = CONTEXTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&handle)
        .cloned();
    let Some(ctx) = ctx else {
        once!(warn, "FidelityFX->DLSS: dispatch for unregistered context");
        return PARAMETER;
    };
    let live = ctx.live.lock().unwrap_or_else(|e| e.into_inner());
    if !*live {
        return PARAMETER;
    }

    // SAFETY: `kind == DISPATCH_UPSCALE`.
    let d = unsafe { desc.cast::<DispatchUpscale>().read() };
    for required in [0, 1, 2, 6] {
        if d.resources[required].resource.is_null() {
            once!(
                warn,
                index = required,
                "FidelityFX->DLSS: dispatch missing required texture"
            );
            return PARAMETER;
        }
    }
    let Some(output_size) =
        dispatch_output(d.render_size, d.upscale_size, ctx.max_render, ctx.max_output)
    else {
        once!(
            warn,
            render = ?d.render_size,
            output = ?d.upscale_size,
            max_render = ?ctx.max_render,
            max_output = ?ctx.max_output,
            "FidelityFX->DLSS: dispatch sizes outside context bounds"
        );
        return PARAMETER;
    };

    let opt_res = |idx: usize| -> Option<(*const Object, u32)> {
        let r = d.resources[idx];
        (!r.resource.is_null())
            .then(|| (r.resource.cast::<Object>().cast_const(), host_state(r.state, false)))
    };

    let req = TitleDlssDispatch {
        viewport: ctx.viewport,
        create_flags: ctx.flags,
        list: d.list.cast::<Object>().cast_const(),
        color_in: (
            d.resources[0].resource.cast::<Object>().cast_const(),
            host_state(d.resources[0].state, false),
        ),
        depth: (
            d.resources[1].resource.cast::<Object>().cast_const(),
            host_state(d.resources[1].state, false),
        ),
        motion: (
            d.resources[2].resource.cast::<Object>().cast_const(),
            host_state(d.resources[2].state, false),
        ),
        exposure: opt_res(3),
        reactive: opt_res(4),
        transparency: opt_res(5),
        color_out: (
            d.resources[6].resource.cast::<Object>().cast_const(),
            host_state(d.resources[6].state, true),
        ),
        render_size: d.render_size,
        output_size,
        jitter: d.jitter,
        motion_scale: d.motion_scale,
        sharpen: d.enable_sharpening & 0xff != 0,
        sharpness: d.sharpness,
        pre_exposure: d.pre_exposure,
        reset: d.reset & 0xff != 0,
        camera_near: d.camera_near,
        camera_far: d.camera_far,
        camera_fov: d.camera_fov,
    };

    match victory_gpu::external::dlss_evaluate(req) {
        Ok(()) => {
            ctx.first_dispatch.call_once(|| {
                tracing::info!(
                    viewport = ctx.viewport,
                    render = ?d.render_size,
                    output = ?output_size,
                    "FidelityFX->DLSS: NVIDIA DLSS 4 Super Resolution active!"
                );
            });
            OK
        }
        Err(why) => {
            once!(warn, why, "FidelityFX->DLSS: DLSS evaluation failed");
            RUNTIME_ERROR
        }
    }
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "fidelityfx",
        dlls: &["amd_fidelityfx_loader_xbox.dll"],
        exports: vec![
            hle_export!(ffxConfigure),
            hle_export!(ffxCreateContext),
            hle_export!(ffxDestroyContext),
            hle_export!(ffxDispatch),
            hle_export!(ffxQuery),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::null_mut;

    #[test]
    fn jitter_phase_count_and_halton_offsets_match_spec() {
        assert_eq!(jitter_phase_count(1280, 1920), 18); // ceil(8 * 1.5^2) = 18
        assert_eq!(jitter_phase_count(960, 1920), 32);  // ceil(8 * 2.0^2) = 32
        assert_eq!(jitter_phase_count(1920, 1920), 8);  // ceil(8 * 1.0^2) = 8
        let (x0, y0) = jitter_offset(0, 18);
        assert!((x0 - 0.0).abs() < 1e-6); // halton(1, 2) - 0.5 = 0.5 - 0.5 = 0.0
        assert!((y0 - (1.0 / 3.0 - 0.5)).abs() < 1e-6);
        // Wraps cleanly on negative and overflowing indices.
        assert_eq!(jitter_offset(18, 18), (x0, y0));
    }

    #[test]
    fn queries_work_without_gpu() {
        let mut count = 0u64;
        let mut id = 0u64;
        let mut name: *const c_char = std::ptr::null();
        let mut q = QueryGetVersions {
            header: Header {
                kind: QUERY_GET_VERSIONS,
                next: null_mut(),
            },
            create_kind: CREATE_UPSCALE,
            device: null_mut(),
            count: &mut count,
            ids: null_mut(),
            names: null_mut(),
        };
        assert_eq!(ffxQuery(null_mut(), &mut q.header), OK);
        assert_eq!(count, 1);
        q.ids = &mut id;
        q.names = &mut name;
        assert_eq!(ffxQuery(null_mut(), &mut q.header), OK);
        assert_eq!(id, PROVIDER_ID);
        assert!(!name.is_null());

        let mut rw = 0u32;
        let mut rh = 0u32;
        let mut rq = QueryRenderResolution {
            header: Header {
                kind: QUERY_RENDER_RESOLUTION,
                next: null_mut(),
            },
            display_width: 1920,
            display_height: 1080,
            quality_mode: 1, // Quality (1.5x)
            out_render_width: &mut rw,
            out_render_height: &mut rh,
        };
        assert_eq!(ffxQuery(null_mut(), &mut rq.header), OK);
        assert_eq!([rw, rh], [1280, 720]);
    }

    #[test]
    fn host_state_translation_matches_d3d12_states() {
        assert_eq!(host_state(0x1, false), 0);
        assert_eq!(host_state(0x2, true), 0x8);
        assert_eq!(host_state(0x4, false), 0x40);
        assert_eq!(host_state(0xc, false), 0xc0);
        assert_eq!(host_state(0x200, false), 0x10);
    }
}
