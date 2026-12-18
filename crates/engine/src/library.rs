//! Wallpaper entries of the library.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const SPEED_MIN: f32 = 0.25;
pub const SPEED_MAX: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Fit {
    /// Cover the display, cropping the overflow.
    #[default]
    Fill,
    /// Show everything, leaving bars.
    Contain,
    /// Distort to the display shape.
    Stretch,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Wallpaper {
    pub id: u64,
    /// Kept as text so entries written by a newer version survive a round trip.
    pub kind: String,
    pub path: PathBuf,
    #[serde(default)]
    pub fit: Fit,
    #[serde(default = "default_speed")]
    pub speed: f32,
    #[serde(default)]
    pub volume: f32,
}

fn default_speed() -> f32 {
    1.0
}

impl Wallpaper {
    pub fn is_supported(&self) -> bool {
        matches!(self.kind.as_str(), "video" | "gif")
    }

    /// Pulls hand-edited or damaged values into their allowed range.
    pub(crate) fn clamp_values(&mut self) {
        self.speed = clamp_or(self.speed, SPEED_MIN, SPEED_MAX, 1.0);
        self.volume = clamp_or(self.volume, 0.0, 1.0, 0.0);
    }
}

// NaN compares false with everything, so it needs its own fallback.
fn clamp_or(v: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if v.is_nan() {
        fallback
    } else {
        v.clamp(min, max)
    }
}
