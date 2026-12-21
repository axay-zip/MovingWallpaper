//! What a wallpaper will cost, and whether the computer can carry it.
//! A value that is not known stays unknown here; it is never turned into 0.

use serde::{Deserialize, Serialize};

const MB: u64 = 1_048_576;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Media {
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub codec: String,
    pub ten_bit: bool,
    pub file_bytes: u64,
    pub kind: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Screen {
    pub width: u32,
    pub height: u32,
}

/// A short hidden test play of the file, measured without the wallpaper window.
/// It holds the file's own cost on top of the idle app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trial {
    pub graphics_bytes: u64,
    pub ram_bytes: u64,
    pub hardware: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub ram_total: u64,
    pub ram_free: u64,
    pub graphics_total: Option<u64>,
    pub graphics_free: Option<u64>,
    pub shared_memory: bool,
    pub max_size: Option<(u32, u32)>,
}

/// Cost of the whole app while the wallpaper plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Estimate {
    pub ram: u64,
    pub graphics: u64,
    /// True when a trial gave the numbers, false when a formula did.
    pub measured: bool,
    /// Size of the video or picture, for the size limit of the graphics card.
    pub size: (u32, u32),
    /// False for GIFs, which the program draws itself; the card's size limit
    /// then does not apply.
    pub decoded_by_card: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verdict {
    Comfortable,
    /// Every reason, in plain words.
    Heavy(Vec<String>),
    CannotRun(String),
}

/// RAM of the app playing a video, when no trial could be made.
const APP_RAM: u64 = 45 * MB;
/// What the idle app adds on top of a trial's RAM, because the trial is
/// measured without it (measured: 1.7 MB).
const TRIAL_APP_ALLOWANCE: u64 = 2 * MB;
/// Extra graphics memory on top of a trial, for what the trial cannot see.
const TRIAL_MARGIN: u64 = 9 * MB;
/// Fixed graphics cost of the decoder, in the formula used without a trial.
/// With two buffers per screen, 4K on one 4K screen still comes to the
/// measured 348 MB.
const DECODER_BASE: u64 = 33 * MB;

fn pixels(width: u32, height: u32) -> u64 {
    // Two u32 values multiplied always fit in u64.
    u64::from(width) * u64::from(height)
}

/// Two 4-byte buffers for each screen: the player draws into one, and the
/// desktop keeps a copy of a visible window's picture (measured: 316 MB in a
/// hidden window, 348 MB on the screen, for 4K).
fn screen_buffers(screens: &[Screen]) -> u64 {
    screens.iter().fold(0u64, |sum, s| {
        sum.saturating_add(pixels(s.width, s.height).saturating_mul(8))
    })
}

/// What a scene the app draws itself needs: two pictures of the largest
/// screen, the hills' layers (at most 1920 wide, six of them), and a little
/// memory for drawing.
pub fn scene_estimate(screens: &[Screen]) -> Estimate {
    let largest = screens
        .iter()
        .max_by_key(|s| u64::from(s.width) * u64::from(s.height))
        .map_or((1920, 1080), |s| (s.width, s.height));
    let picture = u64::from(largest.0) * u64::from(largest.1) * 4;
    let hills = 1920 * 1080 * 4 * 6;
    Estimate {
        ram: SCENE_RAM,
        graphics: 2 * picture + hills + SCENE_SURFACE_ALLOWANCE,
        measured: false,
        size: largest,
        decoded_by_card: true,
    }
}

/// The app's memory with a scene drawing: Direct2D and DirectWrite.
pub const SCENE_RAM: u64 = APP_RAM + 20 * MB;
/// What drawing to the wallpaper windows adds on the card.
pub const SCENE_SURFACE_ALLOWANCE: u64 = 8 * MB;

pub fn estimate(m: &Media, screens: &[Screen], trial: Option<&Trial>) -> Estimate {
    let buffers = screen_buffers(screens);
    let size = (m.width, m.height);
    if let Some(t) = trial {
        return Estimate {
            ram: t.ram_bytes.saturating_add(TRIAL_APP_ALLOWANCE),
            graphics: t
                .graphics_bytes
                .saturating_add(buffers)
                .saturating_add(TRIAL_MARGIN),
            measured: true,
            size,
            decoded_by_card: m.kind != "gif",
        };
    }
    let px = pixels(m.width, m.height);
    if m.kind == "gif" {
        let canvas = px.saturating_mul(4);
        return Estimate {
            ram: APP_RAM
                .saturating_add(canvas.saturating_mul(2))
                .saturating_add(m.file_bytes),
            graphics: canvas.saturating_add(buffers),
            measured: false,
            size,
            decoded_by_card: false,
        };
    }
    // Twelve frames held by the decoder, 2.65 bytes per pixel (5.3 for 10-bit).
    let per_frame_x100 = if m.ten_bit { 530 } else { 265 };
    let frames = px.saturating_mul(12).saturating_mul(per_frame_x100) / 100;
    Estimate {
        ram: APP_RAM,
        graphics: frames.saturating_add(buffers).saturating_add(DECODER_BASE),
        measured: false,
        size,
        decoded_by_card: true,
    }
}

