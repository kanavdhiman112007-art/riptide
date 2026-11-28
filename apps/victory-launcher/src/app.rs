use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::Duration;

use eframe::egui::{self, Color32, RichText, Sense, Ui, pos2, vec2};
use victory_settings::hardware::{self, Hardware};
use victory_settings::{Dlss, FrameGenMode, Settings, launch, recommend};

use crate::monitor::{Monitor, Stage};
use crate::theme::{
    self, ACCENT, CANVAS, CARD_HOVER, ERROR, Icon, RAIL, SELECTED, SUCCESS, TEXT, TEXT_2, WARNING,
};
use crate::{platform, views};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Overview,
    Graphics,
    Performance,
    Files,
    Advanced,
}

impl Page {
    const ALL: [Page; 5] = [
        Self::Overview,
        Self::Graphics,
        Self::Performance,
        Self::Files,
        Self::Advanced,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Overview => "Home",
            Self::Graphics => "Graphics",
            Self::Performance => "Performance",
            Self::Files => "Game files",
            Self::Advanced => "Advanced",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Overview => Icon::Home,
            Self::Graphics => Icon::Display,
            Self::Performance => Icon::Bolt,
            Self::Files => Icon::Folder,
            Self::Advanced => Icon::Sliders,
        }
    }
}

pub struct Launcher {
    file: PathBuf,
    settings: Settings,
    saved: Option<Settings>,
    pc: Hardware,
    page: Page,
    notice: Option<(Color32, String)>,
    extra_key: String,
    running: Option<Child>,
    /// The run started last (kept after it ends, for its last state).
    monitor: Option<Monitor>,
    /// Start the game at the first frame (`--play`).
    autostart: bool,
}

impl Launcher {
    pub fn new(file: PathBuf) -> Self {
        let mut app = Self {
            file,
            settings: Settings::default(),
            saved: None,
            pc: hardware::detect(),
            page: Page::Overview,
            notice: None,
            extra_key: String::new(),
            running: None,
            monitor: None,
            autostart: false,
        };
        app.reload();
        if app.saved.is_some() && !app.file.is_file() {
            recommend::apply(&mut app.settings, &app.pc);
        }
        app
    }

    /// Opens on another page (`--page home|graphics|performance|files|advanced`).
    pub fn on_page(mut self, name: &str) -> Self {
        self.page = match name.to_ascii_lowercase().as_str() {
            "graphics" => Page::Graphics,
            "performance" => Page::Performance,
            "files" | "game-files" => Page::Files,
            "advanced" => Page::Advanced,
            _ => Page::Overview,
        };
        self
    }

    /// Starts the game as soon as the window shows (`--play`).
    pub fn play_on_start(mut self) -> Self {
        self.autostart = true;
        self
    }

    fn reload(&mut self) {
        match Settings::load(&self.file) {
            Ok(settings) => {
                self.saved = Some(settings.clone());
                self.settings = settings;
                self.notice = None;
            }
            Err(error) => {
                self.saved = None;
                self.notice = Some((ERROR, format!("Couldn't read the settings file. {error}")));
            }
        }
    }

    fn dirty(&self) -> bool {
        self.saved
            .as_ref()
            .is_some_and(|saved| *saved != self.settings)
            || !self.file.is_file()
    }

    /// Writes the settings (they save as they change, as in Windows Settings).
    fn save(&mut self) -> Result<(), String> {
        let current = Settings::load(&self.file)?;
        if self.file.is_file() && self.saved.as_ref() != Some(&current) {
            return Err(
                "The settings file changed on disk. Reload it from Advanced to keep editing."
                    .into(),
            );
        }
        self.settings.save(&self.file)?;
        self.saved = Some(self.settings.clone());
        Ok(())
    }

