use std::path::Path;

use eframe::egui::{self, ComboBox, DragValue, RichText, TextEdit, Ui};
use victory_settings::{
    Console, Dlss, FrameGen, FrameGenMode, Pacing, Settings, is_override_key, launch,
};

use crate::platform::{self, Picker};
use crate::theme::{self, ACCENT, ERROR, SUCCESS, TEXT, TEXT_2, WARNING};

pub fn graphics(ui: &mut Ui, settings: &mut Settings, streamline: bool) {
    theme::group(ui, "Display");
    let display = &mut settings.display;
    theme::setting(
        ui,
        "Console profile",
        "Series S is lighter and is what this build is tuned for.",
        |ui| {
            theme::selector(
                ui,
                &mut display.console,
                &[Console::SeriesS, Console::SeriesX],
                console_label,
            );
        },
    );
    theme::toggle(
        ui,
        "Borderless fullscreen",
        "F11 or Alt+Enter switches while playing.",
        &mut display.fullscreen,
    );
    theme::toggle(
        ui,
        "Performance overlay",
        "Frame rate, latency and video memory in the corner.",
        &mut display.fps_counter,
    );

    theme::group(ui, "NVIDIA DLSS");
    let upscaling = &mut settings.upscaling;
    theme::setting(
        ui,
        "Super Resolution",
        "Renders at a lower resolution and upscales with DLSS.",
        |ui| {
            combo(ui, "dlss", &mut upscaling.dlss, &Dlss::ALL, Dlss::label);
        },
    );
    let current = upscaling.frame_gen_mode();
    let mut mode = current;
    theme::setting(
        ui,
        "Frame generation",
        "Generated frames between real ones. Faces can render too bright with it on.",
        |ui| {
            theme::selector(ui, &mut mode, &FrameGenMode::ALL, FrameGenMode::label);
        },
    );
    if mode != current {
        upscaling.set_frame_gen_mode(mode);
    }
    if mode != FrameGenMode::Off {
        let (title, detail) = if mode == FrameGenMode::Fixed {
            ("Multiplier", "Frames shown for each real frame.")
        } else {
            (
                "Maximum multiplier",
                "The most frames shown for each real frame.",
            )
        };
        theme::setting(ui, title, detail, |ui| {
            theme::selector(
                ui,
                &mut upscaling.frame_gen,
                &FrameGen::MULTIPLIERS,
                FrameGen::label,
            );
        });
        match mode {
            FrameGenMode::Dlss45Dynamic => {
                theme::setting(
                    ui,
                    "Target frame rate",
                    "0 targets your display's refresh rate. The NVIDIA driver picks the multiplier.",
                    |ui| {
                        ui.add(
                            DragValue::new(&mut upscaling.fg_target_fps)
                                .range(0..=480)
                                .suffix(" fps"),
                        );
                    },
                );
            }
            FrameGenMode::Adaptive => {
                theme::setting(
                    ui,
                    "Target frame rate",
                    "Riptide moves the multiplier toward this rate.",
                    |ui| {
                        ui.add(
                            DragValue::new(&mut upscaling.fg_target_fps)
                                .range(1..=480)
                                .suffix(" fps"),
                        );
                    },
                );
            }
            _ => {}
        }
        theme::toggle(
            ui,
            "Sharp HUD in generated frames",
            "Generates frames from the picture without the HUD.",
            &mut upscaling.hudless,
        );
    }
    if settings.upscaling.dlss != Dlss::Off && !streamline {
        note(
            ui,
            WARNING,
            "DLSS needs NVIDIA Streamline. Choose its folder under Game files.",
        );
    }
    if settings.upscaling.frame_gen_mode() == FrameGenMode::Dlss45Dynamic {
        note(
            ui,
            TEXT_2,
            "DLSS 4.5 Dynamic needs Streamline 2.14 or later and a GeForce RTX 50 series card.",
        );
    }

    theme::group(ui, "Lighting");
    theme::toggle(
        ui,
        "Ray-traced indirect lighting",
        "The game's own ray tracing. Much slower on PC.",
        &mut settings.visuals.ray_tracing,
    );
    theme::setting(
        ui,
        "Ambient light",
        "Brightness of indirect light. 0.80 is the tested value.",
        |ui| {
            ui.add(
                egui::Slider::new(&mut settings.visuals.ambient, 0.0..=2.0)
                    .step_by(0.05)
                    .fixed_decimals(2),
            );
        },
    );
}

