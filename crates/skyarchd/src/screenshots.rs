//! The screen as it is at one moment, for the user's own screenshots (the shell's `screenshot.rs`): each monitor whole,
//! and each window on it alone, also where something covers it.
//!
//! The daemon takes them as it is the only program of skyarch's that may capture, and gives them to nobody but the shell
//! that systemd runs (`bus/screenshots.rs`). Nothing is left out that the user sees: their chats and skyarch's cards are in
//! it, as they are who takes it. What Hyprland keeps out of captures (`no_screen_share`) stays out, and nothing is taken
//! on a locked screen. The shell's own layers for this ([`SCREENSHOT`]) are waited for until they are gone.
//!
//! The pictures stay in the memory the compositor wrote them to, which the shell is handed: a screen is 30 MB. The
//! windows are taken right after the screens, on a thread that ends with them, so that nobody waits for them but who
//! picks one.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use skyarch_hypr::{Address, Instance, Monitor, SCREENSHOT, Window};
use skyarch_wayland::{Layout, Session, Shared};

use crate::away::Locked;
use crate::desktop::{Error, identifier_for, shown};

/// How long the shell's own layers may take to go.
const GONE_WITHIN: Duration = Duration::from_secs(1);
const LOOK: Duration = Duration::from_millis(4);
/// How long a monitor may take to give its picture: one that is off gives none.
const SCREEN_WITHIN: Duration = Duration::from_secs(1);
/// And a window, whose program may hang.
const WINDOW_WITHIN: Duration = Duration::from_millis(500);
/// When the pointer shows again if nobody saw to it.
const POINTER_BACK: Duration = Duration::from_secs(2);
/// How long the windows are kept for the user to pick one: the shell may have ended meanwhile.
const KEPT: Duration = Duration::from_secs(300);

/// A monitor's picture.
#[derive(Debug)]
pub struct Screen {
    pub name: String,
    pub picture: Shared,
}

/// What takes them: a handle, which clones share.
#[derive(Debug, Clone)]
pub struct Screens(Arc<Inner>);

#[derive(Debug)]
struct Inner {
    hyprland: Instance,
    locked: Locked,
    frozen: Mutex<Option<Arc<Frozen>>>,
}

/// The moment that was taken last, until the user has their picture.
#[derive(Debug)]
struct Frozen {
    since: Instant,
    windows: Mutex<Windows>,
    changed: Condvar,
}

#[derive(Debug, Default)]
struct Windows {
    taken: HashMap<Address, Shared>,
    /// All that could be taken are.
    done: bool,
    /// Nobody wants them any more.
    closed: bool,
}

impl Frozen {
    fn windows(&self) -> MutexGuard<'_, Windows> {
        self.windows.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The picture of `window`, once: waits until it is taken, or can't be.
    fn window(&self, window: Address) -> Option<Shared> {
        let waits = |windows: &mut Windows| {
            !windows.taken.contains_key(&window) && !windows.done && !windows.closed
        };
        let mut windows = self
            .changed
            .wait_while(self.windows(), waits)
            .unwrap_or_else(PoisonError::into_inner);
        windows.taken.remove(&window)
    }

    fn close(&self) {
        let mut windows = self.windows();
        windows.closed = true;
        windows.taken.clear();
        drop(windows);
        self.changed.notify_all();
    }
}

impl Screens {
    pub fn new(hyprland: Instance, locked: Locked) -> Screens {
        Screens(Arc::new(Inner {
            hyprland,
            locked,
            frozen: Mutex::default(),
        }))
    }

