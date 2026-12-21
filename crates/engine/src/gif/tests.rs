use super::*;

#[test]
fn the_size_limit_has_its_edge_at_4k_uhd_times_four() {
    assert_eq!(check_gif_size(7_680, 4_320), Ok(()));
    assert!(check_gif_size(7_681, 4_320).is_err());
    assert!(check_gif_size(4_320, 7_681).is_err());
    assert_eq!(check_gif_size(1, 1), Ok(()));
    assert_eq!(check_gif_size(16_384, 2_025), Ok(()));
    assert!(check_gif_size(16_384, 2_026).is_err());
}

/// A picture for the canvas alone.
fn picture_of<'a>(
    rect: (u16, u16, u16, u16),
    dispose: DisposalMethod,
    indices: &'a [u8],
    colours: &'a [[u8; 4]; 256],
) -> Picture<'a> {
    Picture {
        left: rect.0,
        top: rect.1,
        width: rect.2,
        height: rect.3,
        dispose,
        transparent: None,
        interlaced: false,
        indices,
        colours,
    }
}

#[test]
fn previous_saves_and_restores_only_the_frame() {
    let mut colours = [[0, 0, 0, 255]; 256];
    colours[1] = [0, 255, 0, 255];
    let mut canvas = Canvas::new((8, 8)).unwrap();
    let rect = |left, top, right, bottom| Rect {
        left,
        top,
        right,
        bottom,
    };
    let big = [1; 64];
    canvas
        .paint(&picture_of(
            (0, 0, 8, 8),
            DisposalMethod::Keep,
            &big,
            &colours,
        ))
        .unwrap();
    assert_eq!(canvas.dirty.take(), Some(rect(0, 0, 8, 8)));
    // The second canvas is only made for a frame that needs it.
    assert!(canvas.previous.is_none());
    let small = [1; 4];
    canvas
        .paint(&picture_of(
            (1, 1, 2, 2),
            DisposalMethod::Previous,
            &small,
            &colours,
        ))
        .unwrap();
    assert_eq!(canvas.previous.as_ref().map(Vec::len), Some(2 * 2 * 4));
    assert_eq!(canvas.dirty.take(), Some(rect(1, 1, 3, 3)));
    let one = [1];
    canvas
        .paint(&picture_of(
            (6, 6, 1, 1),
            DisposalMethod::Keep,
            &one,
            &colours,
        ))
        .unwrap();
    // The restored square and the new pixel, and not the whole canvas.
    assert_eq!(canvas.dirty.take(), Some(rect(1, 1, 7, 7)));
}
