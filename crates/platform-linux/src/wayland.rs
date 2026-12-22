//! The connection to the desktop, its displays, and one wallpaper surface on
//! each.

use std::collections::BTreeMap;
use std::fmt;
use std::io::Write;
use std::os::fd::{AsFd, BorrowedFd};

use engine::library::Fit;
use engine::{Display, fit::fit_rects};
use wayland_client::backend::WaylandError;
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_output, wl_region, wl_registry, wl_shm, wl_shm_pool,
    wl_subcompositor, wl_subsurface, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::wp::single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1;
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, Anchor, ZwlrLayerSurfaceV1},
};

use crate::heads::{self, Head};

/// Why the wallpaper cannot be shown.
#[derive(Debug)]
pub enum Problem {
    /// No Wayland desktop is running.
    NoDesktop,
    /// The desktop lacks something the wallpaper needs, as GNOME does.
    Missing(&'static str),
    /// The desktop ended or broke off.
    Lost(String),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Problem::NoDesktop => write!(f, "No Wayland desktop is running."),
            Problem::Missing(what) => {
                write!(
                    f,
                    "This desktop is not supported: it does not offer {what}."
                )
            }
            Problem::Lost(why) => write!(f, "The connection to the desktop was lost: {why}"),
        }
    }
}

impl std::error::Error for Problem {}

fn lost(why: impl fmt::Display) -> Problem {
    Problem::Lost(why.to_string())
}

/// A picture for a surface: a buffer and its size in pixels.
#[derive(Clone)]
pub struct Picture {
    pub buffer: wl_buffer::WlBuffer,
    pub size: (u32, u32),
    pub fit: Fit,
}

struct Output {
    output: wl_output::WlOutput,
    place: Option<zxdg_output_v1::ZxdgOutputV1>,
    head: Head,
}

/// The wallpaper on one display: black, with the picture on top of it.
struct Panel {
    base: wl_surface::WlSurface,
    layer: ZwlrLayerSurfaceV1,
    base_port: wp_viewport::WpViewport,
    picture: wl_surface::WlSurface,
    sub: wl_subsurface::WlSubsurface,
    port: wp_viewport::WpViewport,
    /// Known once the desktop has answered; nothing is shown before.
    size: Option<(u32, u32)>,
    shown: Option<Picture>,
}

impl Panel {
    /// Shows the whole panel again, after a new size or picture.
    fn lay_out(&self, black: &wl_buffer::WlBuffer) {
        let Some(size) = self.size else { return };
        self.base_port.set_destination(size.0 as i32, size.1 as i32);
        self.base.attach(Some(black), 0, 0);
        self.base.damage_buffer(0, 0, i32::MAX, i32::MAX);
        if let Some(p) = &self.shown {
            let (from, to) = fit_rects(p.fit, p.size, size);
            if from.right > from.left && to.right > to.left {
                self.port.set_source(
                    from.left.into(),
                    from.top.into(),
                    (from.right - from.left).into(),
                    (from.bottom - from.top).into(),
                );
                self.port
                    .set_destination(to.right - to.left, to.bottom - to.top);
                self.sub.set_position(to.left, to.top);
            }
            self.attach(p);
        } else {
            self.picture.attach(None, 0, 0);
            self.picture.commit();
        }
        // The position of the picture counts from this commit on.
        self.base.commit();
    }

    fn attach(&self, p: &Picture) {
        self.picture.attach(Some(&p.buffer), 0, 0);
        self.picture.damage_buffer(0, 0, i32::MAX, i32::MAX);
        self.picture.commit();
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.port.destroy();
        self.sub.destroy();
        self.picture.destroy();
        self.base_port.destroy();
        self.layer.destroy();
        self.base.destroy();
    }
}

