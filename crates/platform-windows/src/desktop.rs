//! Puts one window per display behind the desktop icons.
//!
//! Windows has no official API for this. Explorer keeps the icons in a
//! `SHELLDLL_DefView` window, and creates a `WorkerW` window behind it when
//! asked with an undocumented message. Where those windows sit depends on the
//! Windows build, so the layout is read first and unfamiliar ones are refused.

use std::fmt;
use std::marker::PhantomData;
use std::time::Duration;

use engine::Display;
use engine::pause::Area;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::MapWindowPoints;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Error, PCWSTR, Result, w};

/// A window handle value. Plain data, so layout tests need no real windows.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Win(isize);

impl Win {
    fn hwnd(self) -> HWND {
        HWND(self.0 as *mut _)
    }

    fn exists(self) -> bool {
        unsafe { IsWindow(Some(self.hwnd())) }.as_bool()
    }

    fn is_child_of(self, parent: Win) -> bool {
        self.exists() && Win::from(unsafe { GetAncestor(self.hwnd(), GA_PARENT) }) == parent
    }
}

impl From<HWND> for Win {
    fn from(h: HWND) -> Self {
        Win(h.0 as isize)
    }
}

/// Where Explorer currently keeps its desktop windows.
#[derive(Clone, PartialEq, Debug)]
struct Layout {
    progman: Win,
    /// Newer Windows 11 builds draw the desktop without a redirection bitmap.
    raised: bool,
    /// The window that holds the icons.
    def_view_parent: Option<Win>,
    def_view: Option<Win>,
    /// The next top-level `WorkerW` after `def_view_parent`.
    worker_after_parent: Option<Win>,
    /// Shows the normal wallpaper on raised desktops. Only used in messages.
    worker_in_progman: Option<Win>,
}

/// Where the wallpaper windows belong.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Target {
    /// Layered children of Progman, directly under the icons.
    Raised { parent: Win, below: Win },
    /// Plain children of a `WorkerW`.
    Child { parent: Win },
}

impl Target {
    fn parent(self) -> Win {
        match self {
            Target::Raised { parent, .. } | Target::Child { parent } => parent,
        }
    }
}

/// Chooses a safe place for the wallpaper, or `None` for an unfamiliar layout.
fn choose_target(l: &Layout) -> Option<Target> {
    let (icons_in, icons) = (l.def_view_parent?, l.def_view?);
    if icons_in == l.progman {
        // Without the raised style, a child of Progman could hide the icons.
        return l.raised.then_some(Target::Raised {
            parent: l.progman,
            below: icons,
        });
    }
    l.worker_after_parent.map(|parent| Target::Child { parent })
}

/// Finds the next window of `class` under `parent` (top level when `None`).
fn find(parent: Option<Win>, after: Option<Win>, class: PCWSTR) -> Option<Win> {
    unsafe {
        FindWindowExW(
            parent.map(Win::hwnd),
            after.map(Win::hwnd),
            class,
            PCWSTR::null(),
        )
        .ok()
        .map(Win::from)
    }
}

fn read_layout() -> Result<Layout> {
    let progman = Win::from(unsafe { FindWindowW(w!("Progman"), PCWSTR::null())? });
    let style = unsafe { GetWindowLongPtrW(progman.hwnd(), GWL_EXSTYLE) } as u32;

    // The icons are in Progman itself or in one of the top-level WorkerW windows.
    let icons_in = |parent: Win| find(Some(parent), None, w!("SHELLDLL_DefView"));
    let mut holder = icons_in(progman).map(|view| (progman, view));
    let mut worker = None;
    while holder.is_none() {
        worker = find(None, worker, w!("WorkerW"));
        let Some(candidate) = worker else { break };
        holder = icons_in(candidate).map(|view| (candidate, view));
    }

    Ok(Layout {
        progman,
        raised: style & WS_EX_NOREDIRECTIONBITMAP.0 != 0,
        def_view_parent: holder.map(|h| h.0),
        def_view: holder.map(|h| h.1),
        worker_after_parent: holder.and_then(|h| find(None, Some(h.0), w!("WorkerW"))),
        worker_in_progman: find(Some(progman), None, w!("WorkerW")),
    })
}

