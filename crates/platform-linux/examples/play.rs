//! Plays a video or GIF on every display, to try it and to measure:
//! `cargo run --release -p platform-linux --example play -- <file> [volume]`

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::path::Path;
    use std::time::Duration;

    use engine::Fit;
    use platform_linux::gif::Gif;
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
    if engine::gif::is_gif(file) {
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
    loop {
        let changed = w.read()?;
        if let Some(video) = &mut video {
            if changed {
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
            if changed {
                let targets = on(&w);
                gif.set_targets(&mut w, targets)?;
            }
            if let Some(VideoEvent::Failed(why)) = gif.step(&mut w)? {
                return Err(why.into());
            }
        }
        let time = gif.as_ref().and_then(Gif::wait);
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
