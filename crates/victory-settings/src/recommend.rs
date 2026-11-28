//! Starting values based on the PC's hardware and the Series S speed preset.

use crate::hardware::{Hardware, Vendor};
use crate::{Console, Dlss, FrameGen, Memory, Performance, Settings, Upscaling, Visuals};

/// Replace the graphics and performance settings. File locations, launch
/// preferences, and explicit overrides belong to the player.
pub fn apply(settings: &mut Settings, pc: &Hardware) {
    let cores = pc.cores.max(1);
    let enough_ram = pc.ram_gb >= 24.0;
    let workers = pc
        .threads
        .saturating_sub(2)
        .clamp(1, if enough_ram { 14 } else { 4 });
    settings.performance = Performance {
        run_ahead: cores >= 6 && enough_ram,
        list_threads: cores.clamp(1, 12),
        update_threads: cores.saturating_sub(2).clamp(1, 8),
        land_threads: (cores / 2).clamp(1, 6),
        pipeline_workers: (cores / 3 + 1).clamp(1, if enough_ram { 6 } else { 3 }),
        precompile: enough_ram,
        precompile_workers: workers,
        own_core: cores >= 8,
        high_priority: cores >= 8 && enough_ram,
        ..Performance::default()
    };

    let vram = pc.vram_gb();
    settings.memory = memory_for(vram);
    settings.upscaling = upscaling_for(pc, vram);
    settings.display.console = Console::SeriesS;
    settings.visuals = Visuals::default();
    settings.profile = "Configured for this PC".into();
}

fn memory_for(vram: u32) -> Memory {
    let mut memory = Memory::default();
    match vram {
        0..=6 => {
            memory.vram_reserve_pct = if vram == 0 { 0 } else { 75 };
            memory.texture_room_pct = 80;
            memory.card_buffers_mb = 256;
            memory.card_windows_mb = 128;
            memory.room_for_targets_mb = 768;
            memory.texture_max_side = 1024;
        }
        7..=10 => {
            memory.vram_reserve_pct = 80;
            memory.texture_room_pct = 85;
            memory.card_buffers_mb = 512;
            memory.card_windows_mb = 256;
            memory.room_for_targets_mb = 1024;
            memory.texture_max_side = 2048;
        }
        16.. => {
            memory.card_buffers_mb = 1536;
            memory.card_windows_mb = 1024;
        }
        _ => {}
    }
    memory
}

fn upscaling_for(pc: &Hardware, _vram: u32) -> Upscaling {
    let name = pc.gpu.to_ascii_lowercase();
    let rtx = pc.vendor == Vendor::Nvidia && name.contains("rtx ");
    Upscaling {
        dlss: match (rtx, pc.height) {
            (false, _) => Dlss::Off,
            (true, 1920..) => Dlss::Performance,
            _ => Dlss::Balanced,
        },
        // Frame generation stays off whatever the card: with it running, the
        // real frames light faces wrong (a flat white patch where the sun
        // falls on skin, runs fgon/fgoff of 2026-11-28 on an RTX 5070), so
        // players turn it on themselves until that is fixed.
        frame_gen: FrameGen::Off,
        fg_dynamic: false,
        fg_target_fps: 0,
        ..Upscaling::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smaller_amd_system_keeps_paths_and_overrides_and_uses_less_memory() {
        let pc = Hardware {
            cores: 4,
            threads: 8,
            ram_gb: 16.0,
            vendor: Vendor::Amd,
            vram_mb: 8 * 1024,
            ..Hardware::default()
        };
        let mut settings = Settings::default();
        settings.paths.game_exe = "my dump/title.exe".into();
        settings.paths.data_dir = "existing saves".into();
        settings.extra.insert("VICTORY_RELAY".into(), "1".into());
        settings.display.fullscreen = false;
        apply(&mut settings, &pc);

        assert_eq!(settings.paths.game_exe, "my dump/title.exe");
        assert_eq!(settings.paths.data_dir, "existing saves");
        assert!(!settings.display.fullscreen);
        assert_eq!(settings.env()["VICTORY_RELAY"], "1");
        assert_eq!(settings.upscaling.dlss, Dlss::Off);
        assert_eq!(settings.upscaling.frame_gen, FrameGen::Off);
        assert_eq!(settings.memory.texture_max_side, 2048);
        assert_eq!(settings.performance.list_threads, 4);
        assert!(!settings.performance.precompile);
    }

    #[test]
    fn frame_generation_is_never_recommended_while_it_lights_faces_wrong() {
        let mut pc = Hardware {
            vendor: Vendor::Nvidia,
            gpu: "NVIDIA GeForce RTX 5070".into(),
            vram_mb: 12 * 1024,
            refresh_hz: 200,
            ..Hardware::default()
        };
        for gpu in [
            "NVIDIA GeForce RTX 5070",
            "NVIDIA GeForce RTX 4070 Laptop GPU",
            "NVIDIA GeForce RTX 3070",
        ] {
            pc.gpu = gpu.into();
            let up = upscaling_for(&pc, 12);
            assert_eq!(up.frame_gen, FrameGen::Off, "{gpu}");
            assert_ne!(up.dlss, Dlss::Off, "{gpu}");
        }
    }
}