    fn play(&mut self, ctx: &egui::Context) -> Result<(), String> {
        if self.running.is_some() {
            return Ok(());
        }
        if self.dirty() {
            self.save()?;
        } else if self.saved.as_ref() != Some(&Settings::load(&self.file)?) {
            return Err(
                "New settings are on disk. Reload them from Advanced before playing.".into(),
            );
        }
        let log = if self.settings.launch.show_console {
            None
        } else {
            launch::resolve_path(&self.file, &self.settings.paths.log_file)
        };
        // Follows what the log gains from here on.
        let monitor = Monitor::new(log);
        self.running = Some(launch::start(&self.settings, &self.file)?);
        self.monitor = Some(monitor);
        self.notice = None;
        self.page = Page::Overview;
        if self.settings.launch.close_on_launch {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        Ok(())
    }

    fn poll_child(&mut self, ctx: &egui::Context) {
        if let Some(monitor) = self.monitor.as_mut() {
            monitor.poll();
        }
        if let Some(child) = self.running.as_mut() {
            match child.try_wait() {
                Ok(None) => ctx.request_repaint_after(Duration::from_millis(500)),
                Ok(Some(status)) => {
                    self.running = None;
                    if let Some(monitor) = self.monitor.as_mut() {
                        monitor.poll();
                    }
                    if !status.success() {
                        let detail = self
                            .monitor
                            .as_ref()
                            .and_then(|m| m.last_error.clone())
                            .unwrap_or_default();
                        self.notice = Some((
                            ERROR,
                            format!("The game stopped unexpectedly ({status}). {detail}"),
                        ));
                    }
                }
                Err(error) => {
                    self.notice = Some((ERROR, format!("Couldn't check the game. {error}")))
                }
            }
        }
    }

    fn has_file(&self, value: &str) -> bool {
        launch::resolve_path(&self.file, value).is_some_and(|path| path.is_file())
    }

    fn ready(&self) -> bool {
        self.saved.is_some()
            && self.has_file(&self.settings.paths.victory_exe)
            && self.has_file(&self.settings.paths.game_exe)
    }

    fn nav(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            theme::mark(ui, 26.0);
            ui.add_space(4.0);
            ui.label(
                RichText::new("Riptide")
                    .font(theme::semibold(17.0))
                    .color(TEXT),
            );
        });
        ui.add_space(24.0);
        for page in Page::ALL {
            let selected = self.page == page;
            let (rect, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
            if selected {
                ui.painter().rect_filled(rect, 4, SELECTED);
            } else if response.hovered() {
                ui.painter().rect_filled(rect, 4, CARD_HOVER);
            }
            let color = if selected { ACCENT } else { TEXT };
            let icon = egui::Rect::from_center_size(
                pos2(rect.left() + 22.0, rect.center().y),
                vec2(17.0, 17.0),
            );
            theme::draw_icon(ui, icon, page.icon(), color);
            ui.painter().text(
                pos2(rect.left() + 44.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                page.label(),
                if selected {
                    theme::semibold(14.0)
                } else {
                    egui::FontId::proportional(14.0)
                },
                color,
            );
            if response.has_focus() {
                ui.painter().rect_stroke(
                    rect,
                    4,
                    egui::Stroke::new(2.0_f32, TEXT),
                    egui::StrokeKind::Inside,
                );
            }
            if response.clicked() {
                self.page = page;
            }
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::SelectableLabel,
                    true,
                    selected,
                    page.label(),
                )
            });
            ui.add_space(2.0);
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.label(
                RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION")))
                    .size(12.0)
                    .color(TEXT_2),
            );
            let (text, color) = if self.saved.is_none() {
                ("Settings file needs attention", ERROR)
            } else {
                ("Settings save automatically", TEXT_2)
            };
            ui.label(RichText::new(text).size(12.0).color(color));
        });
    }

    /// Play: big on Home, compact in the other pages' headers.
    fn play_button(&mut self, ui: &mut Ui, ctx: &egui::Context, size: egui::Vec2) {
        let active = self.running.is_some();
        let label = if active { "Running" } else { "Play" };
        if theme::accent_button(ui, self.ready() && !active, label, size).clicked()
            && let Err(error) = self.play(ctx)
        {
            self.notice = Some((ERROR, error));
        }
    }

    fn home(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let active = self.running.is_some();
        let ready = self.ready();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                let stage = self.monitor.as_ref().map(|m| m.stage);
                let title = if active {
                    match stage {
                        Some(Stage::Playing) => "Playing",
                        Some(Stage::Menus) => "In menus",
                        Some(Stage::Console) => "Running",
                        _ => "Starting the game",
                    }
                } else if ready {
                    "Ready to play"
                } else {
                    "Set up your game"
                };
                ui.label(RichText::new(title).font(theme::bold(40.0)).color(TEXT));
                let line = if active {
                    "The game is running with the settings below.".to_string()
                } else if ready {
                    match self.settings.profile.trim() {
                        "" => "Press Play to start the game.".to_string(),
                        profile => format!("{profile}. Settings save automatically."),
                    }
                } else {
                    "Choose the VIctory runtime and your game's executable under Game files."
                        .to_string()
                };
                ui.label(RichText::new(line).color(TEXT_2));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ready || active {
                    self.play_button(ui, ctx, vec2(200.0, 56.0));
                } else if theme::button(ui, true, "Choose game files").clicked() {
                    self.page = Page::Files;
                }
            });
        });
        ui.add_space(28.0);

        if let Some(monitor) = &self.monitor {
            theme::group(ui, "Current run");
            self.run_card(ui, monitor, active);
            ui.add_space(12.0);
        }

        theme::group(ui, "Launch settings");
        let s = &self.settings;
        let graphics = self.summary();
        let performance = format!(
            "Run-ahead {} · {} command-list threads · {} MB buffer cache",
            if s.performance.run_ahead { "on" } else { "off" },
            s.performance.list_threads,
            s.memory.card_buffers_mb
        );
        let files = if self.has_file(&s.paths.game_exe) && self.has_file(&s.paths.victory_exe) {
            "Runtime and game found".to_string()
        } else {
            "Choose the runtime and your game's executable".to_string()
        };
        if theme::link(ui, Icon::Display, "Graphics", &graphics).clicked() {
            self.page = Page::Graphics;
        }
        if theme::link(ui, Icon::Bolt, "Performance", &performance).clicked() {
            self.page = Page::Performance;
        }
        if theme::link(ui, Icon::Folder, "Game files", &files).clicked() {
            self.page = Page::Files;
        }

        theme::group(ui, "This PC");
        let pc = self.pc.clone();
        theme::card(ui, None, |ui| {
            let rows = [
                (
                    "Graphics card",
                    if pc.vram_mb == 0 {
                        pc.gpu.clone()
                    } else {
                        format!("{} · {:.0} GB", pc.gpu.trim(), pc.vram_mb as f64 / 1024.0)
                    },
                ),
                (
                    "Processor",
                    format!(
                        "{} · {} cores, {} threads",
                        pc.cpu.trim(),
                        pc.cores,
                        pc.threads
                    ),
                ),
                (
                    "Memory",
                    format!(
                        "{:.0} GB RAM · {:.0} GB commit limit",
                        pc.ram_gb, pc.commit_gb
                    ),
                ),
                (
                    "Display",
                    if pc.width == 0 {
                        "Unknown".into()
                    } else {
                        format!("{} × {} at {} Hz", pc.width, pc.height, pc.refresh_hz)
                    },
                ),
            ];
            egui::Grid::new("pc")
                .num_columns(2)
                .spacing(vec2(24.0, 8.0))
                .show(ui, |ui| {
                    for (name, value) in rows {
                        ui.label(RichText::new(name).color(TEXT_2));
                        ui.label(RichText::new(value).color(TEXT));
                        ui.end_row();
                    }
                });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if theme::button(ui, !active, "Configure for this PC").clicked() {
                    self.pc = hardware::detect();
                    recommend::apply(&mut self.settings, &self.pc);
                    self.notice = Some((SUCCESS, "Settings for this PC applied.".into()));
                }
                ui.label(
                    RichText::new("Sets threads, video memory and DLSS from your hardware.")
                        .size(12.0)
                        .color(TEXT_2),
                );
            });
        });
        if !self.settings.extra.is_empty() {
            ui.label(
                RichText::new("Advanced overrides are active.")
                    .size(12.0)
                    .color(WARNING),
            );
        }
    }

    /// One line on how the game will start.
    fn summary(&self) -> String {
        let s = &self.settings;
        let dlss = if s.upscaling.dlss == Dlss::Off {
            "DLSS off".to_string()
        } else {
            format!("DLSS {}", s.upscaling.dlss.label())
        };
        let mode = s.upscaling.frame_gen_mode();
        let fg = if mode == FrameGenMode::Off {
            "frame generation off".to_string()
        } else {
            format!("{} {}", mode.label(), s.upscaling.frame_gen.label())
        };
        format!(
            "{} · {dlss} · {fg}",
            views::console_label(s.display.console)
        )
    }

    fn run_card(&self, ui: &mut Ui, monitor: &Monitor, active: bool) {
        theme::card(ui, None, |ui| {
            let secs = monitor.elapsed().as_secs();
            ui.horizontal(|ui| {
                let stage = if active {
                    monitor.stage.label()
                } else {
                    "Finished"
                };
                ui.label(RichText::new(stage).font(theme::semibold(18.0)).color(TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{}:{:02}", secs / 60, secs % 60)).color(TEXT_2),
                    );
                });
            });
            if monitor.stage != Stage::Console {
                let steps = [
                    Stage::Compiling,
                    Stage::Loading,
                    Stage::Menus,
                    Stage::Playing,
                ];
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for (i, step) in steps.iter().enumerate() {
                        let now = active && monitor.stage == *step;
                        let done = monitor.stage > *step || (!active && monitor.stage >= *step);
                        let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                        if now || done {
                            ui.painter().circle_filled(
                                dot.center(),
                                4.0,
                                if now { ACCENT } else { TEXT },
                            );
                        } else {
                            ui.painter().circle_stroke(
                                dot.center(),
                                3.5,
                                egui::Stroke::new(1.0_f32, TEXT_2),
                            );
                        }
                        ui.label(
                            RichText::new(step.label())
                                .size(12.0)
                                .color(if now || done { TEXT } else { TEXT_2 }),
                        );
                        if i + 1 < steps.len() {
                            ui.add_space(8.0);
                        }
                    }
                });
            }
            if let Some((done, total)) = monitor.precompile
                && total > 0
                && monitor.stage <= Stage::Loading
            {
                ui.add_space(4.0);
                theme::progress(ui, done as f32 / total as f32);
                ui.label(
                    RichText::new(format!("Shaders {done} of {total} ready"))
                        .size(12.0)
                        .color(TEXT_2),
                );
            }
            if let Some(fps) = monitor.fps
                && monitor.stage >= Stage::Menus
            {
                ui.label(RichText::new(format!("{fps:.1} fps")).color(TEXT));
            }
            // (While it runs, error lines in the log are usually harmless.)
            if !active && let Some(error) = &monitor.last_error {
                ui.label(RichText::new(error).size(12.0).color(ERROR));
            }
            let log = launch::resolve_path(&self.file, &self.settings.paths.log_file);
            if theme::button(
                ui,
                log.as_deref().is_some_and(Path::is_file),
                "Open run log",
            )
            .clicked()
                && let Some(log) = log
            {
                let _ = platform::open_log(&log);
            }
        });
    }
}

