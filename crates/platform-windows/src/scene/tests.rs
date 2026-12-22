use super::*;
use crate::render::new_device;
use engine::scene::{Backdrop, ClockOptions, Scene};
use windows::Win32::Graphics::Direct3D11::D3D11_CREATE_DEVICE_BGRA_SUPPORT;

const AREA: Area = Area {
    left: 0,
    top: 0,
    right: 480,
    bottom: 270,
};

fn source(scene: Scene) -> SceneSource<RealWorld> {
    let device = new_device(D3D11_CREATE_DEVICE_BGRA_SUPPORT).unwrap();
    let setup = SceneSetup {
        scene,
        size: (480, 270),
        area: AREA,
        work: AREA,
        dark: true,
        reduced_motion: false,
        bare: false,
    };
    SceneSource::new(&device, setup, RealWorld::default()).unwrap()
}

#[test]
fn each_new_picture_leaves_the_one_before_alone() {
    let mut s = source(Scene::all()[2]);
    let a = s.next().unwrap().unwrap();
    let b = s.next().unwrap().unwrap();
    assert!(!a.repeat && !b.repeat);
    // The one before may still be on its way to the screen.
    assert_ne!(a.texture, b.texture);
    assert!(b.time > a.time);
}

#[test]
fn an_unchanged_picture_is_marked_as_a_repeat() {
    let mut s = source(Scene::Clock(ClockOptions {
        backdrop: Backdrop::Colour { color: 0x204060 },
        ..ClockOptions::default()
    }));
    let a = s.next().unwrap().unwrap();
    let repeat = (0..3)
        .map(|_| s.next().unwrap().unwrap())
        .find(|f| f.repeat);
    let repeat = repeat.expect("the minute changes at most once");
    assert!(!a.repeat);
    assert!(repeat.time > a.time);
}
