#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod app;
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

    let mut args = std::env::args_os().skip(1);
    let settings = match args.next() {
        None => victory_settings::default_file(),
        Some(flag) if flag == "--settings" => {
            let path = args
                .next()
                .ok_or("Provide a settings file after --settings.")?;
            std::path::absolute(path)?
        }
        _ => return Err("Usage: riptide-launcher [--settings FILE]".into()),
    };
    if args.next().is_some() {
        return Err("Usage: riptide-launcher [--settings FILE]".into());
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1080.0, 740.0])
            .with_min_inner_size([740.0, 540.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Riptide Launcher",
        options,
        Box::new(move |cc| {
            theme::install(&cc.egui_ctx);
            Ok(Box::new(app::Launcher::new(settings)))
        }),
    )?;
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The Riptide launcher runs on Windows.");
}
