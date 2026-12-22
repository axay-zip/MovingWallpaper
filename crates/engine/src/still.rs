//! Which picture of a video becomes the still, and how large it is.

/// How far to look for a picture that is not black. In 100-nanosecond units.
pub const SEARCH_TIME: i64 = 100_000_000;

/// Darker than this counts as black.
const DARK: f32 = 0.06;

/// Chooses the time of the first frame that is not almost black, from times
/// and mean brightnesses (0 to 1). If all are dark, the first one.
pub fn pick_still(frames: impl Iterator<Item = (i64, f32)>) -> i64 {
    let mut first = None;
    for (time, brightness) in frames {
        if brightness > DARK {
            return time;
        }
        first.get_or_insert(time);
    }
    first.unwrap_or(0)
}

/// The size of the still: that of the upright picture, if it is not too large.
pub fn limited(size: (u32, u32), max_side: u32) -> (u32, u32) {
    let longer = size.0.max(size.1);
    if longer <= max_side {
        return size;
    }
    let side = |side: u32| {
        let scaled = u64::from(side) * u64::from(max_side) + u64::from(longer / 2);
        ((scaled / u64::from(longer)) as u32).max(1)
    };
    (side(size.0), side(size.1))
}

/// Mean brightness of a picture (blue, green, red, unused), from 0 to 1.
pub fn brightness(pixels: &[u8]) -> f32 {
    let (pixels, _) = pixels.as_chunks::<4>();
    let sum: u64 = pixels
        .iter()
        .map(|[blue, green, red, _]| {
            // The weights of BT.709, in ten-thousandths.
            u64::from(*red) * 2126 + u64::from(*green) * 7152 + u64::from(*blue) * 722
        })
        .sum();
    sum as f32 / (pixels.len().max(1) as f32 * 255.0 * 10_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX_SIDE: u32 = 3840;

    #[test]
    fn black_intro_is_skipped() {
        let frames = [(0, 0.0), (10, 0.06), (20, 0.061), (30, 0.9)];
        let mut read = 0;
        let picked = pick_still(frames.into_iter().inspect(|_| read += 1));
        assert_eq!((picked, read), (20, 3));
        assert_eq!(pick_still([(5, 0.0), (15, 0.01)].into_iter()), 5);
        assert_eq!(pick_still(std::iter::empty()), 0);
    }

    #[test]
    fn only_large_pictures_are_made_smaller() {
        assert_eq!(limited((3840, 2160), MAX_SIDE), (3840, 2160));
        assert_eq!(limited((64, 32), MAX_SIDE), (64, 32));
        assert_eq!(limited((2160, 7680), MAX_SIDE), (1080, 3840));
        assert_eq!(limited((16_384, 2), MAX_SIDE), (3840, 1));
    }
}
