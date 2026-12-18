//! Notices when the app keeps ending without quitting properly, so that it
//! does not crash again and again on the same file.
//!
//! A file in the app's folder says "running" while the app runs. Finding it at
//! start means the last run ended without a clean exit. The times of such ends
//! are kept; two within a minute start the app paused.

use std::fs;
use std::path::{Path, PathBuf};

const FILE: &str = "running.txt";
const WINDOW_MS: u64 = 60_000;

/// How to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Start {
    Normal,
    Paused { reason: String },
}

pub struct CrashGuard {
    path: PathBuf,
}

impl CrashGuard {
    /// Call once at start. `now` is in milliseconds since an arbitrary point
    /// that stays the same across runs (the Unix epoch).
    pub fn begin(dir: &Path, now: u64) -> (CrashGuard, Start) {
        let path = dir.join(FILE);
        // Earlier unclean ends, one time per line after the first.
        let mut ends: Vec<u64> = match fs::read_to_string(&path) {
            Ok(text) => {
                let mut lines = text.lines();
                let _running = lines.next();
                let mut ends: Vec<u64> = lines.filter_map(|l| l.trim().parse().ok()).collect();
                // The file was still there: the last run ended uncleanly now.
                ends.push(now);
                ends
            }
            Err(_) => Vec::new(),
        };
        ends.retain(|t| now.saturating_sub(*t) < WINDOW_MS && *t <= now);
        let start = if ends.len() >= 2 {
            Start::Paused {
                reason: "The app stopped unexpectedly twice in a minute, so the wallpaper is \
                         paused. Choose Resume to try again."
                    .into(),
            }
        } else {
            Start::Normal
        };
        let mut text = String::from("running\n");
        for t in &ends {
            text.push_str(&format!("{t}\n"));
        }
        let _ = fs::create_dir_all(dir);
        if let Err(e) = fs::write(&path, text) {
            tracing::warn!("cannot write the crash guard file: {e}");
        }
        (CrashGuard { path }, start)
    }

    /// Call when quitting properly.
    pub fn clean_exit(&self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn a_clean_exit_leaves_nothing() {
        let d = dir();
        let (g, start) = CrashGuard::begin(d.path(), 1_000_000);
        assert_eq!(start, Start::Normal);
        g.clean_exit();
        assert_eq!(CrashGuard::begin(d.path(), 1_010_000).1, Start::Normal);
    }

    #[test]
    fn one_crash_starts_normally() {
        let d = dir();
        let _crashed = CrashGuard::begin(d.path(), 1_000_000);
        assert_eq!(CrashGuard::begin(d.path(), 1_010_000).1, Start::Normal);
    }

    #[test]
    fn two_crashes_start_paused() {
        let d = dir();
        CrashGuard::begin(d.path(), 1_000_000);
        CrashGuard::begin(d.path(), 1_010_000);
        let (_, start) = CrashGuard::begin(d.path(), 1_020_000);
        assert!(matches!(start, Start::Paused { reason } if reason.contains("twice")));
    }

    #[test]
    fn crashes_far_apart_start_normally() {
        let d = dir();
        CrashGuard::begin(d.path(), 1_000_000);
        CrashGuard::begin(d.path(), 1_030_000);
        assert_eq!(CrashGuard::begin(d.path(), 1_100_000).1, Start::Normal);
    }

    #[test]
    fn a_clean_exit_forgets_earlier_crashes() {
        let d = dir();
        CrashGuard::begin(d.path(), 1_000_000);
        let (g, _) = CrashGuard::begin(d.path(), 1_005_000);
        g.clean_exit();
        assert_eq!(CrashGuard::begin(d.path(), 1_010_000).1, Start::Normal);
    }

    #[test]
    fn a_damaged_file_is_one_crash() {
        let d = dir();
        fs::write(d.path().join(FILE), "rubbish\nnot a number\n").unwrap();
        assert_eq!(CrashGuard::begin(d.path(), 1_000_000).1, Start::Normal);
    }

    #[test]
    fn a_clock_set_back_does_not_pause() {
        let d = dir();
        CrashGuard::begin(d.path(), 5_000_000);
        CrashGuard::begin(d.path(), 5_010_000);
        assert_eq!(CrashGuard::begin(d.path(), 1_000_000).1, Start::Normal);
    }
}