#[derive(Default)]
struct State {
    compositor: Option<wl_compositor::WlCompositor>,
    subcompositor: Option<wl_subcompositor::WlSubcompositor>,
    shm: Option<wl_shm::WlShm>,
    /// Not on every desktop.
    plain: Option<WpSinglePixelBufferManagerV1>,
    viewporter: Option<wp_viewporter::WpViewporter>,
    layers: Option<ZwlrLayerShellV1>,
    places: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
    black: Option<wl_buffer::WlBuffer>,
    /// By the number the desktop gives each while it is connected.
    outputs: BTreeMap<u32, Output>,
    panels: BTreeMap<u32, Panel>,
    displays_changed: bool,
}

impl State {
    fn heads(&self) -> Vec<Head> {
        self.outputs.values().map(|o| o.head.clone()).collect()
    }

    /// The desktop's number of a display.
    fn number(&self, id: &str) -> Option<u32> {
        let heads = self.heads();
        let mut outputs = self.outputs.iter();
        let found = outputs.find(|(_, o)| heads::id(&o.head, &heads) == id);
        found.map(|(number, _)| *number)
    }
}

/// The connection. Everything on it happens on the thread that owns it.
pub struct Wayland {
    connection: Connection,
    queue: EventQueue<State>,
    state: State,
}

impl Wayland {
    pub fn connect() -> Result<Wayland, Problem> {
        let connection = Connection::connect_to_env().map_err(|_| Problem::NoDesktop)?;
        let mut queue = connection.new_event_queue::<State>();
        let handle = queue.handle();
        connection.display().get_registry(&handle, ());
        let mut state = State::default();
        queue.roundtrip(&mut state).map_err(lost)?;
        let needs = [
            (state.layers.is_some(), "layer-shell"),
            (state.compositor.is_some(), "wl_compositor"),
            (state.subcompositor.is_some(), "wl_subcompositor"),
            (state.viewporter.is_some(), "viewporter"),
            (state.places.is_some(), "xdg-output"),
            (state.shm.is_some(), "wl_shm"),
        ];
        if let Some((_, what)) = needs.iter().find(|(there, _)| !there) {
            return Err(Problem::Missing(what));
        }
        let mut wayland = Wayland {
            connection,
            queue,
            state,
        };
        wayland.state.black = Some(wayland.colour([0, 0, 0])?);
        // The displays answer to requests made while reading the first reply.
        wayland.settle()?;
        wayland.state.displays_changed = false;
        Ok(wayland)
    }

    /// Waits until the desktop has answered everything asked so far.
    pub fn settle(&mut self) -> Result<(), Problem> {
        self.queue.roundtrip(&mut self.state).map_err(lost)?;
        Ok(())
    }

