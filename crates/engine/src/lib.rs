//! Pure logic for the wallpaper app. No operating system calls beyond std file access.

pub mod background;
pub mod display;
pub mod estimate;
pub mod explorer;
pub mod fit;
pub mod gif;
pub mod hills;
pub mod library;
pub mod pacing;
pub mod pause;
pub mod scene;
pub mod settings;
pub mod sound;
pub mod still;
pub mod taskbar;
pub mod watch;

pub use display::{Changes, Display, plan_changes};
pub use estimate::{Estimate, Limits, Media, Screen, Trial, Verdict, estimate, verdict};
pub use fit::{Shape, fit_rects, nearest_shape};
pub use library::{Fit, Wallpaper};
pub use settings::{Loaded, Quality, Settings, Spread, Theme, config_dir, load, save};