    /// Takes the monitor with the name `only`, or all of them, and `with_windows` those in sight too, one by one
    /// afterwards. Says which windows these are, for the shell: a JSON list, the topmost first.
    pub fn freeze(&self, only: &str, with_windows: bool) -> Result<(Vec<Screen>, String), Error> {
        self.close();
        self.in_sight()?;
        self.make_way()?;
        let hyprland = &self.0.hyprland;
        let monitors: Vec<Monitor> = hyprland
            .monitors()?
            .into_iter()
            .filter(|m| !m.disabled && !m.mirrors() && (only.is_empty() || m.name == only))
            .collect();
        let windows = match with_windows {
            true => self.offered(&hyprland.windows()?, &monitors),
            false => Vec::new(),
        };
        let display = hyprland
            .wayland_display()
            .ok_or("Hyprland's lock file names no Wayland display")?;
        // It only looks: no key is pressed over this connection, and one let go of that nobody pressed (`stir`).
        let mut session = Session::connect(Some(display), Layout::from_keys([]))?;
        let hidden = self.hide_pointer(&mut session);
        let screens = pictures_of(&mut session, &monitors);
        if hidden {
            self.show_pointer(&mut session);
        }
        let screens = screens?;
        if screens.is_empty() {
            return Err("no screen gave a picture".into());
        }
        // It may have been locked meanwhile, and the pictures show that.
        self.in_sight()?;
        let list: Vec<Value> = windows.iter().map(Offered::told).collect();
        let frozen = Arc::new(Frozen {
            since: Instant::now(),
            windows: Mutex::default(),
            changed: Condvar::new(),
        });
        *self.frozen() = Some(frozen.clone());
        if !windows.is_empty() {
            let windows = windows.into_iter().map(|offered| offered.window).collect();
            thread::Builder::new()
                .name("screenshot".into())
                .spawn(move || keep(&frozen, session, windows))?;
        }
        Ok((screens, json!(list).to_string()))
    }

    /// The picture of a window as it was then, or none where `window` is none: the user takes something else. Refused
    /// where the agent used the pointer since (`agents`, for how long ago), as the click may be the agent's own, and
    /// on a locked screen.
    pub fn take(
        &self,
        window: Option<Address>,
        agents: impl FnOnce(Duration) -> bool,
    ) -> Result<Option<Shared>, Error> {
        self.in_sight()?;
        let frozen = self.frozen().clone();
        let frozen = frozen.ok_or("that was too long ago: take it again")?;
        if agents(frozen.since.elapsed()) {
            return Err("the agent has just used the pointer itself: try again".into());
        }
        let Some(window) = window else {
            return Ok(None);
        };
        let taken = frozen.window(window);
        self.in_sight()?;
        match taken {
            Some(picture) => Ok(Some(picture)),
            None => Err("that window gives no picture".into()),
        }
    }

    /// The user has their picture, or wants none.
    pub fn close(&self) {
        let frozen = self.frozen().take();
        if let Some(frozen) = frozen {
            frozen.close();
        }
    }

    fn frozen(&self) -> MutexGuard<'_, Option<Arc<Frozen>>> {
        self.0.frozen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn in_sight(&self) -> Result<(), Error> {
        self.0.locked.refuses_now(&self.0.hyprland, false)
    }

    /// Waits until none of the shell's own layers for this is there. They go without fading (`skyarch.lua`).
    fn make_way(&self) -> Result<(), Error> {
        let end = Instant::now() + GONE_WITHIN;
        while (self.0.hyprland.layers()?.iter()).any(|l| l.namespace.starts_with(SCREENSHOT)) {
            if Instant::now() >= end {
                return Err("the last screenshot is still on the screen".into());
            }
            thread::sleep(LOOK);
        }
        Ok(())
    }

    /// Has the pointer not drawn, and says whether it was. Hyprland leaves it out of a capture only where the display
    /// draws it by itself, which a MacBook's and a virtual machine's don't. It shows again by itself, should this
    /// process end before [`Screens::show_pointer`].
    fn hide_pointer(&self, session: &mut Session) -> bool {
        let hyprland = &self.0.hyprland;
        if hyprland.option_number("cursor:invisible").unwrap_or(1.0) != 0.0 {
            return false;
        }
        let hide = format!(
            "{} hl.timer(function() {} end, {{ timeout = {}, type = \"oneshot\" }})",
            pointer(false),
            pointer(true),
            POINTER_BACK.as_millis(),
        );
        // It would do so by itself, but only twice a second.
        let hidden = hyprland.eval(&hide).map_err(Error::from);
        let hidden = hidden.and_then(|()| session.stir().map_err(Error::from));
        if let Err(e) = &hidden {
            eprintln!("skyarchd: the pointer may be in the screenshot: {e}");
        }
        true
    }

