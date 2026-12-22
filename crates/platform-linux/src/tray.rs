//! The icon in the desktop's bar and its menu, over D-Bus: the
//! StatusNotifierItem and dbusmenu interfaces that Waybar, KDE and others
//! show. Without such a bar nothing is lost: opening the app again shows its
//! window.

use std::os::fd::BorrowedFd;
use std::time::Duration;

use dbus::arg::{PropMap, RefArg, Variant};
use dbus::channel::{BusType, Channel};
use dbus::strings::ErrorName;
use dbus::{Message, MessageType, Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Open,
    Pause,
    Next,
    Wallpaper,
    Quit,
}

/// The entries by number, from 1 on; `None` is a line between them.
const ENTRIES: [(Option<Choice>, &str); 7] = [
    (Some(Choice::Open), "Open"),
    (Some(Choice::Pause), "Pause or resume"),
    (Some(Choice::Next), "Next wallpaper"),
    (None, ""),
    (Some(Choice::Wallpaper), "Moving wallpaper"),
    (None, ""),
    (Some(Choice::Quit), "Quit"),
];

/// Red, green, blue and alpha of 32 by 32 pixels.
const PICTURE: &[u8] = include_bytes!("../../../assets/logo/tray-32.rgba");
const SIDE: i32 = 32;

const ITEM: &str = "org.kde.StatusNotifierItem";
const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";
const MENU_PATH: &str = "/MenuBar";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const BUS: &str = "org.freedesktop.DBus";

type Entry = (i32, PropMap, Vec<Variant<i32>>);
type Pictures = Vec<(i32, i32, Vec<u8>)>;

pub struct Tray {
    channel: Channel,
    name: String,
    identifier: String,
    /// This item's own name on the bus.
    service: String,
    wallpaper_on: bool,
}

fn boxed<T: RefArg + 'static>(value: T) -> Variant<Box<dyn RefArg>> {
    Variant(Box::new(value))
}

/// The bus wants alpha first.
fn picture() -> Pictures {
    let pixels = PICTURE.as_chunks::<4>().0.iter();
    let argb = pixels.flat_map(|[r, g, b, a]| [*a, *r, *g, *b]).collect();
    vec![(SIDE, SIDE, argb)]
}

impl Tray {
    /// `None` without a session bus.
    pub fn open(name: &str, identifier: &str, wallpaper_on: bool) -> Option<Tray> {
        let mut channel = Channel::get_private(BusType::Session)
            .inspect_err(|e| tracing::warn!("no tray icon: {e}"))
            .ok()?;
        channel.set_watch_enabled(true);
        let service = format!("{ITEM}-{}-1", std::process::id());
        let tray = Tray {
            channel,
            name: name.into(),
            identifier: identifier.into(),
            service: service.clone(),
            wallpaper_on,
        };
        let own = Message::call_with_args(BUS, "/", BUS, "RequestName", (service, 0u32));
        tray.send(own);
        // Bars come and go; each new one is told again.
        let rule = format!(
            "type='signal',sender='{BUS}',interface='{BUS}',\
             member='NameOwnerChanged',arg0='{WATCHER}'"
        );
        tray.send(Message::call_with_args(BUS, "/", BUS, "AddMatch", (rule,)));
        tray.register();
        Some(tray)
    }

    fn send(&self, m: Message) {
        let _ = self.channel.send(m);
        self.channel.flush();
    }

    fn register(&self) {
        let (path, what) = ("/StatusNotifierWatcher", "RegisterStatusNotifierItem");
        let service = self.service.as_str();
        let mut m = Message::call_with_args(WATCHER, path, WATCHER, what, (service,));
        m.set_no_reply(true);
        self.send(m);
    }

