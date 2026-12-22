//! Messages between the core and the settings window.
//!
//! Every line on the pipe is one JSON object followed by "\n", in UTF-8.
//! A request is `{"id": n, "type": "...", "data": ...}`; its reply carries the
//! same id. A push has no id. Id 0 never belongs to a request: an error with
//! id 0 answers a line whose id could not be read.

pub mod link;
#[cfg(unix)]
pub mod socket;

use engine::pause::Reason;
use engine::settings::{Quality, Spread, Theme};
use engine::taskbar::{Method, TaskbarSettings};
use engine::{Display, Estimate, Limits, Media, Settings, Verdict, Wallpaper};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub const VERSION: u32 = 1;
/// Longest line, without its newline.
pub const MAX_LINE: usize = 1024 * 1024;

/// The only values `Reply::Error::code` takes. They travel as the fixed
/// strings of `as_str`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    BadJson,
    BadRequest,
    UnknownRequest,
    TooLong,
    Version,
    HelloFirst,
    Busy,
    TooManyConnections,
    NotFound,
    Unsupported,
    Failed,
    Internal,
}

impl ErrorCode {
    pub const ALL: [ErrorCode; 12] = [
        ErrorCode::BadJson,
        ErrorCode::BadRequest,
        ErrorCode::UnknownRequest,
        ErrorCode::TooLong,
        ErrorCode::Version,
        ErrorCode::HelloFirst,
        ErrorCode::Busy,
        ErrorCode::TooManyConnections,
        ErrorCode::NotFound,
        ErrorCode::Unsupported,
        ErrorCode::Failed,
        ErrorCode::Internal,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::BadJson => "bad_json",
            ErrorCode::BadRequest => "bad_request",
            ErrorCode::UnknownRequest => "unknown_request",
            ErrorCode::TooLong => "too_long",
            ErrorCode::Version => "version",
            ErrorCode::HelloFirst => "hello_first",
            ErrorCode::Busy => "busy",
            ErrorCode::TooManyConnections => "too_many_connections",
            ErrorCode::NotFound => "not_found",
            ErrorCode::Unsupported => "unsupported",
            ErrorCode::Failed => "failed",
            ErrorCode::Internal => "internal",
        }
    }
}

/// Most entries in any list a request carries. Longer lists are refused while
/// they are read, before they take memory.
pub const MAX_PATHS: usize = 1000;
pub const MAX_NAMES: usize = 1000;
pub const MAX_DISPLAYS: usize = 64;

fn bounded<'de, D, T>(d: D, max: usize) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Bounded<T>(usize, std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Bounded<T> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            write!(f, "a list of at most {} entries", self.0)
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            let mut list = Vec::new();
            while let Some(item) = seq.next_element()? {
                if list.len() >= self.0 {
                    return Err(serde::de::Error::custom(format!(
                        "the list has more than {} entries",
                        self.0
                    )));
                }
                list.push(item);
            }
            Ok(list)
        }
    }
    d.deserialize_seq(Bounded(max, std::marker::PhantomData))
}

fn paths<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<PathBuf>, D::Error> {
    bounded(d, MAX_PATHS)
}

fn displays<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    bounded(d, MAX_DISPLAYS)
}

fn names<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<String>>, D::Error> {
    // Only reached when the field is present, so it is never `None` here.
    bounded(d, MAX_NAMES).map(Some)
}

/// Every change is optional; only what is present is changed. The library and
/// the assignments change through their own requests.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SettingsPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<Theme>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality: Option<Quality>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spread: Option<Spread>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_with_computer: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub welcome_done: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set_still: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pause_full_screen: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pause_any_app: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pause_on_battery: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "names")]
    pub always_pause_for: Option<Vec<String>>,
    /// `Some(None)` clears the choice; absent leaves it alone.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_or_null"
    )]
    pub sound_display: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wallpaper_on: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub same_background_everywhere: Option<bool>,
    /// The whole taskbar section; the window always sends all of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub taskbar: Option<TaskbarSettings>,
}

