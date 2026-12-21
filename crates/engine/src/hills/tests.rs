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
    for (shape, time) in every() {
        let size = small(shape);
        let frames: Vec<Vec<u8>> = (0..FRAMES).map(|f| render(shape, time, f, size)).collect();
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
    let at = |frame| render(Shape::Wide, Time::Dusk, frame, size);
    assert_eq!(at(17), at(17));
    assert_ne!(at(17), at(18));
}

#[test]
fn each_shape_has_its_own_composition() {
    let all: Vec<Composition> = Shape::ALL
        .iter()
        .map(|s| composition(*s, Time::Dusk))
        .collect();
    for (i, a) in all.iter().enumerate() {
        for b in &all[i + 1..] {
            assert_ne!(a, b, "two shapes share one composition");
        }
    }
    for (shape, time) in every() {
        let c = composition(shape, time);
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
    assert_eq!(
        render(Shape::Tall, Time::Dawn, 0, (90, 160)).len(),
        90 * 160 * 3
    );
}

fn every() -> impl Iterator<Item = (Shape, Time)> {
    Shape::ALL
        .into_iter()
        .flat_map(|s| Time::ALL.into_iter().map(move |t| (s, t)))
}

#[test]
fn dawn_and_dusk_differ_only_in_colour() {
    for shape in Shape::ALL {
        let (dawn, dusk) = (
            composition(shape, Time::Dawn),
            composition(shape, Time::Dusk),
        );
        assert_eq!((dawn.sun, dawn.sun_radius), (dusk.sun, dusk.sun_radius));
        let geometry = |c: &Composition| {
            c.layers
                .iter()
                .map(|l| (l.top, l.span, l.hills, l.drift))
                .collect::<Vec<_>>()
        };
        assert_eq!(geometry(&dawn), geometry(&dusk));
        assert_ne!(dawn.sky, dusk.sky);
    }
}

#[test]
fn dawn_is_the_lighter_one() {
    let size = small(Shape::Wide);
    let mean = |t| {
        let p = render(Shape::Wide, t, 0, size);
        p.iter().map(|v| f64::from(*v)).sum::<f64>() / p.len() as f64
    };
    assert!(mean(Time::Dawn) > mean(Time::Dusk) + 40.0);
}

#[test]
fn the_names_say_which_is_which() {
    assert_eq!(file_name(Shape::Wide, Time::Dawn), "default-16x9-dawn.mp4");
    assert_eq!(file_name(Shape::Ultra, Time::Dusk), "default-21x9-dusk.mp4");
    assert_eq!(file_name(Shape::Tall, Time::Dawn), "default-9x16-dawn.mp4");
}

/// Paints straight-alpha RGBA over RGB.
fn over(base: &mut [u8], layer: &[u8], width: u32, extra: u32, size: (u32, u32)) {
    let lw = width;
    for y in 0..size.1 {
        for x in 0..size.0 {
            let l = ((y * lw + x + extra) * 4) as usize;
            let b = ((y * size.0 + x) * 3) as usize;
            let a = f64::from(layer[l + 3]) / 255.0;
            for c in 0..3 {
                let mixed = f64::from(base[b + c]) * (1.0 - a) + f64::from(layer[l + c]) * a;
                base[b + c] = mixed.round() as u8;
            }
        }
    }
}

#[test]
fn layers_stack_up_to_the_first_frame() {
    for (shape, time) in every() {
        let size = small(shape);
        let layers = render_layers(shape, time, size, 4);
        assert_eq!(layers.sky.len(), (size.0 * size.1 * 4) as usize);
        assert_eq!(layers.ranges.len(), 5);
        let mut picture: Vec<u8> = layers
            .sky
            .chunks(4)
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        for range in &layers.ranges {
            assert_eq!(range.len(), ((size.0 + 8) * size.1 * 4) as usize);
            over(&mut picture, range, size.0 + 8, 4, size);
        }
        let frame = render(shape, time, 0, size);
        assert!(difference(&picture, &frame) < 1.5, "{shape:?} {time:?}");
    }
}

#[test]
fn ranges_are_clear_above_and_solid_below() {
    let size = small(Shape::Wide);
    let layers = render_layers(Shape::Wide, Time::Dusk, size, 4);
    let near = layers.ranges.last().unwrap();
    let w = size.0 + 8;
    assert_eq!(near[3], 0, "top left is clear");
    let bottom = ((size.1 - 1) * w * 4 + 3) as usize;
    assert_eq!(near[bottom], 255, "the bottom is all hill");
}
