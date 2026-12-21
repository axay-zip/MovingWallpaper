//! Which display's wallpaper is heard.

use crate::Display;
use crate::settings::{Settings, Spread};

/// The display whose wallpaper is heard, or `None` when it is silent. Only
/// one display ever plays sound: the chosen one, or the primary one when
/// none is chosen or the chosen one is not connected. When one picture is
/// spread over all displays, it is the primary display's wallpaper.
pub fn choose_sound(displays: &[Display], s: &Settings) -> Option<String> {
    let primary = displays.iter().find(|d| d.primary).or(displays.first())?;
    let chosen = s
        .sound_display
        .as_ref()
        .filter(|id| displays.iter().any(|d| &d.id == *id));
    let display = match (s.spread, chosen) {
        (Spread::Span, _) | (_, None) => &primary.id,
        (_, Some(id)) => id,
    };
    let wallpaper = s
        .assigned
        .get(&primary.id)
        .filter(|_| s.spread == Spread::Span);
    let wallpaper = wallpaper.or_else(|| s.assigned.get(display))?;
    let w = s.library.iter().find(|w| w.id == *wallpaper)?;
    (w.volume > 0.0 && w.volume.is_finite()).then(|| display.clone())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::Fit;
    use crate::library::Wallpaper;
    use crate::pause::Area;

    fn area(bottom: i32) -> Area {
        Area {
            left: 0,
            top: 0,
            right: 1920,
            bottom,
        }
    }

    fn display(id: &str, primary: bool) -> Display {
        Display {
            id: id.into(),
            name: id.into(),
            area: area(1080),
            work_area: area(1040),
            refresh: 60,
            scale: 1.0,
            primary,
        }
    }

    fn displays() -> Vec<Display> {
        vec![display("A", false), display("B", true)]
    }

    /// Wallpaper 1 (muted) on A, wallpaper 2 (half volume) on B, unless changed.
    fn settings(volume_a: f32, volume_b: f32) -> Settings {
        let mut s = Settings::default();
        for (id, volume) in [(1, volume_a), (2, volume_b)] {
            s.library.push(Wallpaper {
                id,
                kind: "video".into(),
                path: PathBuf::from(format!("{id}.mp4")),
                fit: Fit::default(),
                speed: 1.0,
                volume,
                scene: None,
            });
        }
        s.assigned.insert("A".into(), 1);
        s.assigned.insert("B".into(), 2);
        s
    }

    #[test]
    fn muted_by_default() {
        let mut s = Settings::default();
        s.library.push(Wallpaper {
            id: 1,
            kind: "video".into(),
            path: PathBuf::from("a.mp4"),
            fit: Fit::default(),
            speed: 1.0,
            // As every wallpaper starts out, see `add_wallpaper` in the core.
            volume: 0.0,
            scene: None,
        });
        s.assigned.insert("B".into(), 1);
        assert_eq!(choose_sound(&displays(), &s), None);
    }

    #[test]
    fn only_one_display() {
        // Both wallpapers have sound; only the primary display plays it.
        let s = settings(0.5, 0.5);
        assert_eq!(choose_sound(&displays(), &s), Some("B".into()));
        let mut s = s;
        s.sound_display = Some("A".into());
        assert_eq!(choose_sound(&displays(), &s), Some("A".into()));
    }

    #[test]
    fn the_chosen_display_decides_even_when_muted() {
        let mut s = settings(0.0, 0.5);
        s.sound_display = Some("A".into());
        assert_eq!(choose_sound(&displays(), &s), None);
    }

    #[test]
    fn unplugged_sound_display_falls_back_to_primary() {
        let mut s = settings(0.0, 0.5);
        s.sound_display = Some("gone".into());
        assert_eq!(choose_sound(&displays(), &s), Some("B".into()));
    }

    #[test]
    fn spanning_plays_the_primary_display_wallpaper() {
        let mut s = settings(0.0, 0.5);
        s.spread = Spread::Span;
        s.sound_display = Some("A".into());
        // The one picture over all displays is the primary display's choice.
        assert_eq!(choose_sound(&displays(), &s), Some("B".into()));
    }
}
