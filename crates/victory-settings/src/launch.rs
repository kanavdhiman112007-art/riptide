use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use crate::Settings;

/// Resolve a setting relative to the settings file. Empty fields use the
/// runtime's defaults.
pub fn resolve_path(file: &Path, value: &str) -> Option<PathBuf> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let directory = file.parent().unwrap_or(Path::new("."));
    Some(directory.join(value))
}

pub fn streamline_available(settings: &Settings, file: &Path) -> bool {
    let env = settings.env();
    let directory = resolve_path(file, &env["VICTORY_STREAMLINE_DIR"]).or_else(|| {
        resolve_path(file, &settings.paths.victory_exe)
            .and_then(|exe| exe.parent().map(|dir| dir.join("streamline")))
    });
    directory.is_some_and(|dir| dir.join("sl.interposer.dll").is_file())
}

/// Start the runtime with the selected arguments and an isolated set of
/// VIctory variables. The caller can monitor the child or let it run detached.
pub fn start(settings: &Settings, file: &Path) -> Result<Child, String> {
    let mut prepared = prepare(settings, file)?;
    if !settings.launch.show_console {
        if let Some(path) = prepared.log {
            let log = open_log(&path)
                .map_err(|e| format!("Couldn't open the run log at {}. {e}", path.display()))?;
            let stderr = log
                .try_clone()
                .map_err(|e| format!("Couldn't redirect runtime output. {e}"))?;
            prepared.command.stdout(log).stderr(stderr);
        } else {
            prepared.command.stdout(Stdio::null()).stderr(Stdio::null());
        }
    }
    prepared
        .command
        .spawn()
        .map_err(|e| format!("Couldn't start VIctory. {e}"))
}

fn open_log(path: &Path) -> std::io::Result<File> {
    if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    File::options().create(true).append(true).open(path)
}

struct Prepared {
    command: Command,
    log: Option<PathBuf>,
}

fn prepare(settings: &Settings, file: &Path) -> Result<Prepared, String> {
    settings.validate_overrides()?;
    let build = required_file(
        file,
        &settings.paths.victory_exe,
        "the VIctory runtime executable",
    )?;
    let game = required_file(file, &settings.paths.game_exe, "the game executable")?;
    if same_file(&build, &game) {
        return Err("Choose separate executables for the VIctory runtime and the game.".into());
    }
    let directory = build
        .parent()
        .expect("an absolute executable path has a parent");
    let mut env = settings.env();
    if !settings
        .extra
        .keys()
        .any(|key| key.eq_ignore_ascii_case("VICTORY_GAME_DIR"))
    {
        let game_dir = game
            .parent()
            .expect("an absolute executable path has a parent");
        env.insert("VICTORY_GAME_DIR".into(), game_dir.display().to_string());
    }
    // Save data may already live at an inherited location. Keep it unless
    // the player picks a location or clears it with an explicit override.
    let keep_data_dir = !env.contains_key("VICTORY_DATA_DIR");
    let config = resolve_path(file, &env["VICTORY_CONFIG"]);
    if let Some(config) = &config
        && !config.is_file()
    {
        return Err(format!(
            "The runtime config at {} could not be found. Check Game files.",
            config.display()
        ));
    }
    let log = if settings.launch.show_console {
        None
    } else {
        resolve_path(file, &settings.paths.log_file)
    };
    if let Some(log) = &log
        && [
            Some(file),
            Some(build.as_path()),
            Some(game.as_path()),
            config.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|protected| same_file(log, protected))
    {
        return Err("Choose a separate file for the run log.".into());
    }

    let mut command = Command::new(&build);
    command.current_dir(directory).arg("run").arg(game).args([
        "--console",
        settings.display.console.arg(),
        "--execute",
    ]);
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy().to_ascii_uppercase();
        if name.starts_with("VICTORY_") && !(keep_data_dir && name == "VICTORY_DATA_DIR") {
            command.env_remove(key);
        }
    }
    let path_vars = [
        "VICTORY_CONFIG",
        "VICTORY_GAME_DIR",
        "VICTORY_CACHE_DIR",
        "VICTORY_DATA_DIR",
        "VICTORY_STREAMLINE_DIR",
    ];
    for (key, value) in env {
        if value.is_empty() {
            command.env_remove(key);
        } else if path_vars.contains(&key.as_str()) {
            if let Some(path) = resolve_path(file, &value) {
                command.env(key, path);
            }
        } else {
            command.env(key, value);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{
            CREATE_NEW_CONSOLE, CREATE_NO_WINDOW, HIGH_PRIORITY_CLASS,
        };

        let console = if settings.launch.show_console {
            CREATE_NEW_CONSOLE
        } else {
            CREATE_NO_WINDOW
        };
        let priority = if settings.performance.high_priority {
            HIGH_PRIORITY_CLASS
        } else {
            0
        };
        command.creation_flags(console | priority);
    }

    Ok(Prepared { command, log })
}

fn required_file(settings: &Path, value: &str, label: &str) -> Result<PathBuf, String> {
    let path =
        resolve_path(settings, value).ok_or_else(|| format!("Choose {label} under Game files."))?;
    if !path.is_file() {
        return Err(format!(
            "Couldn't find {label} at {}. Check Game files.",
            path.display()
        ));
    }
    std::path::absolute(path).map_err(|e| format!("Couldn't resolve {label}. {e}"))
}

fn same_file(left: &Path, right: &Path) -> bool {
    let canonical = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let (left, right) = (canonical(left), canonical(right));
    if cfg!(windows) {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    } else {
        left == right
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn paths_with_spaces_are_each_passed_as_one_argument_and_overrides_win() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("launcher-settings.toml");
        let build = dir.path().join("engine build.exe");
        let game = dir.path().join("title dump.exe");
        File::create(&build).unwrap();
        File::create(&game).unwrap();

        let mut settings = Settings::default();
        settings.paths.victory_exe = "engine build.exe".into();
        settings.paths.game_exe = "title dump.exe".into();
        settings.extra.insert("victory_dlss".into(), "off".into());
        settings
            .extra
            .insert("VICTORY_PORT_CBV".into(), String::new());
        let prepared = prepare(&settings, &file).unwrap();

        assert_eq!(prepared.command.get_program(), build.as_os_str());
        let args: Vec<_> = prepared.command.get_args().collect();
        assert_eq!(
            args,
            [
                OsStr::new("run"),
                game.as_os_str(),
                OsStr::new("--console"),
                OsStr::new("series-s"),
                OsStr::new("--execute")
            ]
        );
        let env: std::collections::BTreeMap<_, _> = prepared.command.get_envs().collect();
        assert_eq!(env[OsStr::new("VICTORY_DLSS")], Some(OsStr::new("off")));
        assert_eq!(env[OsStr::new("VICTORY_PORT_CBV")], None);
        assert_eq!(
            env[OsStr::new("VICTORY_GAME_DIR")],
            Some(dir.path().as_os_str())
        );
    }
}