/// How much of `free` a use of `used` takes: 0 fine, 1 heavy, 2 too much.
/// Up to and including half is fine; up to and including all of it is heavy.
fn level(used: u64, free: u64) -> u8 {
    if used > free {
        2
    } else if u128::from(used) * 2 > u128::from(free) {
        1
    } else {
        0
    }
}

pub fn verdict(e: &Estimate, l: &Limits, hardware: Option<bool>) -> Verdict {
    // GIFs are drawn by the program itself, so the card's size limit does not apply.
    let too_big = e.decoded_by_card
        && l.max_size
            .is_some_and(|(w, h)| e.size.0 > w || e.size.1 > h);
    if too_big && hardware.is_none() {
        return Verdict::CannotRun(
            "This file is larger than your graphics card is known to play.".into(),
        );
    }

    // Each kind of memory against its own free amount, unless graphics memory is
    // part of the RAM. An unknown amount is skipped, never taken as zero.
    // With shared memory the combined figure replaces the RAM one, so the person
    // reads one reason, not two alike.
    let ram = if l.shared_memory {
        0
    } else {
        level(e.ram, l.ram_free)
    };
    let (graphics, together) = if l.shared_memory {
        (0, level(e.ram.saturating_add(e.graphics), l.ram_free))
    } else {
        (l.graphics_free.map_or(0, |free| level(e.graphics, free)), 0)
    };
    if ram == 2 {
        return Verdict::CannotRun(
            "Your computer does not have enough free memory for this.".into(),
        );
    }
    if graphics == 2 {
        return Verdict::CannotRun(
            "Your graphics card does not have enough free memory for this.".into(),
        );
    }
    if together == 2 {
        return Verdict::CannotRun(
            "Your computer does not have enough free memory for this.".into(),
        );
    }

    let mut reasons = Vec::new();
    if ram == 1 {
        reasons.push("It would use more than half of the free memory.".to_string());
    }
    if graphics == 1 {
        reasons.push("It would use more than half of the free graphics memory.".to_string());
    }
    if together == 1 {
        reasons.push(
            "Together with the app, it would use more than half of the free memory.".to_string(),
        );
    }
    if hardware == Some(false) {
        reasons.push(
            "Your graphics card cannot play this file, so the processor does the work. \
             This can slow the computer down."
                .to_string(),
        );
    }
    if reasons.is_empty() {
        Verdict::Comfortable
    } else {
        Verdict::Heavy(reasons)
    }
}

#[cfg(test)]
mod scene_tests {
    use super::*;

    #[test]
    fn scene_needs_two_pictures_and_the_hills() {
        let e = scene_estimate(&[Screen {
            width: 3840,
            height: 2160,
        }]);
        let picture = 3840 * 2160 * 4;
        let hills = 1920 * 1080 * 4 * 6;
        assert_eq!(e.graphics, 2 * picture + hills + SCENE_SURFACE_ALLOWANCE);
        assert_eq!(e.ram, SCENE_RAM);
        assert_eq!(e.size, (3840, 2160));
        assert!(e.decoded_by_card);
        assert!(!e.measured);
    }

