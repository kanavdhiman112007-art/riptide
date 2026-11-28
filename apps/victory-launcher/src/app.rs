use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::Duration;

use eframe::egui::{self, Button, Color32, RichText, Ui};
use victory_settings::hardware::{self, Hardware};
use victory_settings::{Dlss, FrameGen, Settings, launch, recommend};

use crate::theme::{
    self, AMBER, AMBER_SURFACE, CANVAS, GREEN, LINE, MUTED, RAIL, RED, SURFACE, TEXT,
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
            Self::Overview => "Overview",
            Self::Graphics => "Graphics",
            Self::Performance => "Performance",
            Self::Files => "Game files",
            Self::Advanced => "Advanced",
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
        };
        app.reload();
        if app.saved.is_some() && !app.file.is_file() {
            recommend::apply(&mut app.settings, &app.pc);
        }
        app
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
                self.notice = Some((RED, format!("Couldn't read the settings file. {error}")));
            }
        }
    }

    fn dirty(&self) -> bool {
        self.saved
            .as_ref()
            .is_some_and(|saved| *saved != self.settings)
            || !self.file.is_file()
    }

    fn save(&mut self) -> Result<(), String> {
        let current = Settings::load(&self.file)?;
        if self.saved.as_ref() != Some(&current) {
            return Err(
                "The settings file changed on disk. Reload it from Advanced before saving.".into(),
            );
        }
        self.settings.save(&self.file)?;
        self.saved = Some(self.settings.clone());
        self.notice = Some((GREEN, "Settings saved.".into()));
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
                "New settings are available on disk. Reload them from Advanced before playing."
                    .into(),
            );
        }
        self.running = Some(launch::start(&self.settings, &self.file)?);
        self.notice = None;
        if self.settings.launch.close_on_launch {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        Ok(())
    }

    fn poll_child(&mut self, ctx: &egui::Context) {
        if let Some(child) = self.running.as_mut() {
            match child.try_wait() {
                Ok(None) => ctx.request_repaint_after(Duration::from_millis(400)),
                Ok(Some(status)) => {
                    self.running = None;
                    self.notice = if status.success() {
                        Some((MUTED, "VIctory closed.".into()))
                    } else {
                        Some((
                            RED,
                            format!(
                                "VIctory exited with {status}. Open the run log from Overview for details."
                            ),
                        ))
                    };
                }
                Err(error) => {
                    self.notice =
                        Some((RED, format!("Couldn't check the runtime process. {error}")))
                }
            }
        }
    }

    fn has_file(&self, value: &str) -> bool {
        launch::resolve_path(&self.file, value).is_some_and(|path| path.is_file())
    }

    fn nav(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            theme::logo(ui);
            ui.label(RichText::new("VIctory").size(25.0).strong());
        });
        ui.add_space(34.0);
        for page in Page::ALL {
            let selected = self.page == page;
            let entry =
                Button::new(RichText::new(page.label()).color(if selected { AMBER } else { TEXT }))
                    .min_size(egui::vec2(ui.available_width(), 39.0))
                    .fill(if selected { AMBER_SURFACE } else { RAIL })
                    .stroke(if selected {
                        egui::Stroke::new(1.0_f32, AMBER_SURFACE)
                    } else {
                        egui::Stroke::NONE
                    })
                    .selected(selected);
            let response = ui.add(entry);
            if response.has_focus() || response.hovered() {
                let color = if response.has_focus() { AMBER } else { LINE };
                ui.painter().rect_stroke(
                    response.rect,
                    5,
                    egui::Stroke::new(1.0_f32, color),
                    egui::StrokeKind::Inside,
                );
            }
            if response.clicked() {
                self.page = page;
            }
        }
    }

    fn footer(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        files_ready: bool,
    ) -> Result<(), String> {
        let active = self.running.is_some();
        let dirty = self.dirty();
        let loaded = self.saved.is_some();
        let status = if active && dirty {
            ("Edits apply on the next launch", AMBER)
        } else if active {
            ("VIctory is running", GREEN)
        } else if !loaded {
            ("Settings file needs attention", RED)
        } else if !files_ready {
            ("Choose your game files", AMBER)
        } else if dirty {
            ("Unsaved settings", AMBER)
        } else {
            ("Settings saved", GREEN)
        };
        ui.horizontal_centered(|ui| -> Result<(), String> {
            ui.colored_label(status.1, status.0);
            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| -> Result<(), String> {
                    if theme::play_button(
                        ui,
                        loaded && files_ready && !active,
                        if active { "Running" } else { "Play" },
                    )
                    .clicked()
                    {
                        self.play(ctx)?;
                    }
                    if ui
                        .add_enabled(loaded && dirty, Button::new("Save settings"))
                        .clicked()
                    {
                        self.save()?;
                    }
                    Ok(())
                },
            )
            .inner
        })
        .inner
    }

    fn overview(&mut self, ui: &mut Ui, files_ready: bool) {
        if files_ready {
            theme::heading(ui, "Ready to play", "");
        } else {
            theme::heading(
                ui,
                "Set up VIctory",
                "Select your runtime build and the game executable to get started.",
            );
            if ui.button("Choose game files").clicked() {
                self.page = Page::Files;
            }
            ui.add_space(13.0);
        }

        egui::Frame::new()
            .fill(SURFACE)
            .stroke(egui::Stroke::new(1.0_f32, LINE))
            .corner_radius(12)
            .inner_margin(egui::Margin::same(21))
            .show(ui, |ui| {
                theme::section(ui, "This PC");
                ui.add_space(8.0);
                ui.columns(2, |cols| {
                    let pc = &self.pc;
                    detail(&mut cols[0], "Graphics", &pc.gpu);
                    let vram = if pc.vram_mb == 0 {
                        "Unknown".into()
                    } else {
                        format!("{:.0} GiB", pc.vram_mb as f64 / 1024.0)
                    };
                    detail(&mut cols[0], "Dedicated video memory", &vram);

                    detail(&mut cols[1], "Processor", &pc.cpu);
                    let ram = if pc.ram_gb > 0.0 {
                        format!(", {:.0} GiB RAM", pc.ram_gb)
                    } else {
                        String::new()
                    };
                    detail(
                        &mut cols[1],
                        "CPU and memory",
                        &format!("{} cores / {} threads{ram}", pc.cores, pc.threads),
                    );
                });
                if self.pc.width != 0 {
                    detail(
                        ui,
                        "Primary display",
                        &format!(
                            "{} × {}  ·  {} Hz",
                            self.pc.width, self.pc.height, self.pc.refresh_hz
                        ),
                    );
                }
                ui.add_space(7.0);
                if ui.button("Auto-configure this PC").clicked() {
                    self.pc = hardware::detect();
                    recommend::apply(&mut self.settings, &self.pc);
                    self.notice = Some((
                        GREEN,
                        "Recommended settings applied. Save or play to keep them.".into(),
                    ));
                }
            });

        ui.add_space(18.0);
        theme::section(ui, "Launch configuration");
        let upscaling = &self.settings.upscaling;
        let graphics = if upscaling.dlss == Dlss::Off {
            "DLSS off".into()
        } else {
            format!("DLSS {}", upscaling.dlss.label())
        };
        let configuration = format!(
            "{}  ·  {graphics}",
            views::console_label(self.settings.display.console)
        );
        ui.label(RichText::new(configuration).color(TEXT));
        if upscaling.dlss != Dlss::Off && upscaling.frame_gen != FrameGen::Off {
            ui.label(
                RichText::new(format!(
                    "Frame generation {}.",
                    upscaling.frame_gen.label().to_lowercase()
                ))
                .color(MUTED),
            );
        }
        if !self.settings.profile.is_empty() {
            ui.label(RichText::new(&self.settings.profile).color(MUTED));
        }
        if !self.settings.extra.is_empty() {
            ui.colored_label(AMBER, "Advanced overrides are active.");
        }
        if upscaling.dlss != Dlss::Off && !launch::streamline_available(&self.settings, &self.file)
        {
            ui.colored_label(
                AMBER,
                "Select your Streamline folder in Game files to enable DLSS.",
            );
        }

        ui.add_space(8.0);
        let log = launch::resolve_path(&self.file, &self.settings.paths.log_file);
        if ui
            .add_enabled(
                log.as_deref().is_some_and(Path::is_file),
                Button::new("Open run log"),
            )
            .clicked()
            && let Some(log) = log
            && let Err(error) = platform::open_log(&log)
        {
            self.notice = Some((RED, error));
        }
    }
}

