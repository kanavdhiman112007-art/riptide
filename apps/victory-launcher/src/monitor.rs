//! Follows a launched run through its log: shader compiling (with progress),
//! loading, menus, playing (with the frame rate).

use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    Starting,
    Compiling,
    Loading,
    Menus,
    Playing,
    /// Output goes to the game's own console: nothing to follow.
    Console,
}

impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Stage::Starting => "Starting",
            Stage::Compiling => "Compiling shaders",
            Stage::Loading => "Loading",
            Stage::Menus => "In menus",
            Stage::Playing => "Playing",
            Stage::Console => "Running (output in the game's console)",
        }
    }
}

pub struct Monitor {
    log: Option<PathBuf>,
    offset: u64,
    started: Instant,
    next_read: Instant,
    pending: String,
    pub stage: Stage,
    /// Pipelines compiled before the start, and of how many.
    pub precompile: Option<(u32, u32)>,
    pub fps: Option<f32>,
    pub draws: u32,
    /// The last error line, if the run wrote one.
    pub last_error: Option<String>,
}

impl Monitor {
    /// A run whose output goes to `log` (from what it holds now on), or to its
    /// own console (`None`).
    pub fn new(log: Option<PathBuf>) -> Monitor {
        let offset = log
            .as_ref()
            .and_then(|l| std::fs::metadata(l).ok())
            .map_or(0, |m| m.len());
        let stage = if log.is_some() {
            Stage::Starting
        } else {
            Stage::Console
        };
        Monitor {
            log,
            offset,
            started: Instant::now(),
            next_read: Instant::now(),
            pending: String::new(),
            stage,
            precompile: None,
            fps: None,
            draws: 0,
            last_error: None,
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// Reads what the log gained (at most twice a second).
    pub fn poll(&mut self) {
        let Some(path) = &self.log else {
            return;
        };
        if Instant::now() < self.next_read {
            return;
        }
        self.next_read = Instant::now() + Duration::from_millis(500);
        let Ok(mut file) = std::fs::File::open(path) else {
            return;
        };
        let len = file.metadata().map_or(0, |m| m.len());
        if len < self.offset {
            self.offset = 0;
        }
        if len == self.offset || file.seek(SeekFrom::Start(self.offset)).is_err() {
            return;
        }
        // At most 8 MB a look: the log of a busy second is a few hundred KB.
        let mut bytes = Vec::new();
        let _ = file.by_ref().take(8 << 20).read_to_end(&mut bytes);
        self.offset += bytes.len() as u64;
        self.pending.push_str(&String::from_utf8_lossy(&bytes));
        let text = std::mem::take(&mut self.pending);
        let mut lines: Vec<&str> = text.split(['\n', '\r']).collect();
        // The last piece may be a line still being written.
        if let Some(rest) = lines.pop() {
            self.pending = rest.to_string();
        }
        for line in lines {
            self.line(&strip_ansi(line));
        }
    }

    fn line(&mut self, line: &str) {
        if line.contains("pre-launch shader & pipeline compilation finished") {
            self.precompile = self.precompile.map(|(_, total)| (total, total));
            self.advance(Stage::Loading);
            return;
        }
        if let Some(rest) = line.trim_start().strip_prefix("precompile")
            && let Some(progress) = fraction(rest)
        {
            self.precompile = Some(progress);
            self.advance(Stage::Compiling);
            return;
        }
        if let Some(at) = line.find(" fps, ")
            && line.contains("host:")
            && let Some(fps) = line[..at]
                .rsplit(' ')
                .next()
                .and_then(|v| v.parse::<f32>().ok())
        {
            let draws = line
                .find(" draws/frame")
                .and_then(|end| line[..end].rsplit(' ').next())
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(0);
            self.fps = Some(fps);
            self.draws = draws;
            if self.stage >= Stage::Loading || self.stage == Stage::Starting {
                self.stage = if draws >= 200 {
                    Stage::Playing
                } else {
                    Stage::Menus
                };
            }
            return;
        }
        // (Streamline logs its own complaints as errors while all is well.)
        if (line.contains(" ERROR ") && !line.contains("victory_gpu::streamline"))
            || line.contains("unhandled exception")
        {
            let text = line.split_once(" ERROR ").map_or(line, |(_, t)| t).trim();
            self.last_error = Some(text.chars().take(220).collect());
        }
    }

    fn advance(&mut self, stage: Stage) {
        if stage > self.stage {
            self.stage = stage;
        }
    }
}

/// `n/m` in a precompile progress line.
fn fraction(text: &str) -> Option<(u32, u32)> {
    text.split_whitespace().find_map(|word| {
        let (a, b) = word.split_once('/')?;
        Some((a.parse().ok()?, b.parse().ok()?))
    })
}

fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for d in chars.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_compiling_loading_and_playing() {
        let dir = std::env::temp_dir().join(format!("riptide-monitor-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("run.log");
        std::fs::write(&log, "old run 30.0 fps\n").unwrap();
        let mut m = Monitor::new(Some(log.clone()));
        let add = |text: &str| {
            use std::io::Write;
            std::fs::OpenOptions::new()
                .append(true)
                .open(&log)
                .unwrap()
                .write_all(text.as_bytes())
                .unwrap();
        };
        add("\rprecompile     [####......] 1200/3943 ( 30%) | 1200 cached | 0 compiled\r");
        add("precompile     [#####.....] 1500/3943 ( 38%) | 1500 cached\n");
        m.next_read = Instant::now();
        m.poll();
        assert_eq!(m.stage, Stage::Compiling);
        assert_eq!(m.precompile, Some((1500, 3943)));
        add(
            "2026-11-28T17:28:16Z  INFO victory_gpu::pipeline::precompile: pre-launch shader & pipeline compilation finished total=3943\n",
        );
        add(
            "2026-11-28T17:28:22Z  INFO victory_gpu::host: \u{1b}[2m30.0 fps, 33.3 ms/frame (0.2 preparing), 11 draws/frame, dropped 0\n",
        );
        m.next_read = Instant::now();
        m.poll();
        assert_eq!(m.stage, Stage::Menus);
        add(
            "2026-11-28T17:31:48Z  INFO victory_gpu::host: 22.3 fps, 44.8 ms/frame (38.9 preparing), 1116 draws/frame, dropped 9\n",
        );
        m.next_read = Instant::now();
        m.poll();
        assert_eq!(m.stage, Stage::Playing);
        assert_eq!(m.fps, Some(22.3));
        assert_eq!(m.draws, 1116);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