pub fn performance(ui: &mut Ui, settings: &mut Settings) {
    theme::group(ui, "Game and startup");
    let p = &mut settings.performance;
    theme::setting(
        ui,
        "Frame rate cap",
        "The game's own 30 fps, or its 40 fps console mode.",
        |ui| {
            combo(ui, "pacing", &mut p.pacing, &Pacing::ALL, Pacing::label);
        },
    );
    theme::toggle(
        ui,
        "Run ahead one frame",
        "About 4% more frames, one frame more input delay.",
        &mut p.run_ahead,
    );
    theme::toggle(
        ui,
        "Compile shaders before starting",
        "Fewer stutters in game. The first start takes several minutes.",
        &mut p.precompile,
    );
    theme::toggle(
        ui,
        "Dedicated core for GPU work",
        "Keeps other work off the thread every frame waits for.",
        &mut p.own_core,
    );
    theme::toggle(
        ui,
        "High priority",
        "Windows favours the game over programs in the background.",
        &mut p.high_priority,
    );

    theme::group(ui, "CPU threads");
    number(
        ui,
        "Command lists",
        "Translate the game's GPU commands.",
        &mut p.list_threads,
        1..=32,
        "",
    );
    number(
        ui,
        "Memory updates",
        "Refresh copies of game memory.",
        &mut p.update_threads,
        1..=16,
        "",
    );
    number(
        ui,
        "Copy-back",
        "Return GPU results to game memory.",
        &mut p.land_threads,
        1..=16,
        "",
    );
    number(
        ui,
        "Pipelines in game",
        "Build new GPU pipelines while you play.",
        &mut p.pipeline_workers,
        1..=64,
        "",
    );
    if p.precompile {
        number(
            ui,
            "Pipelines at startup",
            "Used by the startup compile.",
            &mut p.precompile_workers,
            1..=64,
            "",
        );
    }

    theme::group(ui, "Video memory");
    let m = &mut settings.memory;
    number(
        ui,
        "Reservation",
        "Share of the card reserved for the game. 0 turns it off.",
        &mut m.vram_reserve_pct,
        0..=100,
        " %",
    );
    number(
        ui,
        "Texture budget",
        "Share of the card's budget textures may use.",
        &mut m.texture_room_pct,
        50..=97,
        " %",
    );
    number(
        ui,
        "Buffer cache",
        "Video memory for copies of game buffers.",
        &mut m.card_buffers_mb,
        0..=16_384,
        " MB",
    );
    number(
        ui,
        "Address windows",
        "Video memory for windows onto game memory.",
        &mut m.card_windows_mb,
        0..=16_384,
        " MB",
    );
    number(
        ui,
        "Render target headroom",
        "Kept free for render targets.",
        &mut m.room_for_targets_mb,
        0..=16_384,
        " MB",
    );
    number(
        ui,
        "Texture size cap",
        "0 keeps full resolution. Lower saves video memory and costs sharpness.",
        &mut m.texture_max_side,
        0..=16_384,
        " px",
    );
    theme::toggle(
        ui,
        "Wait for new buffers",
        "Safer on cards that are short of video memory.",
        &mut m.wait_resident,
    );
}

pub fn files(
    ui: &mut Ui,
    settings: &mut Settings,
    file: &Path,
    frame: &eframe::Frame,
) -> Result<(), String> {
    let paths = &mut settings.paths;
    theme::group(ui, "Required");
    path(
        ui,
        frame,
        file,
        "VIctory runtime",
        "victory.exe",
        &mut paths.victory_exe,
        Some(Picker::Executable),
    )?;
    path(
        ui,
        frame,
        file,
        "Game executable",
        "Your game's .exe",
        &mut paths.game_exe,
        Some(Picker::Executable),
    )?;
    theme::group(ui, "Optional");
    path(
        ui,
        frame,
        file,
        "Runtime configuration",
        "victory.toml next to the runtime",
        &mut paths.config,
        Some(Picker::Config),
    )?;
    path(
        ui,
        frame,
        file,
        "Shader cache",
        "The runtime's cache folder",
        &mut paths.cache_dir,
        Some(Picker::Folder),
    )?;
    path(
        ui,
        frame,
        file,
        "Saved games",
        "The runtime's save folder",
        &mut paths.data_dir,
        Some(Picker::Folder),
    )?;
    path(
        ui,
        frame,
        file,
        "NVIDIA Streamline",
        "streamline folder next to the runtime",
        &mut paths.streamline_dir,
        Some(Picker::Folder),
    )?;
    path(
        ui,
        frame,
        file,
        "Run log",
        "Path to a log file",
        &mut paths.log_file,
        None,
    )?;
    Ok(())
}

