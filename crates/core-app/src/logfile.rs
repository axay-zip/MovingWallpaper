//! The log: two files of at most 1 MB in the app's folder. Messages name files
//! but never their folders, so the log can be shared.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MAX_BYTES: u64 = 1_048_576;

pub struct LogFile {
    path: PathBuf,
    file: Option<File>,
    written: u64,
}

impl LogFile {
    pub fn open(dir: &Path) -> LogFile {
        let path = dir.join("app.log");
        let _ = fs::create_dir_all(dir);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .ok();
        let written = file
            .as_ref()
            .and_then(|f| f.metadata().ok())
            .map_or(0, |m| m.len());
        LogFile {
            path,
            file,
            written,
        }
    }

    /// Moves the full file to `app.old.log`, replacing the older one.
    fn turn_over(&mut self) {
        self.file = None;
        let _ = fs::rename(&self.path, self.path.with_extension("old.log"));
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .ok();
        self.written = 0;
    }
}

impl Write for LogFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.written + buf.len() as u64 > MAX_BYTES {
            self.turn_over();
        }
        let Some(file) = self.file.as_mut() else {
            // No log is better than no wallpaper.
            return Ok(buf.len());
        };
        let n = file.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.as_mut().map_or(Ok(()), Write::flush)
    }
}

/// Starts logging. `MW_LOG` sets the level (default `info`).
pub fn start(dir: &Path) {
    let level = std::env::var("MW_LOG")
        .ok()
        .and_then(|l| l.parse::<tracing::Level>().ok())
        .unwrap_or(tracing::Level::INFO);
    let _ = tracing_subscriber::fmt()
        .with_max_level(level)
        .with_ansi(false)
        .with_target(false)
        .with_writer(Mutex::new(LogFile::open(dir)))
        .try_init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_log_turns_over_and_keeps_two_files() {
        let d = tempfile::tempdir().unwrap();
        let mut log = LogFile::open(d.path());
        let line = vec![b'x'; 300_000];
        for _ in 0..8 {
            log.write_all(&line).unwrap();
        }
        let size = |p: PathBuf| fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        assert!(size(d.path().join("app.log")) <= MAX_BYTES);
        assert!(size(d.path().join("app.old.log")) <= MAX_BYTES);
        let files = fs::read_dir(d.path()).unwrap().count();
        assert_eq!(files, 2);
    }
}
