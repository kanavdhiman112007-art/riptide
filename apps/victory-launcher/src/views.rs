use std::path::Path;

use eframe::egui::{self, ComboBox, DragValue, Grid, RichText, TextEdit, Ui};
use victory_settings::{Console, Dlss, FrameGen, Pacing, Settings, is_override_key, launch};

use crate::platform::{self, Picker};
use crate::theme::{self, AMBER, MUTED};

pub fn graphics(ui: &mut Ui, settings: &mut Settings, streamline: bool) {
    theme::heading(
        ui,
        "Graphics",
        "Choose the console profile, upscaling and lighting.",
    );
    theme::section(ui, "Display");
    let display = &mut settings.display;
    Grid::new("display").min_col_width(192.0).show(ui, |ui| {
        choice(
            ui,
            "Console profile",
            &mut display.console,
            &[Console::SeriesS, Console::SeriesX],
            console_label,
        );
    });
    ui.checkbox(&mut display.fullscreen, "Start in borderless fullscreen");
    ui.checkbox(&mut display.fps_counter, "Show FPS and video memory");

    ui.add_space(18.0);
    theme::section(ui, "NVIDIA DLSS");
    let upscaling = &mut settings.upscaling;
    Grid::new("upscaling").min_col_width(192.0).show(ui, |ui| {
        choice(
            ui,
            "Super resolution",
            &mut upscaling.dlss,
            &Dlss::ALL,
            Dlss::label,
        );
    });
    if upscaling.dlss != Dlss::Off {
        if !streamline {
            ui.colored_label(
                AMBER,
                "Choose a Streamline folder under Game files to enable DLSS.",
            );
        }
        Grid::new("frame-generation")
            .min_col_width(192.0)
            .show(ui, |ui| {
                choice(
                    ui,
                    "Frame generation",
                    &mut upscaling.frame_gen,
                    &FrameGen::ALL,
                    FrameGen::label,
                );
                if upscaling.frame_gen != FrameGen::Off {
                    number(
                        ui,
                        "Target display FPS",
                        &mut upscaling.fg_target_fps,
                        0..=480,
                        "",
                        "Use 0 for the runtime default.",
                    );
                }
            });
        if upscaling.frame_gen != FrameGen::Off {
            ui.checkbox(
                &mut upscaling.fg_dynamic,
                "Let the driver adjust the multiplier",
            )
            .on_hover_text(
                "Uses dynamic frame generation on supported GPUs with Streamline 2.14 or later.",
            );
            ui.checkbox(
                &mut upscaling.hudless,
                "Keep the HUD sharp in generated frames",
            );
        }
    }

    ui.add_space(18.0);
    theme::section(ui, "Lighting");
    ui.checkbox(
        &mut settings.visuals.ray_tracing,
        "Build ray-traced indirect lighting",
    )
    .on_hover_text("Enables the title's BVH builder. This adds significant rendering work.");
    ui.add(
        egui::Slider::new(&mut settings.visuals.ambient, 0.0..=2.0)
            .step_by(0.05)
            .text("Ambient light"),
    );
}

