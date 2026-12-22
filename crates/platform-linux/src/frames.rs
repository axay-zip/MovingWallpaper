//! A few pictures in memory shared with the desktop, used in turn.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::rc::Rc;

use engine::Fit;
use rustix::mm::{MapFlags, ProtFlags, mmap, munmap};

use crate::Targets;
use crate::wayland::{Buffer, Picture, Problem, SharedMemory, Wayland};

/// One on the screen, one the desktop may still be reading, one to write.
const SLOTS: usize = 3;

pub(crate) struct Frames {
    map: *mut c_void,
    memory: SharedMemory,
    size: (u32, u32),
    /// Bytes of one picture.
    bytes: usize,
    /// For each picture a buffer per display: a buffer that several surfaces
    /// share is not reported free reliably.
    slots: [BTreeMap<String, Rc<Buffer>>; SLOTS],
    /// The newest whole picture.
    current: Option<usize>,
}

impl Frames {
    pub fn new(wayland: &Wayland, size: (u32, u32)) -> Result<Frames, Problem> {
        let bytes = size.0 as usize * size.1 as usize * 4;
        let memory = wayland.memory(bytes * SLOTS)?;
        // SAFETY: a new map of a file of that length, which only this struct
        // changes; it is taken down when the struct goes.
        let map = unsafe {
            mmap(
                std::ptr::null_mut(),
                bytes * SLOTS,
                ProtFlags::READ | ProtFlags::WRITE,
                MapFlags::SHARED,
                memory.file(),
                0,
            )
        }
        .map_err(|e| Problem::Lost(e.to_string()))?;
        Ok(Frames {
            map,
            memory,
            size,
            bytes,
            slots: Default::default(),
            current: None,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Writes the next picture, unless the desktop is still busy with all the
    /// others. False if so: the frame is left out.
    pub fn write(&mut self, draw: impl FnOnce(&mut [u8])) -> bool {
        let free = (0..SLOTS)
            .find(|i| Some(*i) != self.current && !self.slots[*i].values().any(|b| b.is_busy()));
        let Some(slot) = free else { return false };
        // SAFETY: inside the map, and `&mut self` makes this the only use of
        // it here. The desktop has said it is done with this part.
        let part = unsafe {
            let start = self.map.cast::<u8>().add(slot * self.bytes);
            std::slice::from_raw_parts_mut(start, self.bytes)
        };
        draw(part);
        self.current = Some(slot);
        true
    }

    /// Shows the newest picture on these displays. False if there is none, or
    /// none of the displays.
    pub fn show(&mut self, w: &mut Wayland, on: &Targets, fit: Fit) -> Result<bool, Problem> {
        let Some(slot) = self.current else {
            return Ok(false);
        };
        let mut shown = false;
        for display in &on.displays {
            let buffer = self.slots[slot]
                .entry(display.clone())
                .or_insert_with(|| w.buffer(&self.memory, slot * self.bytes, self.size));
            let picture = Picture {
                buffer: buffer.clone(),
                size: self.size,
                fit,
                span: on.span,
            };
            shown |= w.show(display, picture)?;
        }
        Ok(shown)
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        // SAFETY: the map made in `new`; no slice of it outlives a call.
        let _ = unsafe { munmap(self.map, self.bytes * SLOTS) };
    }
}