fn present_or_null<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "data",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Request {
    Hello {
        version: u32,
    },
    GetState,
    AddFiles(#[serde(deserialize_with = "paths")] Vec<PathBuf>),
    Remove(u64),
    Inspect {
        id: u64,
        #[serde(deserialize_with = "displays")]
        displays: Vec<String>,
    },
    Apply {
        id: u64,
        #[serde(deserialize_with = "displays")]
        displays: Vec<String>,
        confirmed: bool,
    },
    Clear(#[serde(deserialize_with = "displays")] Vec<String>),
    SetWallpaper(Wallpaper),
    /// The person has seen the note about an update.
    SeenUpdate,
    SetSettings(SettingsPatch),
    Pause(bool),
    Optimize(u64),
    CancelOptimize,
    FinishWelcome,
    OpenWindow,
    Quit,
}

/// Names of all requests, as they appear in `type`.
pub const REQUEST_NAMES: &[&str] = &[
    "hello",
    "get_state",
    "add_files",
    "remove",
    "inspect",
    "apply",
    "clear",
    "set_wallpaper",
    "seen_update",
    "set_settings",
    "pause",
    "optimize",
    "cancel_optimize",
    "finish_welcome",
    "open_window",
    "quit",
];

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub ram: u64,
    pub graphics: u64,
    /// Never sent as NaN or infinity: those are sent as 0.
    #[serde(serialize_with = "finite", deserialize_with = "null_is_zero")]
    pub cpu: f32,
}

fn finite<S: serde::Serializer>(v: &f32, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_f32(if v.is_finite() { *v } else { 0.0 })
}

fn null_is_zero<'de, D: Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    Ok(Option::<f32>::deserialize(d)?
        .filter(|v| v.is_finite())
        .unwrap_or(0.0))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Inspection {
    pub media: Media,
    pub estimate: Estimate,
    pub limits: Limits,
    pub hardware: Option<bool>,
    pub verdict: Verdict,
    pub can_optimize: bool,
}

/// Tagged enums hand their content over with number keys turned into text.
fn number_keys<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<u64, String>, D::Error> {
    let text = BTreeMap::<String, String>::deserialize(d)?;
    text.into_iter()
        .map(|(k, v)| k.parse().map(|k| (k, v)).map_err(serde::de::Error::custom))
        .collect()
}

/// How the taskbar look is doing, for the settings window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", content = "reason", rename_all = "snake_case")]
pub enum TaskbarStatus {
    #[default]
    Off,
    /// Connected; the taskbar has not shown the look yet.
    Waiting,
    On,
    /// This Windows needs the Explorer part, which is not allowed.
    NeedsExplorerPart,
    /// The Explorer part was not checked on this Windows build.
    Untested,
    /// The app turned the Explorer part off, and why.
    TurnedOff(String),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskbarState {
    pub method: Method,
    pub status: TaskbarStatus,
    /// The Windows build number.
    pub build: u32,
}

impl Default for TaskbarState {
    fn default() -> Self {
        TaskbarState {
            method: Method::Accent,
            status: TaskbarStatus::Off,
            build: 0,
        }
    }
}

/// Which system the app runs on: the window's words follow it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum System {
    #[default]
    Windows,
    Mac,
    Linux,
}