impl eframe::App for Launcher {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.poll_child(ctx);
        let files_ready = self.has_file(&self.settings.paths.victory_exe)
            && self.has_file(&self.settings.paths.game_exe);

        egui::SidePanel::left("navigation")
            .exact_width(184.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(RAIL)
                    .inner_margin(egui::Margin::symmetric(15, 21)),
            )
            .show(ctx, |ui| self.nav(ui));

        egui::TopBottomPanel::bottom("launch-actions")
            .frame(
                egui::Frame::new()
                    .fill(RAIL)
                    .inner_margin(egui::Margin::symmetric(22, 12)),
            )
            .show(ctx, |ui| {
                if let Err(error) = self.footer(ui, ctx, files_ready) {
                    self.notice = Some((RED, error));
                }
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(CANVAS))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::new()
                            .inner_margin(egui::Margin::symmetric(28, 21))
                            .show(ui, |ui| {
                                ui.set_max_width(790.0);
                                if let Some((color, message)) = &self.notice {
                                    ui.colored_label(*color, message);
                                    ui.add_space(9.0);
                                }
                                let before = self.settings.clone();
                                match self.page {
                                    Page::Overview => self.overview(ui, files_ready),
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
                                            self.notice = Some((RED, error));
                                        }
                                    }
                                    Page::Advanced => {
                                        views::advanced(
                                            ui,
                                            &mut self.settings,
                                            &mut self.extra_key,
                                        );
                                        if self.settings != before {
                                            self.settings.profile = "Custom settings".into();
                                        }
                                        ui.add_space(14.0);
                                        theme::section(ui, "Settings file");
                                        ui.label(
                                            RichText::new(self.file.display().to_string())
                                                .monospace()
                                                .color(MUTED),
                                        );
                                        let label = if self.dirty() && self.saved.is_some() {
                                            "Discard edits and reload"
                                        } else {
                                            "Reload from disk"
                                        };
                                        if ui.button(label).clicked() {
                                            self.reload();
                                        }
                                    }
                                }
                                if matches!(self.page, Page::Graphics | Page::Performance)
                                    && self.settings != before
                                {
                                    self.settings.profile = "Custom settings".into();
                                }
                            });
                    });
            });
    }
}

fn detail(ui: &mut Ui, name: &str, value: &str) {
    ui.label(RichText::new(name).size(13.0).color(MUTED));
    ui.label(RichText::new(value).strong().color(TEXT));
    ui.add_space(7.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::App;
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Shape};

    #[test]
    fn graphics_edits_can_be_saved_from_the_launcher() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("launcher-settings.toml");
        Settings::default().save(&file).unwrap();
        let mut app = Launcher::new(file.clone());
        let context = egui::Context::default();
        theme::install(&context);
        let mut frame = eframe::Frame::_new_kittest();
        let mut draw = |events| {
            let input = RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    egui::vec2(740.0, 540.0),
                )),
                events,
                ..Default::default()
            };
            context.run(input, |ctx| app.update(ctx, &mut frame))
        };

        let first = draw(Vec::new());
        let graphics = click_text(&mut draw, first, "Graphics");
        let _ = click_text(&mut draw, graphics, "Start in borderless fullscreen");
        let edited = draw(Vec::new());
        let _ = click_text(&mut draw, edited, "Save settings");
        assert!(!Settings::load(&file).unwrap().display.fullscreen);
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
