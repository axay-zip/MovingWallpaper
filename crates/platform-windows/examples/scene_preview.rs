//! Draws each scene once at 1280 x 720 and writes the raw BGRA pixels to
//! `<out>/<name>.bgra`, to look at while developing. Not run by tests.
//!
//! `cargo run -p platform-windows --example scene_preview -- <out folder>`

use std::path::PathBuf;

use engine::pause::Area;
use engine::scene::Place;
use engine::scene::calendar;
use engine::scene::clock::{LocalTime, hands};
use engine::scene::layout::place;
use platform_windows::scene::draw::{Backdrop, Content, Painter, Picture};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

const SIZE: (u32, u32) = (1280, 720);

fn texture(
    device: &ID3D11Device,
    bind: D3D11_BIND_FLAG,
    usage: D3D11_USAGE,
    cpu: u32,
) -> ID3D11Texture2D {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: SIZE.0,
        Height: SIZE.1,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: usage,
        BindFlags: bind.0 as u32,
        CPUAccessFlags: cpu,
        MiscFlags: 0,
    };
    let mut t = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut t)) }.unwrap();
    t.unwrap()
}

fn main() {
    let out = PathBuf::from(std::env::args().nth(1).expect("an output folder"));
    std::fs::create_dir_all(&out).unwrap();
    let (mut device, mut context) = (None, None);
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .unwrap();
    }
    let (device, context): (ID3D11Device, ID3D11DeviceContext) =
        (device.unwrap(), context.unwrap());
    let target = texture(&device, D3D11_BIND_RENDER_TARGET, D3D11_USAGE_DEFAULT, 0);
    let staging = texture(
        &device,
        D3D11_BIND_FLAG(0),
        D3D11_USAGE_STAGING,
        D3D11_CPU_ACCESS_READ.0 as u32,
    );
    let mut painter = Painter::new(&device).unwrap();

    let area = Area {
        left: 0,
        top: 0,
        right: 1280,
        bottom: 720,
    };
    let work = Area {
        bottom: 690,
        ..area
    };
    let now = LocalTime {
        year: 2026,
        month: 12,
        day: 22,
        weekday: 1,
        hour: 21,
        minute: 47,
        second: 12,
        millis: 0,
    };
    let month = calendar::month(&now, 0);
    let labels = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].map(String::from);

    let pictures: Vec<(&str, Picture)> = vec![
        (
            "digital-dusk",
            Picture {
                dark: true,
                backdrop: Backdrop::Hills { offset: (0.0, 0.0) },
                content: Content::Digital {
                    place: place(work, area, Place::Centre, 0.3, 2.2),
                    time: "21:47",
                    date: Some("Tuesday 22 December"),
                },
                light: None,
            },
        ),
        (
            "analogue-dawn",
            Picture {
                dark: false,
                backdrop: Backdrop::Hills { offset: (0.0, 0.0) },
                content: Content::Analogue {
                    place: place(work, area, Place::TopRight, 0.4, 1.0),
                    hands: hands(&now, true),
                    date: Some("22 Dec"),
                },
                light: None,
            },
        ),
        (
            "calendar-colour",
            Picture {
                dark: true,
                backdrop: Backdrop::Colour(0x1E2649),
                content: Content::Calendar {
                    place: place(work, area, Place::Centre, 0.55, 1.15),
                    title: "December 2026",
                    labels: &labels,
                    month: &month,
                    week_numbers: true,
                },
                light: None,
            },
        ),
        (
            "hills-mouse",
            Picture {
                dark: true,
                backdrop: Backdrop::Hills {
                    offset: (0.8, -0.3),
                },
                content: Content::Nothing,
                light: Some((900.0, 300.0)),
            },
        ),
    ];

    for (name, picture) in pictures {
        painter.draw(&target, &picture).unwrap();
        unsafe {
            context.CopyResource(&staging, &target);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))
                .unwrap();
            let mut bytes = Vec::with_capacity((SIZE.0 * SIZE.1 * 4) as usize);
            for y in 0..SIZE.1 {
                let row = std::slice::from_raw_parts(
                    (map.pData as *const u8).add((y * map.RowPitch) as usize),
                    (SIZE.0 * 4) as usize,
                );
                bytes.extend_from_slice(row);
            }
            context.Unmap(&staging, 0);
            std::fs::write(out.join(format!("{name}.bgra")), bytes).unwrap();
        }
        println!("{name}");
    }
}