impl eframe::App for Launcher {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.poll_child(ctx);
        if self.autostart {
            self.autostart = false;
            if let Err(error) = self.play(ctx) {
                self.notice = Some((ERROR, error));
            }
        }

        egui::SidePanel::left("navigation")
            .exact_width(236.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(RAIL)
                    .inner_margin(egui::Margin::symmetric(12, 18)),
            )
            .show(ctx, |ui| self.nav(ui));

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(CANVAS))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::new()
                            .inner_margin(egui::Margin {
                                left: 36,
                                right: 36,
                                top: 32,
                                bottom: 32,
                            })
                            .show(ui, |ui| {
                                ui.set_max_width(880.0);
                                if let Some((color, message)) = self.notice.clone()
                                    && theme::info_bar(ui, color, &message)
                                {
                                    self.notice = None;
                                }
                                let before = self.settings.clone();
                                if self.page == Page::Overview {
                                    self.home(ui, ctx);
                                } else {
                                    let title = self.page.label();
                                    theme::page_header(ui, title, |ui| {
                                        self.play_button(ui, ctx, vec2(120.0, 36.0))
                                    });
                                }
                                match self.page {
                                    Page::Overview => {}
                                    Page::Graphics => {
                                        let streamline = launch::streamline_available(
                                            &self.settings,
                                            &self.file,
                                        );
                                        views::graphics(ui, &mut self.settings, streamline);
                                    }
                                    Page::Performance => views::performance(ui, &mut self.settings),
                                    Page::Files => {
                                        if let Err(error) =
                                            views::files(ui, &mut self.settings, &self.file, frame)
                                        {
                                            self.notice = Some((ERROR, error));
                                        }
                                    }
                                    Page::Advanced => {
                                        views::advanced(
                                            ui,
                                            &mut self.settings,
                                            &mut self.extra_key,
                                        );
                                        theme::group(ui, "Settings file");
                                        theme::card(ui, None, |ui| {
                                            ui.label(
                                                RichText::new(self.file.display().to_string())
                                                    .monospace()
                                                    .color(TEXT_2),
                                            );
                                            if theme::button(ui, true, "Reload from disk").clicked()
                                            {
                                                self.reload();
                                            }
                                        });
                                    }
                                }
                                if matches!(
                                    self.page,
                                    Page::Graphics | Page::Performance | Page::Advanced
                                ) && self.settings != before
                                {
                                    self.settings.profile = "Custom settings".into();
                                }
                            });
                    });
            });

        // Changes save as they happen (not in the middle of a drag).
        if self.saved.is_some()
            && self.dirty()
            && !ctx.input(|i| i.pointer.any_down())
            && let Err(error) = self.save()
        {
            self.notice = Some((ERROR, error));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::App;
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Shape};

    #[test]
    fn graphics_edits_and_dlss_45_dynamic_save_from_the_launcher() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("launcher-settings.toml");
        let mut settings = Settings::default();
        settings.upscaling.set_frame_gen_mode(FrameGenMode::Off);
        settings.save(&file).unwrap();
        let mut app = Launcher::new(file.clone());
        let context = egui::Context::default();
        theme::install(&context);
        let mut frame = eframe::Frame::_new_kittest();
        let mut draw = |events| {
            let input = RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    egui::vec2(1180.0, 820.0),
                )),
                events,
                ..Default::default()
            };
            context.run(input, |ctx| app.update(ctx, &mut frame))
        };

        let first = draw(Vec::new());
        let graphics = click_text(&mut draw, first, "Graphics");
        let edited = click_text(&mut draw, graphics, "Borderless fullscreen");
        let _ = click_text(&mut draw, edited, "DLSS 4.5 Dynamic");
        let _ = draw(Vec::new());
        let saved = Settings::load(&file).unwrap();
        assert!(!saved.display.fullscreen);
        assert_eq!(
            saved.upscaling.frame_gen_mode(),
            FrameGenMode::Dlss45Dynamic
        );
        assert_eq!(saved.env()["VICTORY_DLSS_FG_DYNAMIC"], "1");
    }

    fn click_text(
        draw: &mut impl FnMut(Vec<Event>) -> egui::FullOutput,
        output: egui::FullOutput,
        label: &str,
    ) -> egui::FullOutput {
        let pos = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Text(text) if text.galley.text() == label => {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("No visible control labelled {label}"));

        let pointer = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let _ = draw(vec![Event::PointerMoved(pos), pointer(true)]);
        draw(vec![pointer(false)])
    }
}