    fn show_pointer(&self, session: &mut Session) {
        let shown = self.0.hyprland.eval(&pointer(true)).map_err(Error::from);
        if let Err(e) = shown.and_then(|()| session.stir().map_err(Error::from)) {
            eprintln!("skyarchd: the pointer shows again later: {e}");
        }
    }

    /// Those of the `windows` that can be picked, the topmost first.
    fn offered(&self, windows: &[Window], monitors: &[Monitor]) -> Vec<Offered> {
        let property = |window: &Window, name| {
            let said = self.0.hyprland.window_property(window.address, name);
            said.unwrap_or_default()
        };
        in_sight(windows, monitors)
            .into_iter()
            .filter(|window| !is_on(&property(window, "no_screen_share")))
            .map(|window| Offered {
                rounding: match window.fullscreen {
                    2 => 0.0,
                    _ => number(&property(window, "rounding")),
                },
                window: window.clone(),
            })
            .collect()
    }
}

/// Lua that has Hyprland draw the pointer, or not.
fn pointer(shown: bool) -> String {
    format!("hl.config({{ cursor = {{ invisible = {} }} }})", !shown)
}

/// The `monitors` as they are now, those that give a picture.
fn pictures_of(session: &mut Session, monitors: &[Monitor]) -> Result<Vec<Screen>, Error> {
    let mut screens = Vec::new();
    for monitor in monitors {
        let mut capture = session.capture(&monitor.name, false)?;
        let end = Instant::now() + SCREEN_WITHIN;
        if let Some(picture) = session.next_shared(&mut capture, Some(end))? {
            let name = monitor.name.clone();
            screens.push(Screen { name, picture });
        }
    }
    Ok(screens)
}

/// A window that the user can pick.
#[derive(Debug)]
struct Offered {
    window: Window,
    /// The radius of its corners, in layout pixels.
    rounding: f64,
}

impl Offered {
    fn told(&self) -> Value {
        let window = &self.window;
        json!({
            "address": window.address.to_string(),
            "at": window.at,
            "size": window.size,
            "class": window.class,
            "title": window.title,
            "rounding": self.rounding,
        })
    }
}

/// The windows that the `monitors` show, the topmost first: those of a special workspace, then the floating ones, then the
/// tiles. What a window that has all of its workspace to itself hides isn't there, nor a hidden window.
fn in_sight<'w>(windows: &'w [Window], monitors: &[Monitor]) -> Vec<&'w Window> {
    let there = |w: &&Window| w.mapped && shown(w, monitors);
    // Over a full one are those floating windows that came to the front after it.
    let hidden = |window: &Window| {
        windows.iter().filter(there).any(|full| {
            full.fullscreen > 0
                && full.address != window.address
                && full.workspace.name == window.workspace.name
                && !(window.floating && window.focus_history_id < full.focus_history_id)
        })
    };
    let mut seen: Vec<&Window> = windows
        .iter()
        .filter(there)
        .filter(|w| !hidden(w))
        .collect();
    seen.sort_by_key(|w| {
        let special = w.workspace.name.starts_with("special:");
        (!special, !w.floating, w.focus_history_id)
    });
    seen
}

/// Whether Hyprland says that a property is on.
fn is_on(said: &str) -> bool {
    said.split_whitespace()
        .any(|word| word == "true" || word == "1")
}

/// The number that Hyprland says a property is.
fn number(said: &str) -> f64 {
    let mut words = said.split_whitespace();
    words.find_map(|word| word.parse().ok()).unwrap_or(0.0)
}