    /// Readable when [`Wayland::read`] has something to do.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.connection.as_fd()
    }

    /// Handles what the desktop has sent, without waiting, and sends what is
    /// due. True when the displays have changed.
    pub fn read(&mut self) -> Result<bool, Problem> {
        self.queue.dispatch_pending(&mut self.state).map_err(lost)?;
        if let Some(guard) = self.connection.prepare_read() {
            match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(lost(e)),
            }
        }
        self.queue.dispatch_pending(&mut self.state).map_err(lost)?;
        self.flush()?;
        Ok(std::mem::take(&mut self.state.displays_changed))
    }

    fn flush(&self) -> Result<(), Problem> {
        match self.connection.flush() {
            // The desktop is slow to read; the rest goes with the next call.
            Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
            other => other.map_err(lost),
        }
    }

    pub fn displays(&self) -> Vec<Display> {
        heads::displays(&self.state.heads())
    }

    /// A picture of one plain colour, one pixel in size.
    pub fn colour(&self, [r, g, b]: [u8; 3]) -> Result<wl_buffer::WlBuffer, Problem> {
        if let Some(plain) = &self.state.plain {
            let part = |v: u8| u32::from(v) * (u32::MAX / 255);
            let handle = self.queue.handle();
            return Ok(plain.create_u32_rgba_buffer(
                part(r),
                part(g),
                part(b),
                u32::MAX,
                &handle,
                (),
            ));
        }
        self.pixels((1, 1), &[b, g, r, 255])
    }

    /// A picture from pixels: blue, green, red and an unused byte each.
    pub fn pixels(&self, size: (u32, u32), bgrx: &[u8]) -> Result<wl_buffer::WlBuffer, Problem> {
        let (w, h) = (size.0 as i32, size.1 as i32);
        let bytes = i32::try_from(bgrx.len()).map_err(lost)?;
        assert_eq!(u64::from(size.0) * u64::from(size.1) * 4, bgrx.len() as u64);
        let mut file = tempfile::tempfile().map_err(lost)?;
        file.write_all(bgrx).map_err(lost)?;
        let handle = self.queue.handle();
        let shm = self.state.shm.as_ref().expect("checked when connecting");
        let pool = shm.create_pool(file.as_fd(), bytes, &handle, ());
        let buffer = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Xrgb8888, &handle, ());
        pool.destroy();
        Ok(buffer)
    }

    /// Shows a picture on a display, black where it does not reach. False if
    /// there is no such display.
    pub fn show(&mut self, display: &str, picture: Picture) -> Result<bool, Problem> {
        let Some(number) = self.state.number(display) else {
            return Ok(false);
        };
        if !self.state.panels.contains_key(&number) {
            let panel = self.panel(number);
            self.state.panels.insert(number, panel);
        }
        let panel = self.state.panels.get_mut(&number).expect("just made");
        let same_place = panel
            .shown
            .as_ref()
            .is_some_and(|old| old.size == picture.size && old.fit == picture.fit);
        panel.shown = Some(picture);
        if same_place && panel.size.is_some() {
            panel.attach(panel.shown.as_ref().expect("just set"));
        } else if let Some(black) = &self.state.black {
            panel.lay_out(black);
        }
        self.flush()?;
        Ok(true)
    }

    /// Takes the wallpaper off a display, so the desktop's own background
    /// shows.
    pub fn hide(&mut self, display: &str) -> Result<(), Problem> {
        if let Some(number) = self.state.number(display) {
            self.state.panels.remove(&number);
        }
        self.flush()
    }

    fn panel(&self, number: u32) -> Panel {
        const CHECKED: &str = "checked when connecting";
        let handle = self.queue.handle();
        let s = &self.state;
        let compositor = s.compositor.as_ref().expect(CHECKED);
        let ports = s.viewporter.as_ref().expect(CHECKED);
        let base = compositor.create_surface(&handle, ());
        // Above the background another program may show, which can cover a
        // newer surface on its own layer, and below all windows.
        let layer = s.layers.as_ref().expect(CHECKED).get_layer_surface(
            &base,
            Some(&s.outputs[&number].output),
            Layer::Bottom,
            "moving-wallpaper".into(),
            &handle,
            number,
        );
        layer.set_anchor(Anchor::all());
        // Under the bars too.
        layer.set_exclusive_zone(-1);
        let picture = compositor.create_surface(&handle, ());
        let subs = s.subcompositor.as_ref().expect(CHECKED);
        let sub = subs.get_subsurface(&picture, &base, &handle, ());
        // Pictures come at their own pace.
        sub.set_desync();
        // Empty regions: the mouse goes through.
        let nowhere = compositor.create_region(&handle, ());
        base.set_input_region(Some(&nowhere));
        picture.set_input_region(Some(&nowhere));
        nowhere.destroy();
        // Asks for the size; the picture follows with the answer.
        base.commit();
        Panel {
            base_port: ports.get_viewport(&base, &handle, ()),
            port: ports.get_viewport(&picture, &handle, ()),
            base,
            layer,
            picture,
            sub,
            size: None,
            shown: None,
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        s: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => match interface.as_str() {
                "wl_compositor" if version >= 4 => {
                    s.compositor = Some(registry.bind(name, 4, q, ()));
                }
                "wl_subcompositor" => s.subcompositor = Some(registry.bind(name, 1, q, ())),
                "wl_shm" => s.shm = Some(registry.bind(name, 1, q, ())),
                "wp_single_pixel_buffer_manager_v1" => {
                    s.plain = Some(registry.bind(name, 1, q, ()));
                }
                "wp_viewporter" => s.viewporter = Some(registry.bind(name, 1, q, ())),
                "zwlr_layer_shell_v1" => {
                    s.layers = Some(registry.bind(name, version.min(4), q, ()));
                }
                "zxdg_output_manager_v1" => {
                    let places = registry.bind(name, version.min(3), q, ());
                    // Displays may have been listed before this.
                    for (number, o) in &mut s.outputs {
                        o.place = Some(manager_place(&places, &o.output, q, *number));
                    }
                    s.places = Some(places);
                }
                "wl_output" => {
                    let output: wl_output::WlOutput = registry.bind(name, version.min(4), q, name);
                    let places = s.places.as_ref();
                    s.outputs.insert(
                        name,
                        Output {
                            place: places.map(|p| manager_place(p, &output, q, name)),
                            output,
                            head: Head::default(),
                        },
                    );
                }
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name } => {
                s.panels.remove(&name);
                if let Some(gone) = s.outputs.remove(&name) {
                    if let Some(place) = gone.place {
                        place.destroy();
                    }
                    if gone.output.version() >= 3 {
                        gone.output.release();
                    }
                    s.displays_changed = true;
                }
            }
            _ => {}
        }
    }
}

