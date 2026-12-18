//! For tests: what the swap chains of each window have done. The pictures are
//! what was handed to Windows, as hidden windows cannot be looked at.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

use crate::test_support::read_pixels;

type Pixels = Vec<[u8; 4]>;

struct Event {
    window: isize,
    chain: u64,
    /// `None` when the swap chain goes away.
    presented: Option<Pixels>,
}

static EVENTS: Mutex<Vec<Event>> = Mutex::new(Vec::new());

/// Belongs to a swap chain and notes its end.
pub struct Entry {
    window: isize,
    chain: u64,
}

impl Entry {
    pub fn new(hwnd: HWND) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Entry {
            window: hwnd.0 as isize,
            chain: NEXT.fetch_add(1, Ordering::Relaxed),
        }
    }

    pub fn presented(&self, pixels: Pixels) {
        self.note(Some(pixels));
    }

    fn note(&self, presented: Option<Pixels>) {
        let mut events = EVENTS.lock().unwrap();
        // Only the newest picture is compared, so older ones can go.
        let old = events.iter_mut().rev().find(|e| e.window == self.window);
        if let (Some(old), true) = (old, presented.is_some()) {
            old.presented.as_mut().map(Vec::clear);
        }
        events.push(Event {
            window: self.window,
            chain: self.chain,
            presented,
        });
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.note(None);
    }
}

pub fn pixels(buffer: &ID3D11Texture2D) -> Pixels {
    read_pixels(&unsafe { buffer.GetDevice() }.unwrap(), buffer)
}

pub fn forget(window: isize) {
    EVENTS.lock().unwrap().retain(|e| e.window != window);
}

/// What can be said about a window now.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    /// The swap chain that presented last, and its picture.
    pub seen: u64,
    pub picture: Pixels,
    /// Swap chains that have presented and still exist.
    pub alive: usize,
    /// Since the first picture there was a moment without such a swap chain.
    pub was_empty: bool,
}

pub fn of(window: isize) -> Window {
    let mut now = Window {
        seen: 0,
        picture: Vec::new(),
        alive: 0,
        was_empty: false,
    };
    let mut alive = Vec::new();
    for event in EVENTS.lock().unwrap().iter() {
        if event.window != window {
            continue;
        }
        match &event.presented {
            Some(pixels) => {
                if !alive.contains(&event.chain) {
                    alive.push(event.chain);
                }
                now.seen = event.chain;
                now.picture.clone_from(pixels);
            }
            None => alive.retain(|chain| *chain != event.chain),
        }
        now.was_empty |= now.seen != 0 && alive.is_empty();
    }
    now.alive = alive.len();
    now
}