/// Asks Explorer to create the layer behind the icons. Harmless if it exists.
fn request_layer(progman: Win) -> Result<()> {
    let sent = unsafe {
        SendMessageTimeoutW(
            progman.hwnd(),
            0x052C,
            WPARAM(0xD),
            LPARAM(1),
            SMTO_NORMAL,
            1000,
            None,
        )
    };
    if sent.0 == 0 {
        Err(Error::from_thread())
    } else {
        Ok(())
    }
}

/// Why the wallpaper cannot go behind the icons right now.
#[derive(Debug, Clone, PartialEq)]
pub enum AttachError {
    /// Explorer arranges its windows in a way this program does not know.
    /// The text describes the arrangement.
    UnknownLayout(String),
    /// Windows refused a call, or Explorer is not running.
    System(String),
}

impl fmt::Display for AttachError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::UnknownLayout(found) => write!(f, "unknown desktop layout: {found}"),
            Self::System(why) => write!(f, "cannot reach the desktop: {why}"),
        }
    }
}

impl std::error::Error for AttachError {}

/// The wallpaper window of one display.
#[derive(Debug, Clone, PartialEq)]
pub struct Surface {
    /// `Display::id`
    pub display: String,
    pub hwnd: isize,
}

impl Surface {
    pub(crate) fn window(&self) -> HWND {
        Win(self.hwnd).hwnd()
    }

    /// Whether this is still one of our windows. Windows uses the numbers of
    /// vanished windows again, also for those of other programs.
    pub(crate) fn exists(&self) -> bool {
        // Longer than our name, so that a longer one does not look the same.
        let mut name = [0; 32];
        let mut process = 0;
        unsafe {
            GetWindowThreadProcessId(self.window(), Some(&mut process));
            if process != GetCurrentProcessId() {
                return false;
            }
            let length = GetClassNameW(self.window(), &mut name) as usize;
            name[..length] == *SURFACE_CLASS.as_wide()
        }
    }

    /// The part of the screen it covers now. `None` if the window is gone.
    pub(crate) fn area(&self) -> Option<Area> {
        area_on_screen(Win(self.hwnd)).filter(|_| self.exists())
    }
}

/// A surface, and the part of the screen it has to cover.
#[derive(Debug)]
struct Placed {
    surface: Surface,
    area: Area,
}

/// The place behind the icons, and the windows in it. Dropping it removes them.
///
/// Only the thread that made a window can destroy it, so this type stays on
/// one thread. That thread must run a message loop.
#[derive(Debug)]
pub struct DesktopLayer {
    target: Target,
    placed: Vec<Placed>,
    one_thread: PhantomData<*const ()>,
}

impl DesktopLayer {
    fn at(target: Target) -> Self {
        Self {
            target,
            placed: Vec::new(),
            one_thread: PhantomData,
        }
    }

    /// Finds the place behind the icons. Creates no windows yet.
    ///
    /// The program must embed `app.manifest` from this crate. Without it,
    /// Windows refuses the windows of raised desktops and `sync` fails.
    ///
    /// Makes a single try. Explorer may still be starting, so after an error
    /// use `AttachRetry` to decide when to call this again.
    pub fn attach() -> std::result::Result<Self, AttachError> {
        let system = |e: Error| AttachError::System(e.message());
        request_layer(read_layout().map_err(system)?.progman).map_err(system)?;
        // Explorer has created the layer by the time it answers.
        let layout = read_layout().map_err(system)?;
        choose_target(&layout).map(Self::at).ok_or_else(|| {
            AttachError::UnknownLayout(format!(
                "icons found: {}, icons in Progman: {}, raised: {}, WorkerW after icons: {}, \
                 WorkerW in Progman: {}",
                layout.def_view.is_some(),
                layout.def_view_parent == Some(layout.progman),
                layout.raised,
                layout.worker_after_parent.is_some(),
                layout.worker_in_progman.is_some(),
            ))
        })
    }