impl System {
    pub const HERE: System = if cfg!(target_os = "macos") {
        System::Mac
    } else if cfg!(target_os = "linux") {
        System::Linux
    } else {
        System::Windows
    };
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub system: System,
    pub settings: Settings,
    #[serde(default)]
    pub taskbar: TaskbarState,
    /// The version the app was updated from, until the person has seen it.
    #[serde(default)]
    pub updated_from: Option<String>,
    pub displays: Vec<Display>,
    pub usage: Usage,
    pub limits: Limits,
    /// Display id to why it is paused.
    pub paused: BTreeMap<String, Reason>,
    /// Wallpaper id to a plain message.
    #[serde(deserialize_with = "number_keys")]
    pub problems: BTreeMap<u64, String>,
    /// Wallpaper id to the file of its small picture, once it is made. The
    /// window shows no other pictures.
    #[serde(default, deserialize_with = "number_keys")]
    pub thumbnails: BTreeMap<u64, String>,
    /// Why the still background could not be set, if it could not.
    #[serde(default)]
    pub still_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Reply {
    State(Box<State>),
    Inspection(Inspection),
    Done,
    /// `message` is a sentence for people.
    Error {
        code: ErrorCode,
        message: String,
    },
}

impl Reply {
    pub fn error(code: ErrorCode, message: &str) -> Reply {
        Reply::Error {
            code,
            message: message.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Push {
    State(Box<State>),
    OptimizeProgress { id: u64, percent: u8 },
    ShowPage(String),
}

/// Why a line is not a request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestError {
    /// 0 when the line has no readable id.
    pub id: u64,
    pub code: ErrorCode,
    pub message: String,
}

impl RequestError {
    pub fn into_reply(self) -> (u64, Reply) {
        (
            self.id,
            Reply::Error {
                code: self.code,
                message: self.message,
            },
        )
    }
}

/// What a client receives.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Reply { id: u64, reply: Reply },
    Push(Push),
}

fn fail(id: u64, code: ErrorCode, message: String) -> RequestError {
    RequestError { id, code, message }
}

/// What the envelope of a line says, read without building the content.
struct Wire<'a> {
    id: Option<u64>,
    kind: Option<String>,
    data: Option<&'a serde_json::value::RawValue>,
    /// A key other than id, type and data.
    extra: bool,
}

/// A value that is taken if it has the wanted type and skipped otherwise.
struct Lenient<T>(Option<T>);

macro_rules! lenient {
    ($ty:ty, $expect:literal, { $($method:ident($arg:ident: $argty:ty) => $body:expr),* $(,)? }) => {
        impl<'de> Deserialize<'de> for Lenient<$ty> {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct V;
                impl<'de> serde::de::Visitor<'de> for V {
                    type Value = Lenient<$ty>;
                    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                        f.write_str($expect)
                    }
                    $(fn $method<E>(self, $arg: $argty) -> Result<Self::Value, E> {
                        Ok(Lenient($body))
                    })*
                    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                        Ok(Lenient(None))
                    }
                    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                        Ok(Lenient(None))
                    }
                    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                        Ok(Lenient(None))
                    }
                    fn visit_unit<E>(self) -> Result<Self::Value, E> {
                        Ok(Lenient(None))
                    }
                    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut a: A) -> Result<Self::Value, A::Error> {
                        while a.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                        Ok(Lenient(None))
                    }
                    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut a: A) -> Result<Self::Value, A::Error> {
                        while a.next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?.is_some() {}
                        Ok(Lenient(None))
                    }
                }
                d.deserialize_any(V)
            }
        }
    };
}

lenient!(u64, "a number", { visit_u64(v: u64) => Some(v), visit_str(v: &str) => { let _ = v; None } });
lenient!(String, "text", { visit_u64(v: u64) => { let _ = v; None }, visit_str(v: &str) => Some(v.to_string()) });

impl<'de> Deserialize<'de> for Wire<'de> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Wire<'de>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Wire<'de>, A::Error> {
                let mut wire = Wire {
                    id: None,
                    kind: None,
                    data: None,
                    extra: false,
                };
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "id" => wire.id = map.next_value::<Lenient<u64>>()?.0,
                        "type" => wire.kind = map.next_value::<Lenient<String>>()?.0,
                        "data" => wire.data = Some(map.next_value()?),
                        _ => {
                            wire.extra = true;
                            map.next_value::<serde::de::IgnoredAny>()?;
                        }
                    }
                }
                Ok(wire)
            }
        }
        d.deserialize_map(V)
    }
}

fn read_wire(line: &[u8]) -> Result<Wire<'_>, ErrorCode> {
    serde_json::from_slice(line).map_err(|e| match e.classify() {
        serde_json::error::Category::Data => ErrorCode::BadRequest,
        _ => ErrorCode::BadJson,
    })
}

