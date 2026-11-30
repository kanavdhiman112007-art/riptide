//! The launcher's settings (`launcher-settings.toml`), and what they become:
//! the `VICTORY_*` environment `victory.exe` runs with, and its command line.
//!
//! The settings hold what a player may want to change; everything else is the
//! tested stack ([`BASE`]), the switches the fork is measured with
//! (`play-gta6-speed.bat`, 2026-11-28). [`Settings::extra`] overrides any
//! variable, either way, for whatever the settings do not name.
//!
//! [`hardware`] finds this PC's processor, memory and graphics card, and
//! [`recommend`] turns them into settings (`victory-autoconfig`, and the
//! launcher's "Configure for this PC").

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub mod hardware;
pub mod launch;
pub mod recommend;

/// The file the settings live in, beside the launcher.
pub const FILE_NAME: &str = "launcher-settings.toml";

/// The switches every launch has, unless [`Settings::extra`] says otherwise:
/// the renderer's tested ways (submission line, relay, card steps, the
/// renderer ports that are safe on NVIDIA, the pools). Not for players to
/// change; each is documented where the renderer reads it.
pub const BASE: &[(&str, &str)] = &[
    ("VICTORY_THIN", "1"),
    ("VICTORY_MAP_THREADS", "1"),
    ("VICTORY_SYNC_FINE", "1"),
    ("VICTORY_RELAY", "2"),
    ("VICTORY_WIDE_BACK", "1"),
    ("VICTORY_RELAY_COPY", "1"),
    ("VICTORY_CARD_STEPS", "2"),
    ("VICTORY_UPLOAD_AHEAD", "1"),
    ("VICTORY_JOIN_PARTS", "10"),
    ("VICTORY_CARD_REHASH_RUNS", "1"),
    ("VICTORY_JOIN_COPIES", "1"),
    ("VICTORY_INDIRECT_WINDOW", "1"),
    ("VICTORY_SHOW_AFTER", "1"),
    ("VICTORY_TEXTURE_NO_WAIT", "1"),
    ("VICTORY_TITLE_PRIORITIES", "0"),
    ("VICTORY_D3D12_DRED", "light"),
    ("VICTORY_FORWARD_FILL", "1"),
    ("VICTORY_PORT_CONSTANTS", "0"),
    ("VICTORY_PORT_CONSTANTS_ORDER", "1"),
    ("VICTORY_PORT_DESCRIPTORS", "0"),
    ("VICTORY_PORT_GUARD", "1"),
    ("VICTORY_PORT_JOURNAL", "1"),
    // Unsafe on NVIDIA (faces dark or green): kept off.
    ("VICTORY_PORT_CBV", "0"),
    ("VICTORY_PLACED_ORDER", "0"),
    ("VICTORY_INDIRECT_BATCH", "1"),
    ("VICTORY_PORT_RT", "0"),
    ("VICTORY_POOL_SMALL", "1"),
    ("VICTORY_CARD_RESERVE_BUDGETS", "1"),
    ("VICTORY_CARD_BUFFERS_MIN_KB", "64"),
    ("VICTORY_BAKE_SOURCES", "1"),
    ("VICTORY_PIPELINE_BURST", "1"),
    ("VICTORY_PIPELINE_GAMEPLAY_SMOOTH", "1"),
    // The submitting thread hands its lists to a thread that puts them on
    // the queue, and its helpers run at its priority (2026-11-30: the
    // driver's calls and the waits for helpers were a fifth of its time).
    ("VICTORY_SEND_THREAD", "1"),
    ("VICTORY_HELPER_PRIORITY", "1"),
    // The Series S frame is 1080p; the screen stretches it. Sharpened (CAS)
    // as it is composed under the interface.
    ("VICTORY_PRESENT_SHARPEN", "0.5"),
    ("VICTORY_PANEL", "0"),
];

/// The console the title is told it runs on.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Console {
    /// Lighter assets and resolution: what this fork is tuned with.
    SeriesS,
    /// The bigger console's assets: heavier on every part of the PC.
    SeriesX,
}

impl Console {
    pub fn arg(self) -> &'static str {
        match self {
            Console::SeriesS => "series-s",
            Console::SeriesX => "series-x",
        }
    }
}