fn manager_place(
    places: &zxdg_output_manager_v1::ZxdgOutputManagerV1,
    output: &wl_output::WlOutput,
    q: &QueueHandle<State>,
    number: u32,
) -> zxdg_output_v1::ZxdgOutputV1 {
    places.get_xdg_output(output, q, number)
}

impl Dispatch<wl_output::WlOutput, u32> for State {
    fn event(
        s: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        number: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = s.outputs.get_mut(number) else {
            return;
        };
        match event {
            wl_output::Event::Geometry {
                transform: WEnum::Value(t),
                ..
            } => {
                use wl_output::Transform as T;
                o.head.sideways = matches!(t, T::_90 | T::_270 | T::Flipped90 | T::Flipped270);
            }
            wl_output::Event::Mode {
                flags: WEnum::Value(flags),
                width,
                height,
                refresh,
            } if flags.contains(wl_output::Mode::Current) => {
                o.head.mode = (width, height);
                o.head.refresh = refresh;
            }
            wl_output::Event::Name { name } => o.head.name = name,
            wl_output::Event::Description { description } => o.head.description = description,
            wl_output::Event::Done => s.displays_changed = true,
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, u32> for State {
    fn event(
        s: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        number: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = s.outputs.get_mut(number) else {
            return;
        };
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => o.head.position = (x, y),
            zxdg_output_v1::Event::LogicalSize { width, height } => o.head.size = (width, height),
            // Older desktops say these only here.
            zxdg_output_v1::Event::Name { name } => o.head.name = name,
            zxdg_output_v1::Event::Description { description } => o.head.description = description,
            zxdg_output_v1::Event::Done => s.displays_changed = true,
            _ => {}
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, u32> for State {
    fn event(
        s: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        number: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                layer.ack_configure(serial);
                if let (Some(panel), Some(black)) = (s.panels.get_mut(number), &s.black) {
                    panel.size = Some((width, height));
                    panel.lay_out(black);
                }
            }
            // The display is gone, or the desktop wants the surface gone.
            zwlr_layer_surface_v1::Event::Closed => {
                s.panels.remove(number);
            }
            _ => {}
        }
    }
}

delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: ignore wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_region::WlRegion);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_subcompositor::WlSubcompositor);
delegate_noop!(State: ignore wl_subsurface::WlSubsurface);
delegate_noop!(State: ignore wl_surface::WlSurface);
delegate_noop!(State: ignore WpSinglePixelBufferManagerV1);
delegate_noop!(State: ignore wp_viewport::WpViewport);
delegate_noop!(State: ignore wp_viewporter::WpViewporter);
delegate_noop!(State: ignore zxdg_output_manager_v1::ZxdgOutputManagerV1);
delegate_noop!(State: ignore ZwlrLayerShellV1);