    /// Readable when [`Tray::read`] has something to do. `None` once the bus
    /// has ended.
    pub fn fd(&self) -> Option<BorrowedFd<'_>> {
        self.channel.is_connected().then(|| {
            // SAFETY: open as long as the channel, which is borrowed.
            unsafe { BorrowedFd::borrow_raw(self.channel.watch().fd) }
        })
    }

    /// Shows the switch as the settings have it.
    pub fn set_wallpaper_on(&mut self, on: bool) {
        if self.wallpaper_on == on {
            return;
        }
        self.wallpaper_on = on;
        let number = ENTRIES
            .iter()
            .position(|(c, _)| *c == Some(Choice::Wallpaper));
        let number = number.map_or(0, |i| i as i32 + 1);
        let changed = vec![(number, self.facts(number))];
        let removed: Vec<(i32, Vec<String>)> = Vec::new();
        if let Ok(m) = Message::new_signal(MENU_PATH, MENU, "ItemsPropertiesUpdated") {
            self.send(m.append2(changed, removed));
        }
    }

    /// Answers the bar, and gives what the person chose.
    pub fn read(&mut self) -> Vec<Choice> {
        let mut chosen = Vec::new();
        let _ = self.channel.read_write(Some(Duration::ZERO));
        while let Some(m) = self.channel.pop_message() {
            match m.msg_type() {
                MessageType::MethodCall => {
                    let answer = self.answer(&m, &mut chosen);
                    if !m.get_no_reply() {
                        self.send(answer);
                    }
                }
                MessageType::Signal if m.member().as_deref() == Some("NameOwnerChanged") => {
                    if matches!(m.get3::<&str, &str, &str>(), (.., Some(new)) if !new.is_empty()) {
                        self.register();
                    }
                }
                _ => {}
            }
        }
        chosen
    }

    fn answer(&self, m: &Message, chosen: &mut Vec<Choice>) -> Message {
        let (path, member) = (m.path(), m.member());
        let (path, member) = (
            path.as_deref().unwrap_or(""),
            member.as_deref().unwrap_or(""),
        );
        let mut choose = |number: Option<i32>, what: Option<&str>| {
            let entry = number.and_then(|n| ENTRIES.get(usize::try_from(n).ok()?.checked_sub(1)?));
            if what == Some("clicked") {
                chosen.extend(entry.and_then(|(choice, _)| *choice));
            }
        };
        let ok = m.method_return();
        match (path, member) {
            (ITEM_PATH | MENU_PATH, "GetAll") => ok.append1(self.properties(path)),
            (ITEM_PATH | MENU_PATH, "Get") => {
                let (_, name) = m.get2::<&str, &str>();
                match name.and_then(|n| self.properties(path).remove(n)) {
                    Some(value) => ok.append1(value),
                    None => unknown(m, c"org.freedesktop.DBus.Error.UnknownProperty"),
                }
            }
            (ITEM_PATH, "Activate") => {
                chosen.push(Choice::Open);
                ok
            }
            // The bar shows the menu itself; there is nothing to scroll.
            (ITEM_PATH, "SecondaryActivate" | "ContextMenu" | "Scroll") => ok,
            (MENU_PATH, "GetLayout") => {
                let parent = m.get1::<i32>().unwrap_or(0);
                ok.append2(1u32, self.layout(parent))
            }
            (MENU_PATH, "GetGroupProperties") => {
                let wanted = m.get1::<Vec<i32>>().unwrap_or_default();
                let all = 0..=ENTRIES.len() as i32;
                let list = all.filter(|n| wanted.is_empty() || wanted.contains(n));
                let list: Vec<(i32, PropMap)> = list.map(|n| (n, self.facts(n))).collect();
                ok.append1(list)
            }
            (MENU_PATH, "GetProperty") => {
                let (number, name) = m.get2::<i32, &str>();
                match name.and_then(|name| self.facts(number?).remove(name)) {
                    Some(value) => ok.append1(value),
                    None => unknown(m, c"org.freedesktop.DBus.Error.InvalidArgs"),
                }
            }
            (MENU_PATH, "Event") => {
                let (number, what) = m.get2::<i32, &str>();
                choose(number, what);
                ok
            }
            (MENU_PATH, "EventGroup") => {
                type Events<'a> = Vec<(i32, &'a str, Variant<Box<dyn RefArg>>, u32)>;
                for (number, what, ..) in m.get1::<Events>().unwrap_or_default() {
                    choose(Some(number), Some(what));
                }
                ok.append1(Vec::<i32>::new())
            }
            (MENU_PATH, "AboutToShow") => ok.append1(false),
            (MENU_PATH, "AboutToShowGroup") => ok.append2(Vec::<i32>::new(), Vec::<i32>::new()),
            (_, "Introspect") => ok.append1(introspection(path)),
            _ => dbus::channel::default_reply(m)
                .unwrap_or_else(|| unknown(m, c"org.freedesktop.DBus.Error.UnknownMethod")),
        }
    }

    fn properties(&self, path: &str) -> PropMap {
        let list = if path == ITEM_PATH {
            let tip = (
                String::new(),
                Pictures::new(),
                self.name.clone(),
                String::new(),
            );
            vec![
                ("Category", boxed("ApplicationStatus".to_string())),
                ("Id", boxed(self.identifier.clone())),
                ("Title", boxed(self.name.clone())),
                ("Status", boxed("Active".to_string())),
                ("WindowId", boxed(0i32)),
                ("IconName", boxed(String::new())),
                ("IconPixmap", boxed(picture())),
                ("ToolTip", boxed(tip)),
                ("ItemIsMenu", boxed(false)),
                ("Menu", boxed(Path::from(MENU_PATH).into_static())),
            ]
        } else {
            vec![
                ("Version", boxed(3u32)),
                ("TextDirection", boxed("ltr".to_string())),
                ("Status", boxed("normal".to_string())),
                ("IconThemePath", boxed(Vec::<String>::new())),
            ]
        };
        list.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
    }

    /// What one entry looks like; 0 is the menu itself.
    fn facts(&self, number: i32) -> PropMap {
        let mut facts = PropMap::new();
        let mut say = |name: &str, value| {
            facts.insert(name.to_string(), value);
        };
        let index = usize::try_from(number).ok().and_then(|n| n.checked_sub(1));
        match index.map(|i| ENTRIES.get(i)) {
            None => say("children-display", boxed("submenu".to_string())),
            Some(Some((None, _))) => say("type", boxed("separator".to_string())),
            Some(Some((Some(choice), label))) => {
                say("label", boxed((*label).to_string()));
                if *choice == Choice::Wallpaper {
                    say("toggle-type", boxed("checkmark".to_string()));
                    say("toggle-state", boxed(i32::from(self.wallpaper_on)));
                }
            }
            Some(None) => {}
        }
        facts
    }

    fn layout(&self, parent: i32) -> (i32, PropMap, Vec<Variant<Entry>>) {
        let entry = |number| Variant((number, self.facts(number), Vec::new()));
        let below = if parent == 0 {
            (1..=ENTRIES.len() as i32).map(entry).collect()
        } else {
            Vec::new()
        };
        (parent, self.facts(parent), below)
    }
}

