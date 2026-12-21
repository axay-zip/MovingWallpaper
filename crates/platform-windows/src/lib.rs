//! Everything that talks to Windows.

pub mod background;
pub mod desktop;
pub mod displays;
pub mod gif;
pub mod optimize;
pub mod pipe;
mod player;
pub mod probe;
pub mod render;
pub mod scene;
mod screen;
pub mod session;
pub mod shell;
mod slot;
pub mod sound;
pub mod source;
pub mod startup;
pub mod still;
pub mod taskbar;
#[cfg(test)]
mod test_support;
pub mod theme;
mod timeline;
pub mod video;
pub mod watcher;

pub use background::{Background, StillError, WindowsBackend};
#[doc(hidden)]
pub use desktop::SURFACE_CLASS;
pub use desktop::{AttachError, AttachRetry, DesktopLayer, Surface, taskbar_created_message};
pub use displays::{displays, enable_dpi_awareness};
pub use engine::{Changes, Display, plan_changes};
pub use session::{FrameLimiter, Session, SessionEvent, SessionOptions};
pub use source::{Failure, Frame, FrameSource, check_size};
pub use still::{make_scene_picture, make_still, make_thumbnail};