/// Takes the `windows` one after the other, and keeps them until they aren't wanted any more.
fn keep(frozen: &Frozen, mut session: Session, windows: Vec<Window>) {
    for window in windows {
        let taken = picture_of(&mut session, &window).unwrap_or_else(|e| {
            eprintln!("skyarchd: a window for a screenshot: {e}");
            None
        });
        let mut windows = frozen.windows();
        if windows.closed {
            return;
        }
        if let Some(taken) = taken {
            windows.taken.insert(window.address, taken);
        }
        drop(windows);
        frozen.changed.notify_all();
    }
    drop(session);
    let mut windows = frozen.windows();
    windows.done = true;
    frozen.changed.notify_all();
    let (mut windows, _) = frozen
        .changed
        .wait_timeout_while(windows, KEPT, |windows| !windows.closed)
        .unwrap_or_else(PoisonError::into_inner);
    windows.taken.clear();
}

/// One window alone, as Hyprland draws it for a capture: nothing over it or behind it, and square.
fn picture_of(session: &mut Session, window: &Window) -> Result<Option<Shared>, Error> {
    let toplevels = session.toplevels()?;
    let identifier = identifier_for(window, &toplevels)
        .ok_or("the compositor doesn't let that window be captured")?;
    let mut capture = session.capture_window(&identifier, false)?.keep_clear();
    let end = Instant::now() + WINDOW_WITHIN;
    Ok(session.next_shared(&mut capture, Some(end))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(address: &str, focus: i64) -> Window {
        serde_json::from_value(json!({
            "address": address, "mapped": true, "hidden": false, "at": [0, 0], "size": [800, 600],
            "workspace": { "id": 1, "name": "1" }, "floating": false, "monitor": 0, "class": "kitty",
            "title": "", "initialClass": "", "initialTitle": "", "pid": 1, "xwayland": false,
            "fullscreen": 0, "focusHistoryID": focus,
        }))
        .unwrap()
    }

    #[test]
    fn the_topmost_window_comes_first_and_none_that_isnt_seen() {
        let monitors: [Monitor; 1] = [serde_json::from_value(json!({
            "id": 0, "name": "eDP-1", "description": "", "make": "", "model": "", "serial": "",
            "width": 1920, "height": 1080, "refreshRate": 60.0, "x": 0, "y": 0, "scale": 1.0,
            "transform": 0, "focused": true, "dpmsStatus": true, "disabled": false,
            "mirrorOf": "none", "vrr": false, "availableModes": [], "reserved": [0, 0, 0, 0],
            "activeWorkspace": { "id": 1, "name": "1" }, "specialWorkspace": { "id": 0, "name": "" },
        }))
        .unwrap()];
        let mut tile = window("0x1", 1);
        let mut floats = window("0x2", 3);
        let mut other = window("0x3", 0);
        let mut tab = window("0x4", 2);
        other.workspace.id = 9;
        other.workspace.name = "9".into();
        floats.floating = true;
        tab.hidden = true;
        let all = [tile.clone(), floats.clone(), other, tab];
        let names = |windows: &[Window]| -> Vec<u64> {
            let seen = in_sight(windows, &monitors);
            seen.iter().map(|w| w.address.0).collect()
        };
        assert_eq!(names(&all), [2, 1]);
        // A tile that has the workspace to itself hides what was in front before it.
        tile.fullscreen = 1;
        assert_eq!(names(&[tile.clone(), floats.clone()]), [1]);
        floats.focus_history_id = 0;
        assert_eq!(names(&[tile, floats]), [2, 1]);
    }

    #[test]
    fn properties_are_read_as_hyprland_writes_them() {
        assert!(is_on("true") && is_on("no_screen_share: true") && is_on("1"));
        assert!(!is_on("false") && !is_on("") && !is_on("prop not found"));
        assert_eq!(number("12"), 12.0);
        assert_eq!(number("prop not found"), 0.0);
    }

    #[test]
    fn a_window_is_waited_for_until_it_is_taken_or_cant_be() {
        let frozen = Arc::new(Frozen {
            since: Instant::now(),
            windows: Mutex::default(),
            changed: Condvar::new(),
        });
        let waiting = frozen.clone();
        let waits = thread::spawn(move || waiting.window(Address(1)).is_some());
        frozen.windows().done = true;
        frozen.changed.notify_all();
        assert!(!waits.join().unwrap());
        frozen.close();
        assert!(frozen.window(Address(1)).is_none());
    }
}