    /// False once Explorer has replaced its windows. Then drop this and attach
    /// again: the surfaces are gone or in the wrong place.
    pub fn is_alive(&self) -> bool {
        match self.target {
            Target::Raised { parent, below } => parent.exists() && below.is_child_of(parent),
            Target::Child { parent } => parent.exists(),
        }
    }

    /// Makes the windows match the displays, and returns them in that order.
    ///
    /// A display that only moved or changed size keeps its window. Windows of
    /// displays that are gone are destroyed, so stop drawing to any surface
    /// that is not returned. New windows are hidden; show them after the first
    /// frame, or they flash black.
    ///
    /// Call this on `WM_DISPLAYCHANGE` and `WM_DPICHANGED`. Windows sends those
    /// only to top-level windows, so the surfaces do not see them. After an
    /// error, check `is_alive`; if it is true, calling this again is safe.
    ///
    /// Explorer may move its own windows after this, and takes the surfaces
    /// along. So for a few seconds after a display change, check `needs_sync`
    /// several times a second and call this again when it is true.
    pub fn sync(&mut self, d: &[Display]) -> Result<Vec<Surface>> {
        if !self.is_alive() {
            let gone = "Explorer has replaced its desktop windows";
            return Err(Error::new(ERROR_INVALID_WINDOW_HANDLE.to_hresult(), gone));
        }
        let parent = self.target.parent();
        self.placed
            .retain(|p| Win(p.surface.hwnd).is_child_of(parent));
        let mut current = Vec::with_capacity(d.len());
        for display in d {
            let known = self
                .placed
                .iter()
                .position(|p| p.surface.display == display.id);
            let index = match known {
                Some(index) => index,
                None => {
                    let surface = Surface {
                        display: display.id.clone(),
                        hwnd: create_window(self.target)?.0,
                    };
                    // Recorded before anything else can fail, so it never leaks.
                    self.placed.push(Placed {
                        surface,
                        area: display.area,
                    });
                    self.placed.len() - 1
                }
            };
            let placed = &mut self.placed[index];
            placed.area = display.area;
            place(Win(placed.surface.hwnd), self.target, placed.area)?;
            current.push(placed.surface.clone());
        }
        self.placed.retain(|p| {
            let keep = current.contains(&p.surface);
            if !keep {
                destroy(&p.surface);
            }
            keep
        });
        Ok(current)
    }

    /// True if a surface is not where the last `sync` put it, or is gone.
    /// Cheap enough to call from a timer.
    pub fn needs_sync(&self) -> bool {
        self.placed
            .iter()
            .any(|p| area_on_screen(Win(p.surface.hwnd)) != Some(p.area))
    }
}

impl Drop for DesktopLayer {
    fn drop(&mut self) {
        self.placed.iter().for_each(|p| destroy(&p.surface));
    }
}

fn destroy(surface: &Surface) {
    // Fails only if the window is already gone, for example with Explorer.
    let _ = unsafe { DestroyWindow(Win(surface.hwnd).hwnd()) };
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        // The video covers everything, so there is no background to paint.
        WM_ERASEBKGND => LRESULT(1),
        _ => unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
}

/// The window class of all surfaces. Public for programs that bring their own
/// hidden windows for measuring.
#[doc(hidden)]
pub const SURFACE_CLASS: PCWSTR = w!("WallpaperSurface");

/// Makes the class known, and returns the module it belongs to.
pub(crate) fn register_surface_class() -> Result<HINSTANCE> {
    let module = unsafe { GetModuleHandleW(None)? }.into();
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: module,
        lpszClassName: SURFACE_CLASS,
        ..Default::default()
    };
    // Registering twice fails harmlessly; CreateWindowExW reports real problems.
    unsafe { RegisterClassW(&class) };
    Ok(module)
}

