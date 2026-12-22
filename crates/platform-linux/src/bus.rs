//! Lock, sleep, battery, dark mode and reduced motion, over D-Bus. Nothing
//! here waits for an answer: a service can take many seconds to start.

use std::collections::HashMap;
use std::os::fd::BorrowedFd;
use std::time::{Duration, Instant};

use dbus::arg::{PropMap, prop_cast};
use dbus::channel::{BusType, Channel};
use dbus::{Message, MessageType};

const LOGIN: &str = "org.freedesktop.login1";
const LOGIN_MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";
const POWER: &str = "org.freedesktop.UPower";
const PORTAL: &str = "org.freedesktop.portal.Desktop";
const SETTINGS: &str = "org.freedesktop.portal.Settings";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const BUS: &str = "org.freedesktop.DBus";
const APPEARANCE: &str = "org.freedesktop.appearance";
const GNOME: &str = "org.gnome.desktop.interface";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Facts {
    pub locked: bool,
    /// Another person's session, or a text console, is in front.
    pub away: bool,
    pub asleep: bool,
    pub on_battery: bool,
    pub dark: bool,
    pub reduced_motion: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Ask {
    Session,
    Power,
    /// Where nothing answers for `Power`. Changes are not announced.
    LoginPower,
    Look,
}

struct Bus {
    channel: Channel,
    /// By the number of the message.
    asked: HashMap<u32, Ask>,
}

impl Bus {
    fn open(kind: BusType, rules: &[String]) -> Option<Bus> {
        let mut channel = Channel::get_private(kind)
            .inspect_err(|e| tracing::debug!("No D-Bus: {e}"))
            .ok()?;
        channel.set_watch_enabled(true);
        for rule in rules {
            let ask = Message::call_with_args(BUS, "/", BUS, "AddMatch", (rule.as_str(),));
            channel.send(ask).ok()?;
        }
        channel.flush();
        Some(Bus {
            channel,
            asked: HashMap::new(),
        })
    }

    fn ask(&mut self, what: Ask) {
        const AUTO: &str = "/org/freedesktop/login1/session/auto";
        let m = match what {
            Ask::Session => Message::call_with_args(LOGIN, AUTO, PROPERTIES, "GetAll", (SESSION,)),
            Ask::Power => {
                let path = "/org/freedesktop/UPower";
                Message::call_with_args(POWER, path, PROPERTIES, "Get", (POWER, "OnBattery"))
            }
            Ask::LoginPower => {
                let (path, which) = (
                    "/org/freedesktop/login1",
                    (LOGIN_MANAGER, "OnExternalPower"),
                );
                Message::call_with_args(LOGIN, path, PROPERTIES, "Get", which)
            }
            Ask::Look => {
                let path = "/org/freedesktop/portal/desktop";
                let which = (vec![APPEARANCE, GNOME],);
                Message::call_with_args(PORTAL, path, SETTINGS, "ReadAll", which)
            }
        };
        // One answer at a time; the newest is the one that counts.
        self.asked.retain(|_, w| *w != what);
        if let Ok(number) = self.channel.send(m) {
            self.asked.insert(number, what);
        }
        self.channel.flush();
    }

    fn next(&self) -> Option<Message> {
        self.channel.pop_message().or_else(|| {
            let _ = self.channel.read_write(Some(Duration::ZERO));
            self.channel.pop_message()
        })
    }
}

pub struct Buses {
    system: Option<Bus>,
    session: Option<Bus>,
    pub facts: Facts,
    /// The battery is asked about again now and then.
    pub ask_power_again: bool,
}

fn signal(sender: &str, interface: &str, member: &str) -> String {
    format!("type='signal',sender='{sender}',interface='{interface}',member='{member}'")
}

fn started(name: &str) -> String {
    signal(BUS, BUS, "NameOwnerChanged") + &format!(",arg0='{name}'")
}

impl Buses {
    pub fn open() -> Buses {
        let changed = |sender| signal(sender, PROPERTIES, "PropertiesChanged");
        let system = [
            signal(LOGIN, LOGIN_MANAGER, "PrepareForSleep"),
            changed(LOGIN) + &format!(",arg0='{SESSION}'"),
            changed(POWER) + &format!(",arg0='{POWER}'"),
            started(POWER),
        ];
        let session = [signal(PORTAL, SETTINGS, "SettingChanged"), started(PORTAL)];
        let mut buses = Buses {
            system: Bus::open(BusType::System, &system),
            session: Bus::open(BusType::Session, &session),
            facts: Facts::default(),
            ask_power_again: false,
        };
        if let Some(bus) = &mut buses.system {
            bus.ask(Ask::Session);
            bus.ask(Ask::Power);
        }
        if let Some(bus) = &mut buses.session {
            bus.ask(Ask::Look);
        }
        buses
    }

    /// Readable when [`Buses::read`] has something to do.
    pub fn fds(&self) -> impl Iterator<Item = BorrowedFd<'_>> {
        let open = [&self.system, &self.session].into_iter().flatten();
        open.map(|bus| {
            // SAFETY: open as long as the channel, which is borrowed.
            unsafe { BorrowedFd::borrow_raw(bus.channel.watch().fd) }
        })
    }

    /// Whether an answer is still to come.
    pub fn waits(&self) -> bool {
        let mut open = [&self.system, &self.session].into_iter().flatten();
        open.any(|bus| !bus.asked.is_empty())
    }

    pub fn ask_power(&mut self) {
        if let Some(bus) = &mut self.system {
            bus.ask(Ask::LoginPower);
        }
    }

    /// Takes in what has come. True when a fact has changed.
    pub fn read(&mut self) -> bool {
        let before = self.facts;
        let Buses {
            system,
            session,
            facts,
            ask_power_again,
        } = self;
        for bus in [system, session] {
            while let Some(m) = bus.as_ref().and_then(Bus::next) {
                let bus = bus.as_mut().expect("just read from");
                take(bus, facts, ask_power_again, m);
            }
            if bus.as_ref().is_some_and(|b| !b.channel.is_connected()) {
                tracing::warn!("The connection to D-Bus has ended");
                *bus = None;
            }
        }
        self.facts != before
    }
}