pub fn performance(ui: &mut Ui, settings: &mut Settings) {
    theme::heading(
        ui,
        "Performance",
        "Adjust frame pacing, worker counts and video memory.",
    );
    theme::section(ui, "Game and startup");
    let performance = &mut settings.performance;
    Grid::new("pacing").min_col_width(192.0).show(ui, |ui| {
        choice(
            ui,
            "Frame pacing",
            &mut performance.pacing,
            &Pacing::ALL,
            Pacing::label,
        );
    });
    ui.checkbox(&mut performance.run_ahead, "Allow one frame of run-ahead")
        .on_hover_text(
            "Lets the game start the next frame earlier and may add a frame of input latency.",
        );
    ui.checkbox(
        &mut performance.precompile,
        "Precompile shaders and pipelines on launch",
    );
    ui.checkbox(
        &mut performance.own_core,
        "Reserve a CPU core for GPU submission",
    );
    ui.checkbox(
        &mut performance.high_priority,
        "Run the game at high Windows priority",
    );

    ui.add_space(18.0);
    theme::section(ui, "CPU workers");
    Grid::new("workers").min_col_width(192.0).show(ui, |ui| {
        number(
            ui,
            "Command lists",
            &mut performance.list_threads,
            1..=32,
            "",
            "Translate GPU command lists.",
        );
        number(
            ui,
            "Memory updates",
            &mut performance.update_threads,
            1..=16,
            "",
            "Refresh copies of game memory.",
        );
        number(
            ui,
            "Copy-back",
            &mut performance.land_threads,
            1..=16,
            "",
            "Return GPU writes to game memory.",
        );
        number(
            ui,
            "Pipeline compilation",
            &mut performance.pipeline_workers,
            1..=64,
            "",
            "Build GPU pipelines while playing.",
        );
        if performance.precompile {
            number(
                ui,
                "Startup compilation",
                &mut performance.precompile_workers,
                1..=64,
                "",
                "Build pipelines before the game starts.",
            );
        }
    });

    ui.add_space(18.0);
    theme::section(ui, "Video memory");
    let memory = &mut settings.memory;
    Grid::new("memory").min_col_width(192.0).show(ui, |ui| {
        number(
            ui,
            "Dedicated reservation",
            &mut memory.vram_reserve_pct,
            0..=100,
            "%",
            "Use 0 to disable the Windows VRAM reservation.",
        );
        number(
            ui,
            "Texture budget",
            &mut memory.texture_room_pct,
            50..=97,
            "%",
            "Share of the card's budget that textures may use.",
        );
        number(
            ui,
            "Buffer cache",
            &mut memory.card_buffers_mb,
            0..=16_384,
            " MiB",
            "Video memory reserved for copies of game buffers.",
        );
        number(
            ui,
            "Address windows",
            &mut memory.card_windows_mb,
            0..=16_384,
            " MiB",
            "Video memory for windows onto game memory.",
        );
        number(
            ui,
            "Render target headroom",
            &mut memory.room_for_targets_mb,
            0..=16_384,
            " MiB",
            "Video memory kept available for render targets.",
        );
        number(
            ui,
            "Streamed texture cap",
            &mut memory.texture_max_side,
            0..=16_384,
            " px",
            "Maximum texture side. Use 0 for full resolution.",
        );
    });
    ui.checkbox(
        &mut memory.wait_resident,
        "Wait for new card buffers to become resident",
    );
}

pub fn files(
    ui: &mut Ui,
    settings: &mut Settings,
    file: &Path,
    frame: &eframe::Frame,
) -> Result<(), String> {
    theme::heading(
        ui,
        "Game files",
        "Choose the runtime and the executable from your own game dump.",
    );
    let paths = &mut settings.paths;
    path_field(
        ui,
        frame,
        file,
        "VIctory runtime",
        "victory.exe",
        &mut paths.victory_exe,
        Some(Picker::Executable),
    )?;
    path_field(
        ui,
        frame,
        file,
        "Game executable",
        "Choose your game's .exe",
        &mut paths.game_exe,
        Some(Picker::Executable),
    )?;
    ui.add_space(10.0);
    theme::section(ui, "Optional locations");
    path_field(
        ui,
        frame,
        file,
        "Runtime configuration",
        "victory.toml next to the runtime",
        &mut paths.config,
        Some(Picker::Config),
    )?;
    path_field(
        ui,
        frame,
        file,
        "Shader and pipeline cache",
        "Use the runtime's cache location",
        &mut paths.cache_dir,
        Some(Picker::Folder),
    )?;
    path_field(
        ui,
        frame,
        file,
        "Saved game data",
        "Use the runtime's save location",
        &mut paths.data_dir,
        Some(Picker::Folder),
    )?;
    path_field(
        ui,
        frame,
        file,
        "NVIDIA Streamline",
        "streamline folder next to the runtime",
        &mut paths.streamline_dir,
        Some(Picker::Folder),
    )?;
    path_field(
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
    theme::heading(
        ui,
        "Advanced",
        "Manage launch behavior and override individual runtime switches.",
    );
    theme::section(ui, "Launcher behavior");
    ui.checkbox(
        &mut settings.launch.show_console,
        "Send runtime output to a visible console",
    )
    .on_hover_text("With this off, output goes to the run log selected under Game files.");
    ui.checkbox(
        &mut settings.launch.close_on_launch,
        "Close this window after launching",
    );

    ui.add_space(18.0);
    theme::section(ui, "Shader options");
    ui.checkbox(
        &mut settings.visuals.water_tiles_fix,
        "Use the water tile allocation fix",
    );
    ui.checkbox(
        &mut settings.visuals.water_edges_fix,
        "Use the water edge fix",
    );
    ui.checkbox(
        &mut settings.upscaling.reflex_sleep,
        "Enable NVIDIA Reflex sleep",
    );
    text_field(ui, "DLSS model preset", &mut settings.upscaling.preset, "j");
    text_field(
        ui,
        "Wave64 shader allowlist",
        &mut settings.visuals.wave_wide_only,
        "Comma-separated shader IDs",
    );

    ui.add_space(18.0);
    theme::section(ui, "Environment overrides");
    ui.label(
        RichText::new(
            "Overrides take precedence over the controls above. An empty value clears the switch.",
        )
        .color(MUTED),
    );
    let mut removed = None;
    for (key, value) in &mut settings.extra {
        ui.push_id(key.as_str(), |ui| {
            let label = ui.label(RichText::new(key.as_str()).monospace());
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 95.0).max(100.0);
                ui.add(
                    TextEdit::singleline(value)
                        .desired_width(width)
                        .hint_text("Unset"),
                )
                .labelled_by(label.id);
                if ui.button("Remove").clicked() {
                    removed = Some(key.clone());
                }
            });
        });
    }
    if let Some(key) = removed {
        settings.extra.remove(&key);
    }
    ui.horizontal(|ui| {
        let field = ui.add(
            TextEdit::singleline(new_key)
                .desired_width(255.0)
                .hint_text("VICTORY_VARIABLE"),
        );
        let key = new_key.trim().to_ascii_uppercase();
        let valid = is_override_key(&key)
            && !settings
                .extra
                .keys()
                .any(|existing| existing.eq_ignore_ascii_case(&key));
        let submit = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        if ui
            .add_enabled(valid, egui::Button::new("Add override"))
            .clicked()
            || (valid && submit)
        {
            settings.extra.insert(key, String::new());
            new_key.clear();
        }
    });
}