/// NVIDIA DLSS Super Resolution: the render scale it upscales from.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Dlss {
    Off,
    /// Full resolution, anti-aliased only.
    Dlaa,
    Quality,
    Balanced,
    Performance,
    UltraPerformance,
}

impl Dlss {
    pub const ALL: [Dlss; 6] = [
        Dlss::Off,
        Dlss::Dlaa,
        Dlss::Quality,
        Dlss::Balanced,
        Dlss::Performance,
        Dlss::UltraPerformance,
    ];

    pub fn env(self) -> &'static str {
        match self {
            Dlss::Off => "off",
            Dlss::Dlaa => "dlaa",
            Dlss::Quality => "quality",
            Dlss::Balanced => "balanced",
            Dlss::Performance => "performance",
            Dlss::UltraPerformance => "ultra-performance",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Dlss::Off => "Off",
            Dlss::Dlaa => "DLAA (native)",
            Dlss::Quality => "Quality",
            Dlss::Balanced => "Balanced",
            Dlss::Performance => "Performance",
            Dlss::UltraPerformance => "Ultra Performance",
        }
    }
}

/// DLSS output multiplier, including the rendered frame.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum FrameGen {
    Off,
    X2,
    X3,
    X4,
}

impl FrameGen {
    pub const MULTIPLIERS: [FrameGen; 3] = [FrameGen::X2, FrameGen::X3, FrameGen::X4];

    pub fn env(self) -> &'static str {
        match self {
            FrameGen::Off => "0",
            FrameGen::X2 => "2",
            FrameGen::X3 => "3",
            FrameGen::X4 => "4",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FrameGen::Off => "Off",
            FrameGen::X2 => "2×",
            FrameGen::X3 => "3×",
            FrameGen::X4 => "4×",
        }
    }
}

/// The launcher's mode selector, derived from the existing settings fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameGenMode {
    Off,
    Fixed,
    Adaptive,
    Dlss45Dynamic,
}

impl FrameGenMode {
    pub const ALL: [Self; 4] = [Self::Off, Self::Fixed, Self::Adaptive, Self::Dlss45Dynamic];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Fixed => "Fixed multiplier",
            Self::Adaptive => "Adaptive target",
            Self::Dlss45Dynamic => "DLSS 4.5 Dynamic",
        }
    }
}

/// How often the title starts a frame.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Pacing {
    /// The title's own 30 a second (a slower frame takes as long as it takes).
    Title30,
    /// The title's 40 fps console mode (made for 120 Hz screens): lighter
    /// scenes may go past 30.
    Console40,
}

impl Pacing {
    pub const ALL: [Pacing; 2] = [Pacing::Title30, Pacing::Console40];