    #[test]
    fn scene_estimate_without_screens_is_small() {
        let e = scene_estimate(&[]);
        assert_eq!(e.size, (1920, 1080));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(w: u32, h: u32, ten_bit: bool) -> Media {
        Media {
            width: w,
            height: h,
            fps: 30.0,
            codec: "h264".into(),
            ten_bit,
            file_bytes: 50 * MB,
            kind: "video".into(),
        }
    }

    fn gif(w: u32, h: u32, file_bytes: u64) -> Media {
        Media {
            kind: "gif".into(),
            file_bytes,
            ..video(w, h, false)
        }
    }

    const UHD: Screen = Screen {
        width: 3840,
        height: 2160,
    };
    const HD: Screen = Screen {
        width: 1920,
        height: 1080,
    };

    fn buffer(s: Screen) -> u64 {
        4 * s.width as u64 * s.height as u64
    }

    fn trial(graphics_mb: u64, ram_mb: u64) -> Trial {
        Trial {
            graphics_bytes: graphics_mb * MB,
            ram_bytes: ram_mb * MB,
            hardware: true,
        }
    }

    #[test]
    fn matches_measured_prototype() {
        let e = estimate(&video(3840, 2160, false), &[UHD], None);
        let measured = 348 * MB;
        assert!(
            e.graphics.abs_diff(measured) * 20 <= measured,
            "graphics {}",
            e.graphics
        );
        assert_eq!(e.ram, 45 * MB);
        assert!(!e.measured);
    }

    #[test]
    fn ten_bit_pins_the_exact_formula() {
        let e = estimate(&video(3840, 2160, true), &[UHD], None);
        assert_eq!(
            e.graphics,
            12 * 8_294_400 * 530 / 100 + 2 * 33_177_600 + 33 * MB
        );
        let e = estimate(&video(3840, 2160, false), &[UHD], None);
        assert_eq!(
            e.graphics,
            12 * 8_294_400 * 265 / 100 + 2 * 33_177_600 + 33 * MB
        );
    }

    #[test]
    fn trial_ignores_ten_bit() {
        let t = trial(100, 30);
        let eight = estimate(&video(3840, 2160, false), &[UHD], Some(&t));
        let ten = estimate(&video(3840, 2160, true), &[UHD], Some(&t));
        assert_eq!(eight, ten);
    }

    #[test]
    fn trial_wins_over_formula() {
        let t = trial(100, 30);
        let e = estimate(&video(3840, 2160, false), &[UHD], Some(&t));
        assert!(e.measured);
        // The player's buffer and the desktop's copy of it.
        assert_eq!(e.graphics, 100 * MB + 2 * buffer(UHD) + 9 * MB);
        // The trial's RAM and the idle app's 2 MB; no guess of 45 MB.
        assert_eq!(e.ram, 32 * MB);
    }

    #[test]
    fn trial_ram_is_the_trial_and_the_idle_app() {
        let at = |ram_mb| estimate(&video(1920, 1080, false), &[HD], Some(&trial(1, ram_mb))).ram;
        assert_eq!(at(70), 72 * MB);
        assert_eq!(at(0), 2 * MB);
        // Without a trial the guess stays.
        assert_eq!(
            estimate(&video(1920, 1080, false), &[HD], None).ram,
            45 * MB
        );
    }

    #[test]
    fn two_screens_share_decoding() {
        let m = video(3840, 2160, false);
        let t = trial(100, 30);
        for trial in [None, Some(&t)] {
            let one = estimate(&m, &[UHD], trial);
            let two = estimate(&m, &[UHD, HD], trial);
            assert_eq!(two.graphics - one.graphics, 2 * buffer(HD));
            assert_eq!(two.ram, one.ram);
        }
    }

    #[test]
    fn gif_counts_three_canvases() {
        let g = gif(500, 300, 1234);
        let canvas = 4 * 500 * 300;
        let e = estimate(&g, &[HD], None);
        assert_eq!(e.ram, 45 * MB + 2 * canvas + 1234);
        assert_eq!(e.graphics, canvas + 2 * buffer(HD));
        assert_eq!(
            e.ram + e.graphics,
            45 * MB + 3 * canvas + 1234 + 2 * buffer(HD)
        );
        assert!(!e.measured);
    }

    #[test]
    fn gif_with_a_trial_uses_the_trial_rule() {
        let t = trial(10, 50);
        let e = estimate(&gif(500, 300, 1234), &[HD], Some(&t));
        assert!(e.measured);
        assert_eq!(e.graphics, 10 * MB + 2 * buffer(HD) + 9 * MB);
        assert_eq!(e.ram, 52 * MB);
    }

    #[test]
    fn estimate_keeps_the_size_for_the_size_limit() {
        assert_eq!(
            estimate(&video(3840, 2160, false), &[UHD], None).size,
            (3840, 2160)
        );
    }

    #[test]
    fn no_screens_still_costs_something() {
        let e = estimate(&video(1920, 1080, false), &[], None);
        assert!(e.graphics > 65 * MB);
    }

    #[test]
    fn huge_and_zero_sizes_do_not_panic() {
        let huge = Media {
            file_bytes: u64::MAX,
            ..video(u32::MAX, u32::MAX, true)
        };
        let big = Screen {
            width: u32::MAX,
            height: u32::MAX,
        };
        let t = Trial {
            graphics_bytes: u64::MAX,
            ram_bytes: u64::MAX,
            hardware: true,
        };
        for m in [
            huge.clone(),
            Media {
                kind: "gif".into(),
                ..huge
            },
        ] {
            let _ = estimate(&m, &[big, big, big], None);
            let _ = estimate(&m, &[big, big, big], Some(&t));
        }
        let zero = Screen {
            width: 0,
            height: 0,
        };
        let _ = estimate(&video(0, 0, false), &[zero], None);
        let _ = estimate(&gif(0, 0, 0), &[], None);
    }

    fn limits() -> Limits {
        Limits {
            ram_total: 2000,
            ram_free: 1000,
            graphics_total: None,
            graphics_free: None,
            shared_memory: false,
            max_size: None,
        }
    }

    fn cost(ram: u64, graphics: u64) -> Estimate {
        Estimate {
            ram,
            graphics,
            measured: true,
            size: (1920, 1080),
            decoded_by_card: true,
        }
    }

    fn is_heavy(v: &Verdict) -> bool {
        matches!(v, Verdict::Heavy(_))
    }

    fn is_cannot(v: &Verdict) -> bool {
        matches!(v, Verdict::CannotRun(_))
    }

    #[test]
    fn verdicts() {
        let l = limits();
        assert_eq!(verdict(&cost(490, 0), &l, Some(true)), Verdict::Comfortable);
        assert!(is_heavy(&verdict(&cost(510, 0), &l, Some(true))));
        assert!(is_cannot(&verdict(&cost(1010, 0), &l, Some(true))));
        let soft = verdict(&cost(100, 0), &l, Some(false));
        assert!(is_heavy(&soft), "software decoding is heavy: {soft:?}");
    }

    #[test]
    fn exact_boundaries() {
        let l = limits();
        assert_eq!(verdict(&cost(500, 0), &l, None), Verdict::Comfortable);
        assert!(is_heavy(&verdict(&cost(501, 0), &l, None)));
        assert!(is_heavy(&verdict(&cost(1000, 0), &l, None)));
        assert!(is_cannot(&verdict(&cost(1001, 0), &l, None)));
    }

    #[test]
    fn graphics_has_its_own_free_amount() {
        let l = Limits {
            graphics_free: Some(1000),
            ..limits()
        };
        assert_eq!(verdict(&cost(100, 490), &l, None), Verdict::Comfortable);
        assert!(is_heavy(&verdict(&cost(100, 510), &l, None)));
        assert!(is_heavy(&verdict(&cost(100, 1000), &l, None)));
        assert!(is_cannot(&verdict(&cost(100, 1010), &l, None)));
    }

    #[test]
    fn the_worse_result_wins() {
        let l = Limits {
            graphics_free: Some(1000),
            ..limits()
        };
        assert!(is_cannot(&verdict(&cost(100, 1010), &l, None)));
        assert!(is_cannot(&verdict(&cost(510, 1010), &l, None)));
        assert!(is_cannot(&verdict(&cost(1010, 100), &l, None)));
        assert!(is_heavy(&verdict(&cost(510, 100), &l, None)));
    }

    #[test]
    fn unknown_limit_never_blocks() {
        let l = limits();
        // Graphics memory far above any real card, but its free amount is unknown.
        let e = Estimate {
            ram: 10,
            graphics: u64::MAX,
            measured: false,
            size: (u32::MAX, u32::MAX),
            decoded_by_card: true,
        };
        assert_eq!(verdict(&e, &l, None), Verdict::Comfortable);
        assert_eq!(verdict(&e, &l, Some(true)), Verdict::Comfortable);
    }

    #[test]
    fn shared_memory_is_added_up() {
        let l = Limits {
            shared_memory: true,
            ..limits()
        };
        // Each is under half of free RAM; together they are 60%.
        let v = verdict(&cost(300, 300), &l, None);
        assert!(is_heavy(&v), "{v:?}");
        // One combined reason, not two near-identical ones.
        let Verdict::Heavy(reasons) = verdict(&cost(600, 100), &l, None) else {
            panic!("expected Heavy");
        };
        assert_eq!(reasons.len(), 1, "{reasons:?}");
        let Verdict::Heavy(reasons) = verdict(&cost(300, 300), &l, Some(false)) else {
            panic!("expected Heavy");
        };
        assert_eq!(reasons.len(), 2, "{reasons:?}");
        assert!(is_cannot(&verdict(&cost(600, 500), &l, None)));
        assert_eq!(verdict(&cost(250, 250), &l, None), Verdict::Comfortable);
        // A dedicated free amount means nothing when memory is shared.
        let l = Limits {
            graphics_free: Some(10),
            ..l
        };
        assert!(is_heavy(&verdict(&cost(300, 300), &l, None)));
    }

    #[test]
    fn dedicated_memory_is_not_added_up() {
        assert_eq!(
            verdict(&cost(300, 300), &limits(), None),
            Verdict::Comfortable
        );
    }

    #[test]
    fn size_limit_blocks_only_when_hardware_is_unknown() {
        let l = Limits {
            max_size: Some((4096, 4096)),
            ..limits()
        };
        let e = Estimate {
            size: (8192, 4320),
            ..cost(10, 10)
        };
        assert!(is_cannot(&verdict(&e, &l, None)));
        // A trial played it, so the limit does not matter.
        assert_eq!(verdict(&e, &l, Some(true)), Verdict::Comfortable);
        // Software decoding is slow but works.
        assert!(is_heavy(&verdict(&e, &l, Some(false))));
    }

    #[test]
    fn size_limit_is_per_side_and_not_swapped() {
        let l = Limits {
            max_size: Some((5000, 4000)),
            ..limits()
        };
        let at_limit = Estimate {
            size: (5000, 4000),
            ..cost(10, 10)
        };
        assert_eq!(verdict(&at_limit, &l, None), Verdict::Comfortable);
        let taller = Estimate {
            size: (4000, 5000),
            ..cost(10, 10)
        };
        assert!(is_cannot(&verdict(&taller, &l, None)));
        let wider = Estimate {
            size: (5001, 100),
            ..cost(10, 10)
        };
        assert!(is_cannot(&verdict(&wider, &l, None)));
    }

    #[test]
    fn gifs_are_never_blocked_by_the_size_limit() {
        let l = Limits {
            max_size: Some((100, 100)),
            ram_free: 100_000 * MB,
            ..limits()
        };
        let g = estimate(&gif(500, 300, 10), &[HD], None);
        assert!(!g.decoded_by_card);
        let with_trial = estimate(&gif(500, 300, 10), &[HD], Some(&trial(10, 50)));
        assert!(!with_trial.decoded_by_card);
        assert_eq!(verdict(&g, &l, None), Verdict::Comfortable);
        assert!(estimate(&video(500, 300, false), &[HD], None).decoded_by_card);
        let v = Estimate {
            decoded_by_card: true,
            ..g
        };
        assert!(is_cannot(&verdict(&v, &l, None)));
    }

    #[test]
    fn unknown_size_limit_never_blocks() {
        let e = Estimate {
            size: (u32::MAX, u32::MAX),
            decoded_by_card: true,
            ..cost(10, 10)
        };
        assert_eq!(verdict(&e, &limits(), None), Verdict::Comfortable);
    }

    #[test]
    fn heavy_lists_every_reason() {
        let l = Limits {
            graphics_free: Some(1000),
            ..limits()
        };
        let Verdict::Heavy(reasons) = verdict(&cost(510, 510), &l, Some(false)) else {
            panic!("expected Heavy");
        };
        assert_eq!(reasons.len(), 3, "{reasons:?}");
        let mut unique = reasons.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 3);
    }