pub fn advanced(ui: &mut Ui, settings: &mut Settings, new_key: &mut String) {
    theme::group(ui, "Launcher");
    theme::toggle(
        ui,
        "Show the game's console window",
        "Off: output goes to the run log and this window shows progress.",
        &mut settings.launch.show_console,
    );
    theme::toggle(
        ui,
        "Close the launcher after starting",
        "",
        &mut settings.launch.close_on_launch,
    );

    theme::group(ui, "Shader options");
    theme::toggle(
        ui,
        "Water tile fix",
        "No dark patches on open water.",
        &mut settings.visuals.water_tiles_fix,
    );
    theme::toggle(
        ui,
        "Water edge fix",
        "No dark blocks where water meets people, boats and trees.",
        &mut settings.visuals.water_edges_fix,
    );
    theme::toggle(
        ui,
        "NVIDIA Reflex sleep",
        "Lower latency. Can cost frame rate with this runtime.",
        &mut settings.upscaling.reflex_sleep,
    );
    theme::setting(
        ui,
        "DLSS model preset",
        "j is the transformer model.",
        |ui| {
            ui.add(
                TextEdit::singleline(&mut settings.upscaling.preset)
                    .hint_text("j")
                    .desired_width(60.0),
            );
        },
    );
    theme::setting(
        ui,
        "Wave64 shader list",
        "Shader IDs that run in their 64-lane form.",
        |ui| {
            ui.add(
                TextEdit::singleline(&mut settings.visuals.wave_wide_only)
                    .hint_text("Comma-separated IDs")
                    .desired_width(240.0),
            );
        },
    );

    theme::group(ui, "Environment overrides");
    theme::card(ui, None, |ui| {
        ui.label(
            RichText::new(
                "Overrides win over every setting above. An empty value clears the switch.",
            )
            .size(12.0)
            .color(TEXT_2),
        );
        ui.add_space(6.0);
        let mut removed = None;
        for (key, value) in &mut settings.extra {
            ui.push_id(key.as_str(), |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(key.as_str()).monospace().color(ACCENT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::button(ui, true, "Remove").clicked() {
                            removed = Some(key.clone());
                        }
                        ui.add(
                            TextEdit::singleline(value)
                                .desired_width(200.0)
                                .hint_text("Unset"),
                        );
                    });
                });
            });
        }
        if let Some(key) = removed {
            settings.extra.remove(&key);
        }
        ui.horizontal(|ui| {
            let field = ui.add(
                TextEdit::singleline(new_key)
                    .desired_width(260.0)
                    .hint_text("VICTORY_VARIABLE"),
            );
            let key = new_key.trim().to_ascii_uppercase();
            let valid = is_override_key(&key)
                && !settings
                    .extra
                    .keys()
                    .any(|existing| existing.eq_ignore_ascii_case(&key));
            let submit =
                field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if theme::button(ui, valid, "Add override").clicked() || (valid && submit) {
                settings.extra.insert(key, String::new());
                new_key.clear();
            }
        });
    });
}

pub fn console_label(console: Console) -> &'static str {
    match console {
        Console::SeriesS => "Series S",
        Console::SeriesX => "Series X",
    }
}

fn note(ui: &mut Ui, color: egui::Color32, text: &str) {
    ui.add_space(2.0);
    ui.label(RichText::new(text).size(12.0).color(color));
    ui.add_space(4.0);
}

fn combo<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: &str,
    value: &mut T,
    options: &[T],
    name_of: fn(T) -> &'static str,
) {
    ComboBox::from_id_salt(id)
        .width(240.0)
        .selected_text(name_of(*value))
        .show_ui(ui, |ui| {
            for option in options {
                ui.selectable_value(value, *option, name_of(*option));
            }
        });
}

fn number(
    ui: &mut Ui,
    title: &str,
    detail: &str,
    value: &mut u32,
    range: std::ops::RangeInclusive<u32>,
    suffix: &str,
) {
    theme::setting(ui, title, detail, |ui| {
        ui.add_sized(
            [110.0, 30.0],
            DragValue::new(value).range(range).suffix(suffix),
        );
    });
}

fn path(
    ui: &mut Ui,
    frame: &eframe::Frame,
    file: &Path,
    name: &str,
    hint: &str,
    value: &mut String,
    browse: Option<Picker>,
) -> Result<(), String> {
    let exists = launch::resolve_path(file, value).is_some_and(|p| p.exists());
    theme::card(ui, None, |ui| -> Result<(), String> {
        ui.horizontal(|ui| {
            ui.label(RichText::new(name).color(TEXT));
            if !value.trim().is_empty() {
                let (mark, color) = if exists {
                    ("Found", SUCCESS)
                } else {
                    ("Not found", ERROR)
                };
                ui.label(RichText::new(mark).size(12.0).color(color));
            }
        });
        ui.horizontal(|ui| -> Result<(), String> {
            let width = if browse.is_some() {
                (ui.available_width() - 92.0).max(100.0)
            } else {
                ui.available_width()
            };
            ui.add(
                TextEdit::singleline(value)
                    .hint_text(hint)
                    .desired_width(width),
            );
            if let Some(kind) = browse
                && theme::button(ui, true, "Browse…").clicked()
                && let Some(path) =
                    platform::pick(frame, kind, launch::resolve_path(file, value).as_deref())?
            {
                *value = path;
            }
            Ok(())
        })
        .inner
    })
    .0
}