    pub fn label(self) -> &'static str {
        match self {
            Pacing::Title30 => "Game default (30 fps cap)",
            Pacing::Console40 => "40 FPS",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Paths {
    /// victory.exe (the build to run).
    pub victory_exe: String,
    /// The title's executable in the user's own copy (game_scarlett_master.exe).
    pub game_exe: String,
    /// victory.toml, if the build is given one.
    pub config: String,
    /// Translated shaders and pipelines; a new folder starts cold (minutes of
    /// compiling at the first start).
    pub cache_dir: String,
    /// Persistent storage, separate from the shader and pipeline cache.
    pub data_dir: String,
    /// NVIDIA Streamline (sl.interposer.dll, DLSS DLLs); empty: `streamline`
    /// beside victory.exe.
    pub streamline_dir: String,
    /// The file that receives runtime output when the console is hidden.
    pub log_file: String,
}

impl Default for Paths {
    fn default() -> Self {
        Paths {
            victory_exe: "victory.exe".into(),
            game_exe: String::new(),
            config: String::new(),
            cache_dir: String::new(),
            data_dir: String::new(),
            streamline_dir: String::new(),
            log_file: "logs/last-run.log".into(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Display {
    pub console: Console,
    /// Borderless full screen (F11 or Alt+Enter switch while playing).
    pub fullscreen: bool,
    /// The small FPS / VRAM line in the corner.
    pub fps_counter: bool,
}

impl Default for Display {
    fn default() -> Self {
        Display {
            console: Console::SeriesS,
            fullscreen: true,
            fps_counter: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Upscaling {
    pub dlss: Dlss,
    /// DLSS model preset (j: the transformer model).
    pub preset: String,
    pub frame_gen: FrameGen,
    /// The driver picks the multiplier for [`Upscaling::fg_target_fps`] (DLSS 4.5).
    pub fg_dynamic: bool,
    /// Frames a second on screen that dynamic frame generation aims at.
    pub fg_target_fps: u32,
    /// Frame generation works on the picture without the HUD (sharper text).
    pub hudless: bool,
    /// NVIDIA Reflex sleep after each present (lower latency, can cost frames here).
    pub reflex_sleep: bool,
}

impl Default for Upscaling {
    fn default() -> Self {
        Upscaling {
            dlss: Dlss::Balanced,
            preset: "j".into(),
            frame_gen: FrameGen::X4,
            fg_dynamic: true,
            fg_target_fps: 40,
            hudless: true,
            reflex_sleep: false,
        }
    }
}

impl Upscaling {
    pub fn frame_gen_mode(&self) -> FrameGenMode {
        if self.dlss == Dlss::Off || self.frame_gen == FrameGen::Off {
            FrameGenMode::Off
        } else if self.fg_dynamic {
            FrameGenMode::Dlss45Dynamic
        } else if self.fg_target_fps != 0 {
            FrameGenMode::Adaptive
        } else {
            FrameGenMode::Fixed
        }
    }

    pub fn set_frame_gen_mode(&mut self, mode: FrameGenMode) {
        if mode == FrameGenMode::Off {
            self.frame_gen = FrameGen::Off;
            return;
        }
        if self.dlss == Dlss::Off {
            self.dlss = Dlss::Balanced;
        }
        self.fg_dynamic = mode == FrameGenMode::Dlss45Dynamic;
        if self.frame_gen == FrameGen::Off {
            self.frame_gen = if self.fg_dynamic {
                FrameGen::X4
            } else {
                FrameGen::X2
            };
        }
        match mode {
            FrameGenMode::Fixed => self.fg_target_fps = 0,
            FrameGenMode::Adaptive if self.fg_target_fps == 0 => self.fg_target_fps = 40,
            _ => {}
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Performance {
    pub pacing: Pacing,
    /// The title may start the next frame while ours is still sent (+4 % here,
    /// one frame more input delay).
    pub run_ahead: bool,
    /// Threads that translate the title's command lists.
    pub list_threads: u32,
    /// Threads that update copies of title memory.
    pub update_threads: u32,
    /// Threads that put what shaders wrote back into title memory.
    pub land_threads: u32,
    /// Threads that build pipelines while playing.
    pub pipeline_workers: u32,
    /// Compile known shaders and pipelines before the title starts.
    pub precompile: bool,
    pub precompile_workers: u32,
    /// Give the thread that sends work to the card a core of its own.
    pub own_core: bool,
    /// Run the game at high priority.
    pub high_priority: bool,
}

impl Default for Performance {
    fn default() -> Self {
        Performance {
            pacing: Pacing::Title30,
            run_ahead: true,
            list_threads: 8,
            update_threads: 6,
            land_threads: 4,
            pipeline_workers: 3,
            precompile: true,
            precompile_workers: 14,
            own_core: true,
            high_priority: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Memory {
    /// Share of the card's memory reserved for the game (percent).
    pub vram_reserve_pct: u32,
    /// Share of the card's budget textures may fill (percent).
    pub texture_room_pct: u32,
    /// Card memory for copies of the title's buffers (MB).
    pub card_buffers_mb: u32,
    /// Card memory for windows on title memory (MB).
    pub card_windows_mb: u32,
    /// Card memory kept free for render targets (MB).
    pub room_for_targets_mb: u32,
    /// Longest side of streamed world textures (0: full resolution). Lower
    /// values save video memory and cost sharpness.
    pub texture_max_side: u32,
    /// New card buffers wait until the system has them resident (safer).
    pub wait_resident: bool,
}

impl Default for Memory {
    fn default() -> Self {
        Memory {
            vram_reserve_pct: 85,
            texture_room_pct: 90,
            card_buffers_mb: 1024,
            card_windows_mb: 512,
            room_for_targets_mb: 1536,
            texture_max_side: 0,
            wait_resident: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Visuals {
    /// The title's ray-traced indirect light (much slower: software ray tracing).
    pub ray_tracing: bool,
    /// Brightness of ambient light (the fork's 0.8).
    pub ambient: f32,
    /// Per-lane water tile allocation (no dark patches on open water).
    pub water_tiles_fix: bool,
    /// Water tiles set up by their first thread (no blocks where water meets objects).
    pub water_edges_fix: bool,
    /// Programs that run in the 64-lane form on 32-lane cards.
    pub wave_wide_only: String,
}

impl Default for Visuals {
    fn default() -> Self {
        Visuals {
            ray_tracing: false,
            ambient: 0.8,
            water_tiles_fix: true,
            water_edges_fix: true,
            wave_wide_only: "6f225b641c5b0708,5dc3b25986622949,369cbe906ea72764,2cc4c197ee29e291,a10179ab7eda0dc3".into(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Launch {
    /// Close the launcher once the game has started.
    pub close_on_launch: bool,
    /// Send runtime output to a visible console instead of the log file.
    pub show_console: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// What the settings were last made from ("Configured for this PC",
    /// a preset's name, or "Custom").
    pub profile: String,
    pub paths: Paths,
    pub display: Display,
    pub upscaling: Upscaling,
    pub performance: Performance,
    pub memory: Memory,
    pub visuals: Visuals,
    pub launch: Launch,
    /// Variables set (or, empty, removed) after everything else.
    pub extra: BTreeMap<String, String>,
}

/// The folder of the running program (where the settings file lives).
pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The settings file beside the running program.
pub fn default_file() -> PathBuf {
    exe_dir().join(FILE_NAME)
}

impl Settings {
    /// The settings in `path`, or the defaults if there are none (a file that
    /// does not parse is an error, so that it is not overwritten unseen).
    pub fn load(path: &Path) -> Result<Settings, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = self.to_toml()?;
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(dir)?;
            let mut pending = tempfile::NamedTempFile::new_in(dir)?;
            pending.write_all(text.as_bytes())?;
            pending.as_file().sync_all()?;
            pending.persist(path)?;
            Ok(())
        };
        write().map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn to_toml(&self) -> Result<String, String> {
        self.validate_overrides()?;
        let body = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        Ok(format!(
            "# Riptide launcher settings. Relative paths start beside this file.\n\
             # [extra] overrides VICTORY_* variables. An empty value clears a variable.\n\n{body}"
        ))
    }

    pub fn validate_overrides(&self) -> Result<(), String> {
        let mut seen = std::collections::BTreeSet::new();
        for (key, value) in &self.extra {
            if !is_override_key(key) {
                return Err(format!(
                    "Invalid override name {key:?}. Use VICTORY_ followed by letters, numbers or underscores."
                ));
            }
            if !seen.insert(key.to_ascii_uppercase()) {
                return Err(format!("Override {key:?} is listed twice."));
            }
            if value.contains('\0') {
                return Err(format!("Override {key:?} contains a null character."));
            }
        }
        Ok(())
    }

    /// Every variable of the launch, in order: [`BASE`], the settings, then
    /// [`Settings::extra`]. An empty value means "not set".
    pub fn env(&self) -> BTreeMap<String, String> {
        let mut out: BTreeMap<String, String> = BASE
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let mut set = |k: &str, v: String| {
            out.insert(k.to_string(), v);
        };
        let flag = |on: bool| if on { "1".to_string() } else { "0".to_string() };
        let p = &self.paths;
        set("VICTORY_CONFIG", p.config.trim().to_string());
        let game = Path::new(p.game_exe.trim());
        let game_dir = game
            .parent()
            .map(|dir| dir.display().to_string())
            .unwrap_or_default();
        set("VICTORY_GAME_DIR", game_dir);
        set("VICTORY_CACHE_DIR", p.cache_dir.trim().to_string());
        if !p.data_dir.trim().is_empty() {
            set("VICTORY_DATA_DIR", p.data_dir.trim().to_string());
        }
        set(
            "VICTORY_STREAMLINE_DIR",
            p.streamline_dir.trim().to_string(),
        );

        let u = &self.upscaling;
        set("VICTORY_DLSS", u.dlss.env().to_string());
        set("VICTORY_DLSS_PRESET", u.preset.trim().to_string());
        let mode = u.frame_gen_mode();
        let fg = if mode == FrameGenMode::Off {
            FrameGen::Off
        } else {
            u.frame_gen
        };
        set("VICTORY_DLSS_FG", fg.env().to_string());
        set(
            "VICTORY_DLSS_FG_DYNAMIC",
            if mode == FrameGenMode::Dlss45Dynamic {
                "1".into()
            } else {
                String::new()
            },
        );
        set(
            "VICTORY_DLSS_FG_TARGET_FPS",
            if fg != FrameGen::Off && u.fg_target_fps > 0 {
                u.fg_target_fps.to_string()
            } else {
                String::new()
            },
        );
        set("VICTORY_DLSS_HUDLESS", flag(u.hudless));
        set(
            "VICTORY_REFLEX_SLEEP",
            if u.reflex_sleep {
                "1".into()
            } else {
                String::new()
            },
        );

        let f = &self.performance;
        set(
            "VICTORY_FRAME_INTERVAL_MS",
            match f.pacing {
                Pacing::Title30 => String::new(),
                Pacing::Console40 => "25".into(),
            },
        );
        set(
            "VICTORY_SUBMIT_FRAMES",
            if f.run_ahead { "2".into() } else { "1".into() },
        );
        set(
            "VICTORY_THIN_THREADS",
            f.list_threads.clamp(1, 32).to_string(),
        );
        set(
            "VICTORY_UNDER_THREADS",
            f.update_threads.clamp(1, 16).to_string(),
        );
        set(
            "VICTORY_LAND_THREADS",
            f.land_threads.clamp(1, 16).to_string(),
        );
        set(
            "VICTORY_PIPELINE_WORKERS",
            f.pipeline_workers.clamp(1, 64).to_string(),
        );
        set("VICTORY_PRECOMPILE", flag(f.precompile));
        set(
            "VICTORY_PRECOMPILE_WORKERS",
            f.precompile_workers.clamp(1, 64).to_string(),
        );
        set("VICTORY_LANE_CORE", flag(f.own_core));

        let m = &self.memory;
        set(
            "VICTORY_VRAM_RESERVE_PCT",
            m.vram_reserve_pct.min(100).to_string(),
        );
        set(
            "VICTORY_TEXTURE_ROOM_PERCENT",
            m.texture_room_pct.clamp(50, 97).to_string(),
        );
        set("VICTORY_CARD_BUFFERS_MB", m.card_buffers_mb.to_string());
        set("VICTORY_CARD_WINDOWS_MB", m.card_windows_mb.to_string());
        set(
            "VICTORY_CARD_ROOM_FOR_TARGETS_MB",
            m.room_for_targets_mb.to_string(),
        );
        set(
            "VICTORY_TEXTURE_MAX_SIDE",
            if m.texture_max_side > 0 {
                m.texture_max_side.to_string()
            } else {
                String::new()
            },
        );
        set("VICTORY_WAIT_RESIDENT_CARD", flag(m.wait_resident));

        let v = &self.visuals;
        set("VICTORY_BVH_BUILDER", flag(v.ray_tracing));
        set(
            "VICTORY_AMBIENT",
            format!("{:.2}", v.ambient.clamp(0.0, 2.0)),
        );
        set(
            "VICTORY_AMBIENT_RT",
            if v.ray_tracing {
                "0.7,1.5".into()
            } else {
                String::new()
            },
        );
        set("VICTORY_WATER_TILE_SLOTS", flag(v.water_tiles_fix));
        set(
            "VICTORY_LDS_FIRST_INIT",
            if v.water_edges_fix {
                String::new()
            } else {
                "0".into()
            },
        );
        set(
            "VICTORY_WAVE_WIDE_ONLY",
            v.wave_wide_only.trim().to_string(),
        );

        let d = &self.display;
        set("VICTORY_FULLSCREEN", flag(d.fullscreen));
        set("VICTORY_FPS_COUNTER", flag(d.fps_counter));

        out.extend(
            self.extra
                .iter()
                .map(|(key, value)| (key.to_ascii_uppercase(), value.clone())),
        );
        out
    }
}

pub fn is_override_key(key: &str) -> bool {
    let key = key.to_ascii_uppercase();
    key.strip_prefix("VICTORY_").is_some_and(|name| {
        !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_give_the_tested_stack() {
        let mut s = Settings::default();
        s.paths.game_exe = r"G:\game\game_scarlett_master.exe".into();
        let env = s.env();
        #[cfg(windows)]
        assert_eq!(env["VICTORY_GAME_DIR"], r"G:\game");
        assert_eq!(env["VICTORY_SUBMIT_FRAMES"], "2");
        assert_eq!(env["VICTORY_DLSS_FG"], "4");
        assert_eq!(env["VICTORY_FRAME_INTERVAL_MS"], "");
        assert_eq!(env["VICTORY_PORT_CBV"], "0");
        assert_eq!(env["VICTORY_LAND_THREADS"], "4");
    }

    #[test]
    fn extra_overrides_and_round_trips() {
        let mut s = Settings::default();
        s.extra.insert("VICTORY_RELAY".into(), "1".into());
        let env = s.env();
        assert_eq!(env["VICTORY_RELAY"], "1");
        let text = toml::to_string_pretty(&s).unwrap();
        let back: Settings = toml::from_str(&text).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn dlss_off_turns_frame_generation_off() {
        let mut s = Settings::default();
        s.upscaling.dlss = Dlss::Off;
        let env = s.env();
        assert_eq!(env["VICTORY_DLSS_FG"], "0");
        assert_eq!(env["VICTORY_DLSS_FG_DYNAMIC"], "");
    }

    #[test]
    fn choosing_dlss_45_dynamic_enables_dlss_and_sets_native_dynamic_flags() {
        let mut settings = Settings::default();
        settings.upscaling.dlss = Dlss::Off;
        settings.upscaling.frame_gen = FrameGen::Off;
        settings
            .upscaling
            .set_frame_gen_mode(FrameGenMode::Dlss45Dynamic);
        let env = settings.env();
        assert_eq!(
            settings.upscaling.frame_gen_mode(),
            FrameGenMode::Dlss45Dynamic
        );
        assert_eq!(env["VICTORY_DLSS"], "balanced");
        assert_eq!(env["VICTORY_DLSS_FG"], "4");
        assert_eq!(env["VICTORY_DLSS_FG_DYNAMIC"], "1");
        assert_eq!(env["VICTORY_DLSS_FG_TARGET_FPS"], "40");

        settings.upscaling.set_frame_gen_mode(FrameGenMode::Fixed);
        let env = settings.env();
        assert_eq!(env["VICTORY_DLSS_FG_DYNAMIC"], "");
        assert_eq!(env["VICTORY_DLSS_FG_TARGET_FPS"], "");
    }

    #[test]
    fn old_target_based_settings_still_choose_the_runtime_adaptive_mode() {
        let mut settings = Settings::default();
        settings.upscaling.fg_dynamic = false;
        assert_eq!(settings.upscaling.frame_gen_mode(), FrameGenMode::Adaptive);
        let env = settings.env();
        assert_eq!(env["VICTORY_DLSS_FG_DYNAMIC"], "");
        assert_eq!(env["VICTORY_DLSS_FG_TARGET_FPS"], "40");
    }

    #[test]
    fn saves_can_replace_a_file_and_runtime_config_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE_NAME);
        let mut settings = Settings::default();
        settings.save(&file).unwrap();
        settings.display.fullscreen = false;
        settings.save(&file).unwrap();
        assert_eq!(Settings::load(&file).unwrap(), settings);

        std::fs::write(&file, "[paths]\ngame_dir = 'my dump'\n").unwrap();
        assert!(Settings::load(&file).is_err());
    }
}