/// The tagged form `{"type":..,"data":..}` that the enums read, made from the
/// parts of an envelope. Copies the data once; builds no tree.
fn tagged(kind: &str, data: Option<&serde_json::value::RawValue>) -> String {
    let kind = serde_json::to_string(kind).expect("text serializes");
    match data {
        Some(data) => format!("{{\"type\":{kind},\"data\":{}}}", data.get()),
        None => format!("{{\"type\":{kind}}}"),
    }
}

/// Reads one request line, without its newline.
pub fn decode_request(line: &[u8]) -> Result<(u64, Request), RequestError> {
    if line.len() > MAX_LINE {
        return Err(fail(
            0,
            ErrorCode::TooLong,
            "That message is too long.".into(),
        ));
    }
    let wire = read_wire(line).map_err(|code| {
        let message = match code {
            ErrorCode::BadJson => "That message is not valid JSON.",
            _ => "A message must be a JSON object.",
        };
        fail(0, code, message.into())
    })?;
    let Some(id) = wire.id.filter(|id| *id != 0) else {
        return Err(fail(
            0,
            ErrorCode::BadRequest,
            "A request needs a number id above 0.".into(),
        ));
    };
    if wire.extra {
        return Err(fail(
            id,
            ErrorCode::BadRequest,
            "The request has a field it should not have.".into(),
        ));
    }
    let Some(kind) = wire.kind else {
        return Err(fail(
            id,
            ErrorCode::BadRequest,
            "A request needs a text type.".into(),
        ));
    };
    if !REQUEST_NAMES.contains(&kind.as_str()) {
        let message = format!("There is no request called \"{}\".", kind.escape_debug());
        return Err(fail(id, ErrorCode::UnknownRequest, message));
    }
    serde_json::from_str(&tagged(&kind, wire.data))
        .map(|request| (id, request))
        .map_err(|e| {
            fail(
                id,
                ErrorCode::BadRequest,
                format!("The request is not valid: {e}."),
            )
        })
}

/// Reads one request line; the error is a sentence for people.
pub fn decode(line: &[u8]) -> Result<Request, String> {
    decode_request(line).map(|(_, r)| r).map_err(|e| e.message)
}

/// Why a line from the core could not be read.
#[derive(Debug, Clone, PartialEq)]
pub struct MessageError {
    /// The id of the reply it was meant to be, when that could be read.
    pub id: Option<u64>,
    pub message: String,
}

/// Reads one line sent by the core: a reply (has an id) or a push.
pub fn decode_message(line: &[u8]) -> Result<Message, MessageError> {
    let error = |id, message: String| MessageError { id, message };
    if line.len() > MAX_LINE {
        return Err(error(None, "That message is too long.".into()));
    }
    let wire =
        read_wire(line).map_err(|c| error(None, format!("Not a message ({}).", c.as_str())))?;
    let Some(kind) = wire.kind else {
        return Err(error(wire.id, "The message has no type.".into()));
    };
    let text = tagged(&kind, wire.data);
    match wire.id {
        None => serde_json::from_str(&text)
            .map(Message::Push)
            .map_err(|e| error(None, e.to_string())),
        Some(id) => serde_json::from_str(&text)
            .map(|reply| Message::Reply { id, reply })
            .map_err(|e| error(Some(id), e.to_string())),
    }
}

#[derive(Serialize)]
struct WithId<'a, T> {
    id: u64,
    #[serde(flatten)]
    body: &'a T,
}

fn line_of<T: Serialize>(value: &T) -> Vec<u8> {
    // Plain data with string keys cannot fail to serialize.
    let mut bytes = serde_json::to_vec(value).expect("messages serialize");
    bytes.push(b'\n');
    bytes
}

/// The encoders add the newline.
pub fn encode_request(id: u64, request: &Request) -> Vec<u8> {
    line_of(&WithId { id, body: request })
}

pub fn encode_reply(id: u64, reply: &Reply) -> Vec<u8> {
    line_of(&WithId { id, body: reply })
}

pub fn encode_push(push: &Push) -> Vec<u8> {
    line_of(push)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    Complete(Vec<u8>),
    /// A line went over `MAX_LINE`. Reported once, as soon as it is known; the
    /// rest of that line is thrown away as it arrives.
    TooLong,
}