/// Creates an empty, hidden window that never takes focus or mouse input.
fn create_window(target: Target) -> Result<Win> {
    let quiet = WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
    let ex = match target {
        Target::Raised { .. } => quiet | WS_EX_LAYERED,
        Target::Child { .. } => quiet,
    };
    unsafe {
        let module = register_surface_class()?;
        let hwnd = CreateWindowExW(
            ex,
            SURFACE_CLASS,
            None,
            WS_CHILD | WS_DISABLED,
            0,
            0,
            0,
            0,
            Some(target.parent().hwnd()),
            None,
            Some(module),
            None,
        )?;
        if let Target::Raised { .. } = target
            && let Err(e) = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)
        {
            let _ = DestroyWindow(hwnd);
            return Err(e);
        }
        Ok(hwnd.into())
    }
}

/// `None` if the window is gone.
fn area_on_screen(window: Win) -> Option<Area> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(window.hwnd(), &mut r) }.ok()?;
    Some(Area {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    })
}

/// Moves a surface over `area` of the screen, and under the icons.
fn place(surface: Win, target: Target, area: Area) -> Result<()> {
    // Children are positioned inside their parent, which starts at the top left
    // of all displays rather than at the primary one. Converting both corners at
    // once also works where right-to-left languages mirror the parent.
    let mut corners = [
        POINT {
            x: area.left,
            y: area.top,
        },
        POINT {
            x: area.right,
            y: area.bottom,
        },
    ];
    let (below, order) = match target {
        // "Insert after" means directly beneath the icons.
        Target::Raised { below, .. } => (Some(below.hwnd()), SET_WINDOW_POS_FLAGS(0)),
        Target::Child { .. } => (None, SWP_NOZORDER),
    };
    unsafe {
        // Returns 0 both for a failure and for a parent that starts at 0,0.
        SetLastError(ERROR_SUCCESS);
        if MapWindowPoints(None, Some(target.parent().hwnd()), &mut corners) == 0
            && GetLastError() != ERROR_SUCCESS
        {
            return Err(Error::from_thread());
        }
        let [from, to] = corners;
        let (width, height) = (to.x - from.x, to.y - from.y);
        let flags = order | SWP_NOACTIVATE;
        SetWindowPos(surface.hwnd(), below, from.x, from.y, width, height, flags)
    }
}

/// When to attach again after Explorer restarted. Start a new one for each
/// restart, and wait `next_wait` with a timer before each `attach`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AttachRetry {
    tried: usize,
}

impl AttachRetry {
    /// The wait before the next try, or `None` when it is time to give up and
    /// report the last error.
    pub fn next_wait(&mut self) -> Option<Duration> {
        let seconds = [1, 2, 4, 8].get(self.tried)?;
        self.tried += 1;
        Some(Duration::from_secs(*seconds))
    }
}

