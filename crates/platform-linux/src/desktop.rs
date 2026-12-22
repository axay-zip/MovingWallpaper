//! Asks Sway and Hyprland about their windows, over the sockets they offer
//! for that.

use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::windows::{self, Look, Space};

/// They answer within a few milliseconds.
const PATIENCE: Duration = Duration::from_millis(500);
/// Far more than hundreds of windows need.
const LONGEST: u64 = 16 << 20;

const SWAY_SUBSCRIBE: u32 = 2;
const SWAY_TREE: u32 = 4;

enum Kind {
    /// Its socket.
    Sway(PathBuf),
    /// The folder with its sockets.
    Hyprland(PathBuf),
}

pub struct Desktop {
    kind: Kind,
    /// Says that something has changed. What it was is looked up.
    events: Option<UnixStream>,
}

fn open(path: &Path) -> std::io::Result<UnixStream> {
    let stream = UnixStream::connect(path)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    Ok(stream)
}

fn ask_sway(stream: &mut UnixStream, kind: u32, text: &str) -> std::io::Result<Value> {
    let mut message = b"i3-ipc".to_vec();
    message.extend((text.len() as u32).to_ne_bytes());
    message.extend(kind.to_ne_bytes());
    message.extend(text.as_bytes());
    stream.write_all(&message)?;
    let mut head = [0; 14];
    stream.read_exact(&mut head)?;
    let length = u32::from_ne_bytes([head[6], head[7], head[8], head[9]]);
    if !head.starts_with(b"i3-ipc") || u64::from(length) > LONGEST {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut answer = vec![0; length as usize];
    stream.read_exact(&mut answer)?;
    Ok(serde_json::from_slice(&answer)?)
}

fn ask_hyprland(folder: &Path, what: &str) -> std::io::Result<Value> {
    let mut stream = open(&folder.join(".socket.sock"))?;
    // In one piece: Hyprland may take the first piece for the whole question.
    stream.write_all(format!("j/{what}").as_bytes())?;
    let mut answer = Vec::new();
    stream.take(LONGEST).read_to_end(&mut answer)?;
    Ok(serde_json::from_slice(&answer)?)
}

impl Desktop {
    /// The one this program runs in, if it is one of the two.
    pub fn find() -> Option<Desktop> {
        let sway = || {
            let path = PathBuf::from(std::env::var_os("SWAYSOCK")?);
            let mut events = open(&path).ok()?;
            let which = r#"["window","workspace","output"]"#;
            ask_sway(&mut events, SWAY_SUBSCRIBE, which).ok()?;
            Some((Kind::Sway(path), events))
        };
        let hyprland = || {
            let name = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
            let run = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
            let folder = run.join("hypr").join(name);
            let events = open(&folder.join(".socket2.sock")).ok()?;
            Some((Kind::Hyprland(folder), events))
        };
        // Both are there when one runs in a window of the other.
        let name = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        let (kind, events) = if name.eq_ignore_ascii_case("hyprland") {
            hyprland().or_else(sway)
        } else {
            sway().or_else(hyprland)
        }?;
        events.set_nonblocking(true).ok()?;
        Some(Desktop {
            kind,
            events: Some(events),
        })
    }

    /// Whether [`Desktop::look`] needs to know the space the bars leave.
    pub fn needs_rooms(&self) -> bool {
        matches!(self.kind, Kind::Sway(_))
    }

    /// Readable when something has changed.
    pub fn fd(&self) -> Option<BorrowedFd<'_>> {
        self.events.as_ref().map(AsFd::as_fd)
    }

    /// Whether anything has changed since the last call.
    pub fn changed(&mut self) -> bool {
        let mut any = false;
        let mut part = [0; 4096];
        while let Some(events) = &mut self.events {
            match events.read(&mut part) {
                Ok(n) if n > 0 => any = true,
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                _ => {
                    tracing::warn!("The desktop no longer tells about windows");
                    self.events = None;
                    any = true;
                }
            }
        }
        any
    }

    /// The windows now. `None` if the desktop did not answer as expected.
    pub fn look(&self, ours: &[i32], rooms: &[Space]) -> Option<Look> {
        let found = match &self.kind {
            Kind::Sway(path) => open(path)
                .and_then(|mut s| ask_sway(&mut s, SWAY_TREE, ""))
                .map(|tree| windows::sway(&tree, ours, rooms)),
            Kind::Hyprland(folder) => ask_hyprland(folder, "monitors").and_then(|monitors| {
                let clients = ask_hyprland(folder, "clients")?;
                let border = ask_hyprland(folder, "getoption general:border_size");
                let border = border.ok().and_then(|b| b["int"].as_i64()).unwrap_or(0);
                Ok(windows::hyprland(&monitors, &clients, border as i32, ours))
            }),
        };
        found.unwrap_or_else(|e| {
            tracing::debug!("The desktop did not tell about windows: {e}");
            None
        })
    }
}