pub fn console_label(console: Console) -> &'static str {
    match console {
        Console::SeriesS => "Xbox Series S",
        Console::SeriesX => "Xbox Series X",
    }
}

fn choice<T: Copy + PartialEq>(
    ui: &mut Ui,
    name: &str,
    value: &mut T,
    options: &[T],
    name_of: fn(T) -> &'static str,
) {
    let label = ui.label(name);
    ComboBox::from_id_salt(name)
        .width(192.0)
        .selected_text(name_of(*value))
        .show_ui(ui, |ui| {
            for option in options {
                ui.selectable_value(value, *option, name_of(*option));
            }
        })
        .response
        .labelled_by(label.id);
    ui.end_row();
}

fn number(
    ui: &mut Ui,
    name: &str,
    value: &mut u32,
    range: std::ops::RangeInclusive<u32>,
    suffix: &str,
    hint: &str,
) {
    let label = ui.label(name).on_hover_text(hint);
    ui.add(DragValue::new(value).range(range).suffix(suffix))
        .labelled_by(label.id)
        .on_hover_text(hint);
    ui.end_row();
}

fn text_field(ui: &mut Ui, name: &str, value: &mut String, hint: &str) {
    let label = ui.label(name);
    ui.add(
        TextEdit::singleline(value)
            .hint_text(hint)
            .desired_width(f32::INFINITY),
    )
    .labelled_by(label.id);
}

fn path_field(
    ui: &mut Ui,
    frame: &eframe::Frame,
    file: &Path,
    name: &str,
    hint: &str,
    value: &mut String,
    browse: Option<Picker>,
) -> Result<(), String> {
    let label = ui.label(name);
    ui.horizontal(|ui| -> Result<(), String> {
        let width = if browse.is_some() {
            (ui.available_width() - 102.0).max(100.0)
        } else {
            ui.available_width()
        };
        ui.add(
            TextEdit::singleline(value)
                .hint_text(hint)
                .desired_width(width),
        )
        .labelled_by(label.id);
        if let Some(kind) = browse
            && ui.button("Browse…").clicked()
            && let Some(path) =
                platform::pick(frame, kind, launch::resolve_path(file, value).as_deref())?
        {
            *value = path;
        }
        Ok(())
    })
    .inner?;
    ui.add_space(6.0);
    Ok(())
}