/// Cuts a byte stream into lines without ever holding more than `MAX_LINE`.
#[derive(Debug, Default)]
pub struct LineSplitter {
    buf: Vec<u8>,
    skipping: bool,
}

impl LineSplitter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, bytes: &[u8], out: &mut Vec<Line>) {
        let mut rest = bytes;
        while !rest.is_empty() {
            let Some(end) = rest.iter().position(|b| *b == b'\n') else {
                // No newline yet: keep the piece, unless the line is too long.
                if self.skipping {
                    return;
                }
                if self.buf.len() + rest.len() > MAX_LINE {
                    self.buf = Vec::new();
                    self.skipping = true;
                    out.push(Line::TooLong);
                } else {
                    self.buf.extend_from_slice(rest);
                }
                return;
            };
            let (head, tail) = rest.split_at(end);
            rest = &tail[1..];
            if self.skipping {
                self.skipping = false;
            } else if self.buf.len() + head.len() > MAX_LINE {
                self.buf = Vec::new();
                out.push(Line::TooLong);
            } else {
                self.buf.extend_from_slice(head);
                out.push(Line::Complete(std::mem::take(&mut self.buf)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::Fit;
    use engine::pause::Area;
    use engine::{Estimate, Limits, Media};

    fn wallpaper() -> Wallpaper {
        Wallpaper {
            id: 3,
            kind: "video".into(),
            path: "a.mp4".into(),
            fit: Fit::Contain,
            speed: 1.5,
            volume: 0.25,
            scene: None,
        }
    }

    fn limits() -> Limits {
        Limits {
            ram_total: 16 << 30,
            ram_free: 8 << 30,
            graphics_total: Some(4 << 30),
            graphics_free: None,
            shared_memory: false,
            max_size: Some((8192, 8192)),
        }
    }

    pub(crate) fn state() -> State {
        let area = Area {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        let mut settings = Settings::default();
        settings.library.push(wallpaper());
        settings.assigned.insert("d1".into(), 3);
        State {
            system: System::Mac,
            settings,
            updated_from: Some("0.0.9".into()),
            taskbar: TaskbarState {
                method: Method::ExplorerPart,
                status: TaskbarStatus::TurnedOff("Explorer stopped twice.".into()),
                build: 26300,
            },
            displays: vec![Display {
                id: "d1".into(),
                name: "Monitor".into(),
                area,
                work_area: area,
                refresh: 60,
                scale: 1.25,
                primary: false,
            }],
            usage: Usage {
                ram: 50 << 20,
                graphics: 300 << 20,
                cpu: 0.5,
            },
            limits: limits(),
            paused: BTreeMap::from([("d1".to_string(), Reason::Covered)]),
            problems: BTreeMap::from([(3, "The file is missing.".to_string())]),
            thumbnails: BTreeMap::from([(3, "thumbnails\\3.jpg".to_string())]),
            still_note: Some("Your background is a slideshow.".into()),
        }
    }

    /// The file the settings window's mock is checked against
    /// (`mock_matches_protocol`). Every optional field is filled in, so that
    /// its type shows.
    #[test]
    fn sample_for_the_settings_window_is_current() {
        let mut state = state();
        state.settings.sound_display = Some("d1".into());
        state.settings.always_pause_for = vec!["game.exe".into()];
        state.limits.graphics_free = Some(3 << 30);
        let verdicts = [
            Verdict::Comfortable,
            Verdict::Heavy(vec!["It is heavy.".into()]),
            Verdict::CannotRun("It cannot run.".into()),
        ];
        let sample = serde_json::json!({
            "state": state,
            "inspection": inspection(),
            "verdicts": verdicts,
        });
        let text = serde_json::to_string_pretty(&sample).unwrap() + "\n";
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../settings-ui/src/lib/protocol-sample.json");
        let current = std::fs::read_to_string(&file).unwrap_or_default();
        if current.replace("\r\n", "\n") != text {
            std::fs::write(&file, &text).unwrap();
            panic!("protocol-sample.json was out of date and has been rewritten; run again");
        }
    }

    fn inspection() -> Inspection {
        Inspection {
            media: Media {
                width: 3840,
                height: 2160,
                fps: 29.97,
                codec: "h264".into(),
                ten_bit: false,
                file_bytes: 1 << 20,
                kind: "video".into(),
            },
            estimate: Estimate {
                ram: 1,
                graphics: 2,
                measured: true,
                size: (3840, 2160),
                decoded_by_card: true,
            },
            limits: limits(),
            hardware: Some(true),
            verdict: Verdict::Heavy(vec!["a".into(), "b".into()]),
            can_optimize: true,
        }
    }

    fn requests() -> Vec<Request> {
        vec![
            Request::Hello { version: VERSION },
            Request::GetState,
            Request::AddFiles(vec!["C:\\a b\\ü.mp4".into(), "x.gif".into()]),
            Request::Remove(u64::MAX),
            Request::Inspect {
                id: 1,
                displays: vec!["d1".into()],
            },
            Request::Apply {
                id: 2,
                displays: vec![],
                confirmed: true,
            },
            Request::Clear(vec!["d1".into(), "d2".into()]),
            Request::SetWallpaper(wallpaper()),
            Request::SeenUpdate,
            Request::SetSettings(SettingsPatch::default()),
            Request::SetSettings(SettingsPatch {
                theme: Some(Theme::Dark),
                sound_display: Some(None),
                always_pause_for: Some(vec!["game.exe".into()]),
                ..SettingsPatch::default()
            }),
            Request::SetSettings(SettingsPatch {
                sound_display: Some(Some("d1".into())),
                pause_any_app: Some(true),
                ..SettingsPatch::default()
            }),
            Request::Pause(true),
            Request::Optimize(9),
            Request::CancelOptimize,
            Request::FinishWelcome,
            Request::OpenWindow,
            Request::Quit,
        ]
    }

    fn type_of(line: &[u8]) -> String {
        let v: serde_json::Value = serde_json::from_slice(line).unwrap();
        v["type"].as_str().unwrap().to_string()
    }

    #[test]
    fn every_message_round_trips() {
        let mut names = Vec::new();
        for (i, request) in requests().into_iter().enumerate() {
            let id = i as u64 + 1;
            let line = encode_request(id, &request);
            assert_eq!(line.last(), Some(&b'\n'), "{request:?}");
            assert_eq!(
                decode_request(&line[..line.len() - 1]).unwrap(),
                (id, request.clone())
            );
            assert_eq!(decode(&line[..line.len() - 1]).unwrap(), request);
            names.push(type_of(&line));
        }
        for name in REQUEST_NAMES {
            assert!(
                names.iter().any(|n| n == name),
                "no test message for {name}"
            );
        }
        assert!(names.iter().all(|n| REQUEST_NAMES.contains(&n.as_str())));

        let replies = vec![
            Reply::State(Box::new(state())),
            Reply::Inspection(inspection()),
            Reply::Done,
            Reply::error(ErrorCode::Failed, "It did not work."),
        ];
        for reply in replies {
            let line = encode_reply(77, &reply);
            assert_eq!(line.last(), Some(&b'\n'));
            let got = decode_message(&line[..line.len() - 1]).unwrap();
            assert_eq!(got, Message::Reply { id: 77, reply });
        }
        let pushes = vec![
            Push::State(Box::new(state())),
            Push::OptimizeProgress {
                id: 4,
                percent: 100,
            },
            Push::ShowPage("library".into()),
        ];
        for push in pushes {
            let line = encode_push(&push);
            let top: serde_json::Value = serde_json::from_slice(&line).unwrap();
            assert!(top.get("id").is_none());
            assert_eq!(
                decode_message(&line[..line.len() - 1]).unwrap(),
                Message::Push(push)
            );
        }
    }

    #[test]
    fn a_patch_only_carries_what_changed() {
        let patch = SettingsPatch {
            quality: Some(Quality::Saver),
            ..SettingsPatch::default()
        };
        assert_eq!(
            serde_json::to_string(&patch).unwrap(),
            r#"{"quality":"saver"}"#
        );
        let clear: SettingsPatch = serde_json::from_str(r#"{"sound_display":null}"#).unwrap();
        assert_eq!(clear.sound_display, Some(None));
        let none: SettingsPatch = serde_json::from_str("{}").unwrap();
        assert_eq!(none.sound_display, None);
    }

    #[test]
    fn taskbar_patch_round_trip() {
        let t = TaskbarSettings {
            on: true,
            start_open: Some(engine::taskbar::Appearance::NORMAL),
            ..TaskbarSettings::default()
        };
        let patch = SettingsPatch {
            wallpaper_on: Some(false),
            taskbar: Some(t),
            ..SettingsPatch::default()
        };
        let text = serde_json::to_string(&patch).unwrap();
        assert!(text.contains(r#""wallpaper_on":false"#), "{text}");
        assert!(text.contains(r#""start_open":{"look":"normal""#), "{text}");
        assert!(text.contains(r#""visible_window":null"#), "{text}");
        let back: SettingsPatch = serde_json::from_str(&text).unwrap();
        assert_eq!(back, patch);
    }

    #[test]
    fn bad_lines_get_the_right_code() {
        let err = |line: &str| decode_request(line.as_bytes()).unwrap_err();
        assert_eq!(err("{not json").code, ErrorCode::BadJson);
        assert_eq!(err("[1,2]").code, ErrorCode::BadRequest);
        assert_eq!(err("\u{0}").code, ErrorCode::BadJson);
        // No id: the error cannot name one.
        let e = err(r#"{"type":"get_state"}"#);
        assert_eq!((e.id, e.code), (0, ErrorCode::BadRequest));
        // A readable id is echoed.
        let e = err(r#"{"id":5,"type":"fly_away"}"#);
        assert_eq!((e.id, e.code), (5, ErrorCode::UnknownRequest));
        let e = err(r#"{"id":6,"type":"remove","data":"x"}"#);
        assert_eq!((e.id, e.code), (6, ErrorCode::BadRequest));
        let e = err(r#"{"id":7}"#);
        assert_eq!((e.id, e.code), (7, ErrorCode::BadRequest));
        assert!(decode(b"{not json").is_err());
        assert!(!decode(b"{not json").unwrap_err().is_empty());
        // Invalid UTF-8.
        assert_eq!(
            decode_request(b"{\"id\":1,\"type\":\"\xff\"}")
                .unwrap_err()
                .code,
            ErrorCode::BadJson
        );
    }

    #[test]
    fn typing_mistakes_are_errors() {
        let e = decode_request(br#"{"id":1,"type":"set_settings","data":{"theem":"dark"}}"#)
            .unwrap_err();
        assert_eq!((e.id, e.code), (1, ErrorCode::BadRequest));
        let e = decode_request(
            br#"{"id":2,"type":"apply","data":{"id":1,"displays":[],"confirmed":true,"extra":1}}"#,
        )
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::BadRequest);
        let e = decode_request(br#"{"id":3,"type":"get_state","extra":1}"#).unwrap_err();
        assert_eq!(e.code, ErrorCode::BadRequest);
    }

    #[test]
    fn long_line_is_refused() {
        let mut line = vec![b' '; MAX_LINE + 1];
        line[0] = b'{';
        let e = decode_request(&line).unwrap_err();
        assert_eq!(e.code, ErrorCode::TooLong);
        assert!(decode(&line).is_err());
    }

    fn split(pieces: &[&[u8]]) -> Vec<Line> {
        let mut s = LineSplitter::new();
        let mut out = Vec::new();
        for p in pieces {
            s.feed(p, &mut out);
        }
        out
    }

    fn complete(s: &str) -> Line {
        Line::Complete(s.as_bytes().to_vec())
    }

    #[test]
    fn lines_are_cut_at_newlines_across_reads() {
        assert_eq!(
            split(&[b"ab\ncd", b"e\n\nf"]),
            vec![complete("ab"), complete("cde"), complete("")]
        );
        assert_eq!(split(&[b"a", b"\n"]), vec![complete("a")]);
        assert!(split(&[b"no end"]).is_empty());
    }

    #[test]
    fn an_over_long_line_is_skipped_and_the_next_one_survives() {
        let big = vec![b'x'; MAX_LINE + 10];
        let got = split(&[&big, b"more", b"\nnext\n"]);
        assert_eq!(got, vec![Line::TooLong, complete("next")]);
        // Exactly at the limit is fine; one more byte is not.
        let at = vec![b'x'; MAX_LINE];
        let got = split(&[&at, b"\n"]);
        assert_eq!(got, vec![Line::Complete(at.clone())]);
        let over = vec![b'x'; MAX_LINE + 1];
        assert_eq!(
            split(&[&over, b"\nok\n"]),
            vec![Line::TooLong, complete("ok")]
        );
        // Fed in small pieces, it never holds more than the limit.
        let mut s = LineSplitter::new();
        let mut out = Vec::new();
        for _ in 0..(MAX_LINE / 4096 + 3) {
            s.feed(&[b'y'; 4096], &mut out);
            assert!(s.buf.len() <= MAX_LINE);
        }
        assert_eq!(out, vec![Line::TooLong]);
        s.feed(b"\n{}\n", &mut out);
        assert_eq!(out, vec![Line::TooLong, complete("{}")]);
    }

    #[test]
    fn a_non_finite_number_never_breaks_a_state() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut s = state();
            s.usage.cpu = bad;
            let line = encode_push(&Push::State(Box::new(s)));
            let Message::Push(Push::State(back)) = decode_message(&line[..line.len() - 1]).unwrap()
            else {
                panic!("not a state");
            };
            assert_eq!(back.usage.cpu, 0.0);
        }
    }

    #[test]
    fn error_codes_travel_as_their_fixed_strings() {
        let mut seen = std::collections::BTreeSet::new();
        for code in ErrorCode::ALL {
            let text = serde_json::to_string(&code).unwrap();
            assert_eq!(text, format!("\"{}\"", code.as_str()));
            assert_eq!(serde_json::from_str::<ErrorCode>(&text).unwrap(), code);
            assert!(seen.insert(text));
        }
        assert!(serde_json::from_str::<ErrorCode>("\"made_up\"").is_err());
    }

    #[test]
    fn long_lists_are_refused_while_they_are_read() {
        let list = |n: usize| {
            let items: Vec<String> = (0..n).map(|i| format!("\"{i}\"")).collect();
            format!("[{}]", items.join(","))
        };
        let ok = format!(
            "{{\"id\":1,\"type\":\"add_files\",\"data\":{}}}",
            list(MAX_PATHS)
        );
        assert!(decode_request(ok.as_bytes()).is_ok());
        let long = format!(
            "{{\"id\":1,\"type\":\"add_files\",\"data\":{}}}",
            list(MAX_PATHS + 1)
        );
        assert_eq!(
            decode_request(long.as_bytes()).unwrap_err().code,
            ErrorCode::BadRequest
        );
        let long = format!(
            "{{\"id\":1,\"type\":\"clear\",\"data\":{}}}",
            list(MAX_DISPLAYS + 1)
        );
        assert_eq!(
            decode_request(long.as_bytes()).unwrap_err().code,
            ErrorCode::BadRequest
        );
        let long = format!(
            "{{\"id\":1,\"type\":\"set_settings\",\"data\":{{\"always_pause_for\":{}}}}}",
            list(MAX_NAMES + 1)
        );
        assert_eq!(
            decode_request(long.as_bytes()).unwrap_err().code,
            ErrorCode::BadRequest
        );
    }

    #[test]
    fn an_unreadable_reply_still_names_its_request() {
        let e = decode_message(br#"{"id":9,"type":"state","data":{"x":1}}"#).unwrap_err();
        assert_eq!(e.id, Some(9));
        let e = decode_message(br#"{"type":"state","data":{"x":1}}"#).unwrap_err();
        assert_eq!(e.id, None);
        assert_eq!(decode_message(b"nope").unwrap_err().id, None);
    }
}