fn unknown(m: &Message, kind: &std::ffi::CStr) -> Message {
    let name = kind.to_str().expect("written here");
    m.error(&ErrorName::from(name), c"There is no such thing here.")
}

fn introspection(path: &str) -> String {
    let inside = match path {
        ITEM_PATH => format!("<interface name=\"{ITEM}\"/><interface name=\"{PROPERTIES}\"/>"),
        MENU_PATH => format!("<interface name=\"{MENU}\"/><interface name=\"{PROPERTIES}\"/>"),
        _ => "<node name=\"StatusNotifierItem\"/><node name=\"MenuBar\"/>".into(),
    };
    format!("<node>{inside}</node>")
}

/// Shows a short message on the desktop, for when no window can be opened.
pub fn notify(name: &str, text: &str) {
    const NOTIFY: &str = "org.freedesktop.Notifications";
    let Ok(channel) = Channel::get_private(BusType::Session) else {
        return;
    };
    let path = "/org/freedesktop/Notifications";
    let mut m = Message::call_with_args(NOTIFY, path, NOTIFY, "Notify", (name, 0u32, "", name));
    m = m.append3(text, Vec::<String>::new(), PropMap::new());
    let _ = channel.send_with_reply_and_block(m.append1(-1i32), Duration::from_secs(3));
}