/// The message Explorer sends to all top-level windows when it has started.
/// Message-only windows do not get it.
///
/// It can also come without a restart, for example after a scale change, so
/// check `DesktopLayer::is_alive` before attaching again.
pub fn taskbar_created_message() -> Result<u32> {
    match unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) } {
        0 => Err(Error::from_thread()),
        id => Ok(id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enable_dpi_awareness;

    fn layout() -> Layout {
        Layout {
            progman: Win(1),
            raised: false,
            def_view_parent: None,
            def_view: None,
            worker_after_parent: None,
            worker_in_progman: None,
        }
    }

    #[test]
    fn raised_goes_under_icons() {
        let l = Layout {
            raised: true,
            def_view_parent: Some(Win(1)),
            def_view: Some(Win(2)),
            worker_in_progman: Some(Win(3)),
            ..layout()
        };
        assert_eq!(
            choose_target(&l),
            Some(Target::Raised {
                parent: Win(1),
                below: Win(2)
            })
        );
    }

    #[test]
    fn classic_uses_worker_after_icons() {
        let l = Layout {
            def_view_parent: Some(Win(4)),
            def_view: Some(Win(2)),
            worker_after_parent: Some(Win(5)),
            ..layout()
        };
        assert_eq!(choose_target(&l), Some(Target::Child { parent: Win(5) }));
    }

    #[test]
    fn worker_only_in_progman_is_refused() {
        let l = Layout {
            def_view_parent: Some(Win(4)),
            def_view: Some(Win(2)),
            worker_in_progman: Some(Win(3)),
            ..layout()
        };
        assert_eq!(choose_target(&l), None);
    }

    #[test]
    fn unknown_layout_is_refused() {
        assert_eq!(choose_target(&layout()), None);
    }

    #[test]
    fn icons_in_progman_without_raised_is_refused() {
        let l = Layout {
            def_view_parent: Some(Win(1)),
            def_view: Some(Win(2)),
            ..layout()
        };
        assert_eq!(choose_target(&l), None);
    }

    #[test]
    fn retries_wait_longer_and_then_give_up() {
        let mut retry = AttachRetry::default();
        for seconds in [1, 2, 4, 8] {
            assert_eq!(retry.next_wait(), Some(Duration::from_secs(seconds)));
        }
        assert_eq!(retry.next_wait(), None);
        assert_eq!(retry.next_wait(), None);
    }

    #[test]
    fn taskbar_message_is_a_registered_one() {
        let id = taskbar_created_message().unwrap();
        // Windows hands out registered messages from this range.
        assert!((0xC000..=0xFFFF).contains(&id), "{id:#x}");
        assert_eq!(taskbar_created_message().unwrap(), id);
    }

    /// Hidden stand-ins for Explorer's windows, so these tests neither touch
    /// the real desktop nor depend on the connected displays.
    struct FakeDesktop {
        parent: Win,
        icons: Win,
        background: Win,
    }

    impl FakeDesktop {
        fn new() -> Self {
            enable_dpi_awareness().unwrap();
            let window = |style, parent: Option<Win>, x, y| unsafe {
                let parent = parent.map(Win::hwnd);
                let class = w!("STATIC");
                let ex = WS_EX_NOACTIVATE;
                CreateWindowExW(
                    ex, class, None, style, x, y, 6000, 3000, parent, None, None, None,
                )
                .map(Win::from)
                .unwrap()
            };
            // Like the real one, it can start left of and above the primary display.
            let parent = window(WS_POPUP, None, -1920, -300);
            let background = window(WS_CHILD, Some(parent), 0, 0);
            let icons = window(WS_CHILD, Some(parent), 0, 0);
            bring_to_front(icons);
            Self {
                parent,
                icons,
                background,
            }
        }

        fn raised(&self) -> DesktopLayer {
            DesktopLayer::at(Target::Raised {
                parent: self.parent,
                below: self.icons,
            })
        }

        fn child(&self) -> DesktopLayer {
            DesktopLayer::at(Target::Child {
                parent: self.parent,
            })
        }

        /// The children from front to back.
        fn children(&self) -> Vec<isize> {
            let mut list = Vec::new();
            let mut next = unsafe { GetWindow(self.parent.hwnd(), GW_CHILD) };
            while let Ok(hwnd) = next {
                list.push(Win::from(hwnd).0);
                next = unsafe { GetWindow(hwnd, GW_HWNDNEXT) };
            }
            list
        }
    }

    impl Drop for FakeDesktop {
        fn drop(&mut self) {
            let _ = unsafe { DestroyWindow(self.parent.hwnd()) };
        }
    }

    fn bring_to_front(window: Win) {
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        unsafe { SetWindowPos(window.hwnd(), Some(HWND_TOP), 0, 0, 0, 0, flags) }.unwrap();
    }

    fn display(id: &str, left: i32, top: i32, width: i32, height: i32) -> Display {
        let area = Area {
            left,
            top,
            right: left + width,
            bottom: top + height,
        };
        Display {
            id: id.into(),
            name: id.into(),
            area,
            work_area: area,
            refresh: 60,
            scale: 1.0,
            primary: left == 0 && top == 0,
        }
    }

    fn pair() -> Vec<Display> {
        vec![
            display("a", 0, 0, 2560, 1440),
            display("b", -1920, -300, 1920, 1080),
        ]
    }

    #[test]
    fn only_our_own_surface_windows_count() {
        let desktop = FakeDesktop::new();
        let mut layer = desktop.child();
        let mut surface = layer.sync(&pair()[..1]).unwrap().remove(0);
        assert_eq!(surface.area(), Some(pair()[0].area));
        // One of this program, but not a surface.
        surface.hwnd = desktop.icons.0;
        assert_eq!(surface.area(), None);
        // One of another program. It is only looked at.
        surface.hwnd = unsafe { GetShellWindow() }.0 as isize;
        assert_eq!(surface.area(), None);
        surface.hwnd = 0;
        assert_eq!(surface.area(), None);
    }

    #[test]
    fn surfaces_cover_their_displays() {
        let desktop = FakeDesktop::new();
        for mut layer in [desktop.raised(), desktop.child()] {
            let surfaces = layer.sync(&pair()).unwrap();
            assert_eq!(surfaces.len(), 2);
            for (surface, display) in surfaces.iter().zip(pair()) {
                assert_eq!(surface.display, display.id);
                assert!(Win(surface.hwnd).is_child_of(desktop.parent));
                assert_eq!(area_on_screen(Win(surface.hwnd)), Some(display.area));
            }
        }
    }

    #[test]
    fn surfaces_are_hidden_and_take_no_input() {
        let desktop = FakeDesktop::new();
        for (mut layer, layered) in [(desktop.raised(), true), (desktop.child(), false)] {
            for surface in layer.sync(&pair()).unwrap() {
                let hwnd = Win(surface.hwnd).hwnd();
                let style = WINDOW_STYLE(unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32);
                let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
                let ex = WINDOW_EX_STYLE(ex);
                assert!(!style.contains(WS_VISIBLE));
                assert!(style.contains(WS_CHILD | WS_DISABLED));
                assert!(ex.contains(WS_EX_NOACTIVATE | WS_EX_TRANSPARENT));
                assert_eq!(ex.contains(WS_EX_LAYERED), layered);
                // 1 means "already done", so Windows paints no background.
                let erased = unsafe { SendMessageW(hwnd, WM_ERASEBKGND, None, None) };
                assert_eq!(erased.0, 1);
            }
        }
    }

    #[test]
    fn moved_display_keeps_its_window() {
        let desktop = FakeDesktop::new();
        let mut layer = desktop.raised();
        let before = layer.sync(&pair()).unwrap();
        let rotated = [
            display("b", -1080, -200, 1080, 1920),
            display("a", 0, 0, 3840, 2160),
        ];
        let after = layer.sync(&rotated).unwrap();
        assert_eq!(after, [before[1].clone(), before[0].clone()]);
        assert_eq!(area_on_screen(Win(after[0].hwnd)), Some(rotated[0].area));
        assert_eq!(area_on_screen(Win(after[1].hwnd)), Some(rotated[1].area));
    }

    #[test]
    fn removed_display_loses_its_window() {
        let desktop = FakeDesktop::new();
        let mut layer = desktop.raised();
        let before = layer.sync(&pair()).unwrap();
        let after = layer.sync(&pair()[..1]).unwrap();
        assert_eq!(after, before[..1]);
        assert!(Win(before[0].hwnd).exists());
        assert!(!Win(before[1].hwnd).exists());
        // Coming back gives a working window again.
        let again = layer.sync(&pair()).unwrap();
        assert_eq!(again[0], before[0]);
        assert_eq!(area_on_screen(Win(again[1].hwnd)), Some(pair()[1].area));
    }

    #[test]
    fn lost_window_is_made_again() {
        let desktop = FakeDesktop::new();
        let mut layer = desktop.raised();
        let before = layer.sync(&pair()).unwrap();
        unsafe { DestroyWindow(Win(before[0].hwnd).hwnd()) }.unwrap();
        let after = layer.sync(&pair()).unwrap();
        assert!(Win(after[0].hwnd).is_child_of(desktop.parent));
        assert_eq!(after[1], before[1]);
    }

    #[test]
    fn raised_surfaces_stay_between_icons_and_background() {
        let desktop = FakeDesktop::new();
        let mut layer = desktop.raised();
        let surfaces = layer.sync(&pair()).unwrap();
        let check_order = || {
            let children = desktop.children();
            assert_eq!(children.len(), 4);
            assert_eq!(children[0], desktop.icons.0);
            assert_eq!(children[3], desktop.background.0);
        };
        check_order();
        // If something else moves one to the front, the next sync puts it back.
        bring_to_front(Win(surfaces[0].hwnd));
        assert_eq!(desktop.children()[0], surfaces[0].hwnd);
        layer.sync(&pair()).unwrap();
        check_order();
    }

    #[test]
    fn sync_fails_cleanly_after_the_parent_is_gone() {
        let desktop = FakeDesktop::new();
        let mut layers = [desktop.raised(), desktop.child()];
        for layer in &mut layers {
            layer.sync(&pair()).unwrap();
            assert!(layer.is_alive());
        }
        drop(desktop);
        for layer in &mut layers {
            assert!(!layer.is_alive());
            assert!(layer.sync(&pair()).is_err());
            assert!(!layer.is_alive());
        }
    }

    #[test]
    fn replaced_icons_window_means_not_alive() {
        let desktop = FakeDesktop::new();
        let mut layer = desktop.raised();
        let surfaces = layer.sync(&pair()).unwrap();
        assert!(layer.is_alive());
        unsafe { DestroyWindow(desktop.icons.hwnd()) }.unwrap();
        assert!(!layer.is_alive());
        assert!(layer.sync(&pair()[..1]).is_err());
        // A failed call changes nothing.
        assert!(surfaces.iter().all(|s| Win(s.hwnd).exists()));
    }

    #[test]
    fn dropping_removes_the_windows_but_does_not_quit() {
        let desktop = FakeDesktop::new();
        let mut layer = desktop.raised();
        let surfaces = layer.sync(&pair()).unwrap();
        assert!(surfaces.iter().all(|s| Win(s.hwnd).exists()));
        drop(layer);
        assert!(!surfaces.iter().any(|s| Win(s.hwnd).exists()));
        // A quit message here would end the app whenever a display is unplugged.
        let mut message = MSG::default();
        let quit = unsafe { PeekMessageW(&mut message, None, WM_QUIT, WM_QUIT, PM_NOREMOVE) };
        assert!(!quit.as_bool());
    }

    #[test]
    fn surfaces_carried_along_by_explorer_need_a_sync() {
        for raised in [true, false] {
            let desktop = FakeDesktop::new();
            let mut layer = if raised {
                desktop.raised()
            } else {
                desktop.child()
            };
            assert!(!layer.needs_sync());
            let before = layer.sync(&pair()).unwrap();
            assert!(!layer.needs_sync());

            // As when a display further left is connected.
            let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
            let parent = desktop.parent.hwnd();
            unsafe { SetWindowPos(parent, None, -3840, -300, 0, 0, flags) }.unwrap();
            assert!(layer.is_alive());
            assert!(layer.needs_sync());

            assert_eq!(layer.sync(&pair()).unwrap(), before);
            assert!(!layer.needs_sync());
            assert_eq!(area_on_screen(Win(before[1].hwnd)), Some(pair()[1].area));
        }
    }

    #[test]
    fn lost_window_needs_a_sync() {
        let desktop = FakeDesktop::new();
        let mut layer = desktop.raised();
        let surfaces = layer.sync(&pair()).unwrap();
        unsafe { DestroyWindow(Win(surfaces[1].hwnd).hwnd()) }.unwrap();
        assert!(layer.needs_sync());
    }

    /// Uses the real desktop, so it only runs on request. Nothing is shown.
    #[test]
    #[ignore = "needs a signed-in desktop"]
    fn real_desktop_accepts_hidden_surfaces() {
        enable_dpi_awareness().unwrap();
        let displays = crate::displays().unwrap();
        let mut layer = DesktopLayer::attach().unwrap();
        assert!(layer.is_alive());
        let surfaces = layer.sync(&displays).unwrap();
        assert_eq!(surfaces.len(), displays.len());
        for (surface, display) in surfaces.iter().zip(&displays) {
            assert_eq!(area_on_screen(Win(surface.hwnd)), Some(display.area));
            assert!(!unsafe { IsWindowVisible(Win(surface.hwnd).hwnd()) }.as_bool());
        }
        drop(layer);
        assert!(!surfaces.iter().any(|s| Win(s.hwnd).exists()));
    }
}
