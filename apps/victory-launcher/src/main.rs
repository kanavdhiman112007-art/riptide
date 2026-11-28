#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod monitor;
#[cfg(windows)]
mod platform;
#[cfg(windows)]
mod theme;
#[cfg(windows)]
mod views;

#[cfg(windows)]
fn main() {
    if let Err(error) = run() {
        platform::show_error(&error.to_string());
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use eframe::egui;

    const USAGE: &str = "Usage: riptide-launcher [--settings FILE] [--play] [--page NAME]";
    let mut settings = victory_settings::default_file();
    let mut play = false;
    let mut page = String::new();
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--settings" {
            let path = args
                .next()
                .ok_or("Provide a settings file after --settings.")?;
            settings = std::path::absolute(path)?;
        } else if arg == "--play" {
            play = true;
        } else if arg == "--page" {
            page = args
                .next()
                .and_then(|p| p.into_string().ok())
                .ok_or("Provide a page name after --page.")?;
        } else {
            return Err(USAGE.into());
        }
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 820.0])
            .with_min_inner_size([960.0, 640.0])
            .with_icon(theme::window_icon()),
        ..Default::default()
    };
    eframe::run_native(
        "Riptide Launcher",
        options,
        Box::new(move |cc| {
            theme::install(&cc.egui_ctx);
            let launcher = app::Launcher::new(settings).on_page(&page);
            Ok(Box::new(if play {
                launcher.play_on_start()
            } else {
                launcher
            }))
        }),
    )?;
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The Riptide launcher runs on Windows.");
}
