use super::*;

/// Small enough to render every frame quickly, the same shape as the real one.
fn small(shape: Shape) -> (u32, u32) {
    let (w, h) = shape.size();
    (w / 16, h / 16)
}

fn difference(a: &[u8], b: &[u8]) -> f64 {
    let sum: u64 = a
        .iter()
        .zip(b)
        .map(|(x, y)| u64::from(x.abs_diff(*y)))
        .sum();
    sum as f64 / a.len() as f64
}

#[test]
fn first_and_last_frames_join() {
    for shape in Shape::ALL {
        let size = small(shape);
        let frames: Vec<Vec<u8>> = (0..FRAMES).map(|f| render(shape, f, size)).collect();
        let steps: Vec<f64> = frames
            .windows(2)
            .map(|p| difference(&p[0], &p[1]))
            .collect();
        let largest = steps.iter().copied().fold(0.0, f64::max);
        let seam = difference(&frames[FRAMES as usize - 1], &frames[0]);
        assert!(largest > 0.0, "{shape:?} does not move");
        assert!(
            seam <= largest,
            "{shape:?}: seam {seam} against at most {largest}"
        );
    }
}

#[test]
fn same_input_same_picture() {
    let size = small(Shape::Wide);
    assert_eq!(render(Shape::Wide, 17, size), render(Shape::Wide, 17, size));
    assert_ne!(render(Shape::Wide, 17, size), render(Shape::Wide, 18, size));
}

#[test]
fn each_shape_has_its_own_composition() {
    let all: Vec<Composition> = Shape::ALL.iter().map(|s| composition(*s)).collect();
    for (i, a) in all.iter().enumerate() {
        for b in &all[i + 1..] {
            assert_ne!(a, b, "two shapes share one composition");
        }
    }
    for shape in Shape::ALL {
        let c = composition(shape);
        let (w, h) = shape.size();
        let (w, h) = (f64::from(w), f64::from(h));
        // The sun, the one thing people look at, keeps 10% from every edge.
        let r = c.sun_radius * h.min(w);
        let (x, y) = (c.sun.0 * w, c.sun.1 * h);
        assert!(
            x - r >= 0.1 * w && x + r <= 0.9 * w,
            "{shape:?} sun across a side edge"
        );
        assert!(
            y - r >= 0.1 * h && y + r <= 0.9 * h,
            "{shape:?} sun across a top or bottom edge"
        );
        // The nearest hills never rise above the middle of the picture.
        assert!(
            c.layers.iter().all(|l| l.top >= 0.35),
            "{shape:?} hills too high"
        );
    }
}

#[test]
fn sizes_are_the_plan_s() {
    assert_eq!(Shape::Wide.size(), (2560, 1440));
    assert_eq!(Shape::Ultra.size(), (3440, 1440));
    assert_eq!(Shape::Tall.size(), (1440, 2560));
    assert_eq!(FRAMES, 360);
    assert_eq!(FPS, 30);
}

#[test]
fn pictures_have_the_size_asked_for() {
    assert_eq!(render(Shape::Tall, 0, (90, 160)).len(), 90 * 160 * 3);
}
