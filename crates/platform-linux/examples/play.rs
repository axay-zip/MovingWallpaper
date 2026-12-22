//! Plays a video, GIF or scene on every display, to try it and to measure:
//! `cargo run --release -p platform-linux --example play -- <what> [volume]`
//! where <what> is a file, `clock`, `plain`, `calendar` or `pond`

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::path::Path;
    use std::time::Duration;

    use engine::Fit;
    use engine::scene::show::SceneSetup;
    use engine::scene::{Backdrop, CalendarOptions, ClockOptions, PondOptions, Scene};
    use platform_linux::gif::Gif;
    use platform_linux::heads::pixels;
    use platform_linux::scene::ScenePlayer;
    use platform_linux::video::{Video, VideoOptions};
    use platform_linux::waker::Waker;
    use platform_linux::wayland::Wayland;
    use platform_linux::{Targets, VideoEvent};
    use rustix::event::{PollFd, PollFlags, Timespec, poll};

    let mut arguments = std::env::args().skip(1);
    let file = arguments.next().ok_or("which file?")?;
    let volume = arguments.next().map_or(Ok(0.0), |v| v.parse())?;
    let file = Path::new(&file);

    let mut w = Wayland::connect()?;
    let on = |w: &Wayland| Targets {
        displays: w.displays().into_iter().map(|d| d.id).collect(),
        span: None,
    };
    let waker = Waker::new()?;
    let (mut video, mut gif) = (None, None);
    let scene = match file.to_str() {
        Some("clock") => Some(Scene::Clock(ClockOptions::default())),
        Some("plain") => Some(Scene::Clock(ClockOptions {
            backdrop: Backdrop::Colour { color: 0x0020_3040 },
            seconds: true,
            ..ClockOptions::default()
        })),
        Some("calendar") => Some(Scene::Calendar(CalendarOptions::default())),
        Some("pond") => Some(Scene::Pond(PondOptions::default())),
        _ => None,
    };
    let mut player = None;
    if let Some(scene) = scene {
        let first = w.displays().into_iter().next().ok_or("no display")?;
        let setup = SceneSetup {
            scene,
            size: pixels(&first),
            area: first.area,
            work: first.area,
            dark: true,
            reduced_motion: false,
            bare: false,
        };
        let targets = on(&w);
        player = Some(ScenePlayer::start(&mut w, setup, targets)?);
    } else if engine::gif::is_gif(file) {
        let targets = on(&w);
        gif = Some(Gif::start(&mut w, file, targets, (Fit::Fill, 1.0), 0)?);
    } else {
        let options = VideoOptions {
            speed: 1.0,
            fit: Fit::Fill,
            volume,
            max_fps: None,
        };
        video = Some(Video::start(file, on(&w), options, 0, waker.clone())?);
    }
    let mut changed = false;
    loop {
        let changed_now = std::mem::take(&mut changed);
        if let Some(video) = &mut video {
            if changed_now {
                let targets = on(&w);
                video.set_targets(&mut w, targets)?;
            }
            for event in video.look(&mut w)? {
                match event {
                    VideoEvent::FirstFrame => println!("playing"),
                    VideoEvent::Failed(why) => return Err(why.into()),
                }
            }
        }
        if let Some(gif) = &mut gif {
            if changed_now {
                let targets = on(&w);
                gif.set_targets(&mut w, targets)?;
            }
            if let Some(VideoEvent::Failed(why)) = gif.step(&mut w)? {
                return Err(why.into());
            }
        }
        if let (Some(player), true) = (&mut player, changed_now) {
            let targets = on(&w);
            player.set_targets(&mut w, targets)?;
        }
        if let Some(player) = &mut player
            && let Some(VideoEvent::Failed(why)) = player.step(&mut w)?
        {
            return Err(why.into());
        }
        // Drawing can take in news, so this comes last.
        changed |= w.read()?;
        if changed {
            continue;
        }
        let scene_wait = player.as_ref().and_then(ScenePlayer::wait);
        let time = gif.as_ref().and_then(Gif::wait).or(scene_wait);
        let time = time.map(|t: Duration| Timespec {
            tv_sec: t.as_secs() as i64,
            tv_nsec: t.subsec_nanos().into(),
        });
        let mut fds = [
            PollFd::from_borrowed_fd(w.fd(), PollFlags::IN),
            PollFd::from_borrowed_fd(waker.fd(), PollFlags::IN),
        ];
        poll(&mut fds, time.as_ref())?;
        if fds[1].revents().contains(PollFlags::IN) {
            waker.clear();
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    println!("This example needs Linux.");
}