    #[test]
    fn texts_are_plain_sentences() {
        let l = Limits {
            graphics_free: Some(1000),
            max_size: Some((100, 100)),
            ..limits()
        };
        let texts = [
            verdict(&cost(510, 510), &l, Some(false)),
            verdict(&cost(1010, 0), &l, Some(true)),
            verdict(&cost(10, 10), &l, None),
        ];
        for v in texts {
            let all = match v {
                Verdict::Heavy(r) => r,
                Verdict::CannotRun(r) => vec![r],
                Verdict::Comfortable => panic!("expected a reason"),
            };
            for t in all {
                assert!(t.len() > 15 && t.ends_with('.') && !t.contains('!'), "{t}");
            }
        }
    }

    #[test]
    fn extreme_numbers_do_not_panic() {
        let e = Estimate {
            ram: u64::MAX,
            graphics: u64::MAX,
            measured: false,
            size: (u32::MAX, 0),
            decoded_by_card: true,
        };
        let l = Limits {
            ram_total: u64::MAX,
            ram_free: u64::MAX,
            graphics_total: Some(u64::MAX),
            graphics_free: Some(u64::MAX),
            shared_memory: true,
            max_size: Some((0, 0)),
        };
        let _ = verdict(&e, &l, None);
        let _ = verdict(
            &e,
            &Limits {
                shared_memory: false,
                ..l
            },
            Some(false),
        );
        let zero = Limits {
            ram_free: 0,
            ..limits()
        };
        assert_eq!(verdict(&cost(0, 0), &zero, None), Verdict::Comfortable);
    }
}
