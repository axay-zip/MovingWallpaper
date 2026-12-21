//! Wallpaper entries of the library.

use crate::scene::Scene;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// What making a smaller copy ends with when the person stopped it.
pub const COPY_STOPPED: &str = "Making the smaller copy was stopped";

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
    /// What a `scene` entry draws; its path then names the scene, not a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<Scene>,
}

fn default_speed() -> f32 {
    1.0
}

impl Wallpaper {
    pub fn is_supported(&self) -> bool {
        matches!(self.kind.as_str(), "video" | "gif" | "scene")
    }

    pub fn is_scene(&self) -> bool {
        self.kind == "scene"
    }

    /// A scene entry's scene, with default options if an older version of
    /// the app dropped them.
    pub fn scene(&self) -> Option<Scene> {
        if !self.is_scene() {
            return None;
        }
        self.scene
            .or_else(|| Scene::from_path(&self.path.to_string_lossy()))
    }

    /// Pulls hand-edited or damaged values into their allowed range.
    pub(crate) fn clamp_values(&mut self) {
        self.speed = clamp_or(self.speed, SPEED_MIN, SPEED_MAX, 1.0);
        self.volume = clamp_or(self.volume, 0.0, 1.0, 0.0);
        if self.is_scene() {
            self.scene = self.scene();
        }
        if let Some(scene) = self.scene.as_mut() {
            scene.clamp_values();
        }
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
