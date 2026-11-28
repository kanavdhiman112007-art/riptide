use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::Parser;
use victory_settings::{Settings, default_file, hardware, recommend};

/// Detect this PC and apply recommended settings to the Riptide launcher.
#[derive(Parser)]
#[command(name = "riptide-autoconfig", version)]
struct Options {
    /// Launcher settings file (defaults to launcher-settings.toml beside this program).
    #[arg(long, value_name = "FILE")]
    settings: Option<PathBuf>,

    /// Print the resulting TOML without writing it.
    #[arg(long)]
    preview: bool,

    /// Path to the VIctory runtime executable.
    #[arg(long, value_name = "EXE")]
    build: Option<PathBuf>,

    /// Path to the executable in your own game dump.
    #[arg(long, value_name = "EXE")]
    game: Option<PathBuf>,

    /// Path to the runtime's victory.toml.
    #[arg(long, value_name = "FILE")]
    config: Option<PathBuf>,

    /// Folder for translated shaders and pipelines.
    #[arg(long, value_name = "DIR")]
    cache: Option<PathBuf>,

    /// Folder for persistent game data.
    #[arg(long, value_name = "DIR")]
    data: Option<PathBuf>,

    /// Directory containing the installed NVIDIA Streamline DLLs.
    #[arg(long, value_name = "DIR")]
    streamline: Option<PathBuf>,
}

fn main() -> Result<()> {
    let options = Options::parse();
    let file = options.settings.unwrap_or_else(default_file);
    let mut settings = Settings::load(&file).map_err(anyhow::Error::msg)?;
    let paths = &mut settings.paths;
    for (input, path) in [
        (options.build, &mut paths.victory_exe),
        (options.game, &mut paths.game_exe),
        (options.config, &mut paths.config),
        (options.cache, &mut paths.cache_dir),
        (options.data, &mut paths.data_dir),
        (options.streamline, &mut paths.streamline_dir),
    ] {
        if let Some(input) = input {
            *path = absolute_path(&input)?;
        }
    }

    let pc = hardware::detect();
    recommend::apply(&mut settings, &pc);
    for line in pc.lines() {
        eprintln!("{line}");
    }
    if !settings.extra.is_empty() {
        eprintln!("Advanced overrides remain in effect.");
    }

    if options.preview {
        print!("{}", settings.to_toml().map_err(anyhow::Error::msg)?);
    } else {
        settings.save(&file).map_err(anyhow::Error::msg)?;
        println!("Saved recommended settings to {}.", file.display());
    }
    Ok(())
}

fn absolute_path(path: &Path) -> Result<String> {
    let path = std::path::absolute(path)?;
    path.into_os_string()
        .into_string()
        .map_err(|path| anyhow::anyhow!("Path is not valid Unicode: {}", path.display()))
}