/// Whether the desktop's apps are dark, for a program that asks only once.
pub fn is_dark() -> bool {
    let mut buses = Buses {
        system: None,
        session: Bus::open(BusType::Session, &[]),
        facts: Facts::default(),
        ask_power_again: false,
    };
    if let Some(bus) = &mut buses.session {
        bus.ask(Ask::Look);
    }
    // The desktop's service may first have to start.
    let end = Instant::now() + Duration::from_millis(500);
    while buses.waits() && Instant::now() < end {
        let left = end.saturating_duration_since(Instant::now());
        let fds: Vec<_> = buses.fds().collect();
        crate::wait(&fds, Some(left));
        buses.read();
    }
    buses.facts.dark
}

fn take(bus: &mut Bus, facts: &mut Facts, again: &mut bool, mut m: Message) {
    if m.msg_type() == MessageType::Signal {
        let sender_started =
            || matches!(m.get3::<&str, &str, &str>(), (.., Some(new)) if !new.is_empty());
        match m.member().as_deref() {
            Some("PrepareForSleep") => {
                facts.asleep = m.get1().unwrap_or(false);
                if !facts.asleep {
                    bus.ask(Ask::Session);
                    bus.ask(Ask::Power);
                }
            }
            Some("PropertiesChanged") => match m.get1::<&str>() {
                Some(SESSION) => bus.ask(Ask::Session),
                Some(POWER) => bus.ask(Ask::Power),
                _ => {}
            },
            Some("SettingChanged") => {
                if matches!(m.get1::<&str>(), Some(APPEARANCE | GNOME)) {
                    bus.ask(Ask::Look);
                }
            }
            Some("NameOwnerChanged") if sender_started() => match m.get1::<&str>() {
                Some(POWER) => bus.ask(Ask::Power),
                Some(PORTAL) => bus.ask(Ask::Look),
                _ => {}
            },
            _ => {}
        }
        return;
    }
    let Some(what) = m.get_reply_serial().and_then(|n| bus.asked.remove(&n)) else {
        return;
    };
    let failed = m.as_result().is_err();
    let yes = |m: &Message| m.get1::<dbus::arg::Variant<bool>>().map(|v| v.0);
    match what {
        Ask::Session => {
            let all: PropMap = m.get1().unwrap_or_default();
            let is = |name| prop_cast::<bool>(&all, name).copied();
            facts.locked = is("LockedHint").unwrap_or(false);
            facts.away = !is("Active").unwrap_or(true);
        }
        Ask::Power if failed => {
            *again = true;
            bus.ask(Ask::LoginPower);
        }
        Ask::Power => {
            *again = false;
            facts.on_battery = yes(&m).unwrap_or(false);
        }
        // A late answer from here must not replace one from `Power`.
        Ask::LoginPower if *again => facts.on_battery = !yes(&m).unwrap_or(true),
        Ask::LoginPower => {}
        Ask::Look => {
            let all: HashMap<String, PropMap> = m.get1().unwrap_or_default();
            let number = |name| {
                let list = all.get(APPEARANCE)?;
                prop_cast::<u32>(list, name).copied()
            };
            let moves = all
                .get(GNOME)
                .and_then(|list| prop_cast::<bool>(list, "enable-animations"));
            facts.dark = number("color-scheme") == Some(1);
            facts.reduced_motion = number("reduced-motion") == Some(1) || moves == Some(&false);
        }
    }
}
