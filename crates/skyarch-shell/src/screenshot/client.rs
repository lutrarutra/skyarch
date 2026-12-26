//! The daemon's part (`ai.skyarch.Screenshots1`): it takes the pictures, as only it may capture.

use std::fs::File;
use std::io::{Read, Seek};
use std::os::fd::OwnedFd;

use skyarch_hypr::Instance;
use zbus::blocking::Connection;
use zbus::zvariant;

use super::area::Offered;
use super::taken::Pixels;
use crate::runs::Run;

const OBJECT: (&str, &str) = ("/ai/skyarch/Screenshots1", "ai.skyarch.Screenshots1");

/// The screens at one moment.
#[derive(Debug)]
pub struct Frozen {
    /// Each monitor's name and what it showed.
    pub screens: Vec<(String, Pixels)>,
    /// The windows on them, the topmost first.
    pub windows: Vec<Offered>,
    /// The monitor in use.
    pub focused: String,
}

/// Which screens are to be taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Which {
    /// The one in use alone.
    InUse,
    Named(String),
    All,
}

type Raw = (u32, u32, u32, bool, zvariant::OwnedFd);
type RawScreen = (String, u32, u32, u32, bool, zvariant::OwnedFd);

fn pixels((width, height, stride, bgr, memory): Raw, clear: bool) -> Result<Pixels, String> {
    let mut memory = File::from(OwnedFd::from(memory));
    let whole = u64::from(stride) * u64::from(height);
    let mut bytes = Vec::with_capacity(whole as usize);
    // The compositor's writing left it at the start, but who has it can move that.
    let read = memory
        .rewind()
        .and_then(|()| memory.take(whole).read_to_end(&mut bytes));
    read.map_err(|e| format!("the picture can't be read: {e}"))?;
    Pixels::new([width, height], stride, bgr, clear, bytes)
        .ok_or_else(|| "the picture isn't whole".to_owned())
}

fn call<B: serde::Serialize + zvariant::DynamicType>(
    method: &str,
    body: &B,
) -> Result<zbus::Message, String> {
    let said = |e: zbus::Error| match e {
        zbus::Error::MethodError(_, Some(detail), _) => detail,
        e => e.to_string(),
    };
    let connection = Connection::session().map_err(said)?;
    let (run, _) =
        Run::now(&connection).ok_or("the system agent is off, and it takes the pictures")?;
    run.call_at(&connection, OBJECT, method, body).map_err(said)
}

/// Takes the screens as they are now, and `with_windows` those on them. Waits for it.
pub fn freeze(which: &Which, with_windows: bool) -> Result<Frozen, String> {
    let monitors = Instance::find().and_then(|hyprland| hyprland.monitors());
    let monitors = monitors.map_err(|e| e.to_string())?;
    let focused = monitors.into_iter().find(|monitor| monitor.focused);
    let focused = focused.map(|monitor| monitor.name).unwrap_or_default();
    let only = match which {
        Which::InUse => &focused,
        Which::Named(name) => name,
        Which::All => "",
    };
    let answer = call("Freeze", &(only, with_windows))?;
    let (screens, windows): (Vec<RawScreen>, String) =
        answer.body().deserialize().map_err(|e| e.to_string())?;
    let screens = screens
        .into_iter()
        .map(|(name, width, height, stride, bgr, memory)| {
            Ok((name, pixels((width, height, stride, bgr, memory), false)?))
        });
    Ok(Frozen {
        screens: screens.collect::<Result<_, String>>()?,
        windows: serde_json::from_str(&windows).map_err(|e| e.to_string())?,
        focused,
    })
}

/// The user takes something, with a click or a key: the window with this address as it was then, or nothing more where
/// it is empty. The error says why it doesn't count.
pub fn take(window: &str, clicked: bool) -> Result<Option<Pixels>, String> {
    let answer = call("Take", &(window, clicked))?;
    let taken: Vec<Raw> = answer.body().deserialize().map_err(|e| e.to_string())?;
    let first = taken.into_iter().next();
    first.map(|raw| pixels(raw, true)).transpose()
}

/// The user has their picture, or wants none.
pub fn close() {
    if let Err(e) = call("Close", &()) {
        eprintln!("skyarch-shell: after a screenshot: {e}");
    }
}
