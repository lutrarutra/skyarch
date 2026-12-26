//! Which window of the browser takes a link: one on the workspace where it was clicked, or a new one there.
//!
//! Browsers take a link in the window that was active last, wherever that is, and none lets it be named. So the
//! window here is made that one first ([`Way::Tab`]). Where that isn't sure, or it is a private window, a
//! pop-up or one of several profiles, the link gets a window of its own here: `--new-window`, which Chromium's
//! browsers and Firefox do in the profile used last and never in a private window.
//!
//! `skyarch-open-link` does it for every application, as the default app for links; skyarchd for the agent's
//! `open`. An address is data: only `http` and `https` ([`address`]), no shell, and in no message or log.

mod kinds;

use skyarch_apps::App;
use skyarch_hypr::{Address, Window};

pub use kinds::Kinds;

/// Browsers whose behaviour is known, by a word of their desktop file ID or program: they take
/// `--new-window` before an address.
const CHROMIUM: [&str; 9] = [
    "chromium", "chrome", "brave", "vivaldi", "edge", "opera", "thorium", "helium", "cromite",
];
const FIREFOX: [&str; 7] = [
    "firefox",
    "librewolf",
    "floorp",
    "waterfox",
    "icecat",
    "zen",
    "mullvad",
];

/// The kind of browser an app is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Chromium,
    Firefox,
    /// Any other: what it does with a link isn't known.
    Other,
}

impl Family {
    pub fn of(app: &App) -> Family {
        let names = std::iter::once(app.id.trim_end_matches(".desktop").to_lowercase())
            .chain(app.startup_wm_class.iter().map(|c| c.to_lowercase()));
        let names: Vec<String> = names.collect();
        let has = |known: &[&str]| {
            let words = names
                .iter()
                .flat_map(|n| n.split(|c: char| !c.is_alphanumeric()));
            words.into_iter().any(|word| known.contains(&word))
        };
        if has(&FIREFOX) {
            Family::Firefox
        } else if has(&CHROMIUM) {
            Family::Chromium
        } else {
            Family::Other
        }
    }
}

/// `link` as an address to hand on, if it is one of the web: what can't be in one (spaces, control
/// characters) is written as `%20`. It begins with its scheme, so no program takes it for an option.
pub fn address(link: &str) -> Option<String> {
    let link = link.trim();
    let (scheme, rest) = link.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https") || rest.is_empty() {
        return None;
    }
    let mut address = format!("{scheme}://");
    for c in rest.chars() {
        if c.is_control() || c.is_whitespace() {
            let mut bytes = [0; 4];
            for byte in c.encode_utf8(&mut bytes).bytes() {
                address += &format!("%{byte:02X}");
            }
        } else {
            address.push(c);
        }
    }
    Some(address)
}

/// How a link comes to the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// In a new tab of this window.
    Tab {
        window: Address,
        /// The keyboard has to be on this window for a moment before ([`touch`]), or the browser takes another
        /// for the one that was active last.
        touch: Option<Address>,
    },
    /// In a new window.
    Window,
    /// The browser isn't running: it is started with the link.
    Start,
}

/// Who opens the link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum For {
    /// The person, who is on that workspace: the window gets the focus.
    Person,
    /// The agent, or a program on a workspace that the person isn't on: their focus stays.
    Behind,
}

/// The way for a link to the workspace `place` (as window rules name it), with the browser's own `windows`
/// ([`own_windows`]) and the window that has the focus. `free` says whether a window may be used at all,
/// `ordinary` whether it takes links: not a private one, a pop-up, or one of several profiles.
pub fn way(
    family: Family,
    windows: &[Window],
    place: &str,
    active: Option<Address>,
    opener: For,
    free: impl Fn(&Window) -> bool,
    mut ordinary: impl FnMut(&Window) -> bool,
) -> Way {
    if windows.is_empty() {
        return Way::Start;
    }
    // Two instances (another profile, another folder of settings): the link goes to one of them, and no
    // telling which.
    if windows.iter().any(|w| w.pid != windows[0].pid) {
        return Way::Window;
    }
    let mut here: Vec<&Window> = windows
        .iter()
        .filter(|w| {
            w.workspace.hidden_from().is_none() && w.workspace.rule().as_deref() == Some(place)
        })
        .filter(|w| free(w))
        .collect();
    here.sort_by_key(|w| w.focus_history_id);
    // The only one has no other for the link to go to. If it is private the browser opens a window for it, which
    // is here only if the person is.
    if let ([window], [_]) = (here.as_slice(), windows)
        && (opener == For::Person || ordinary(window))
    {
        return Way::Tab {
            window: window.address,
            touch: None,
        };
    }
    let Some(window) = here.into_iter().find(|w| ordinary(w)) else {
        return Way::Window;
    };
    let has_focus = active == Some(window.address);
    // Chromium's browsers don't notice the first focus of a window that opened out of sight. It is the active one
    // then only if no other was since it opened.
    if opener == For::Person
        && family == Family::Chromium
        && window.is_unseen()
        && !window.is_latest()
    {
        return Way::Window;
    }
    let touch = if has_focus {
        // One that opened since without the focus counts as active for the browser: this one has to get the
        // keyboard anew. That does for Firefox. To Chromium's browsers it changes nothing, or for the worse.
        let mut newer = windows.iter().filter(|w| number(w) > number(window));
        if family == Family::Firefox {
            newer.max_by_key(|w| number(w))
        } else if newer.any(Window::is_unseen) {
            return Way::Window;
        } else {
            None
        }
    } else if opener == For::Person {
        None
    } else if windows.iter().any(|w| active == Some(w.address)) {
        // The person is in another window of the browser, which stays the active one.
        return Way::Window;
    } else {
        Some(window)
    };
    if touch.is_some_and(|w| w.xwayland) {
        return Way::Window;
    }
    Way::Tab {
        window: window.address,
        touch: touch.map(|w| w.address),
    }
}

/// The way for the agent's next page into `mine`, a window that it had the browser open before, without the person's
/// focus: `None` where the page could go to another one. `windows` are the browser's own, and `keyed` says whether
/// the keyboard was put on one of them since, which Hyprland doesn't tell in [`Window::is_latest`].
pub fn again(
    mine: &Window,
    windows: &[Window],
    place: &str,
    active: Option<Address>,
    keyed: bool,
) -> Option<Way> {
    let there = mine.workspace.hidden_from().is_none()
        && mine.workspace.rule().as_deref() == Some(place)
        && windows.iter().all(|w| w.pid == mine.pid);
    let touch = if windows.len() == 1 || mine.is_latest() && !keyed {
        None
    } else if mine.xwayland || windows.iter().any(|w| active == Some(w.address)) {
        // The person is in a window of the browser and has been since: that is the one it takes links to.
        return None;
    } else {
        Some(mine.address)
    };
    there.then_some(Way::Tab {
        window: mine.address,
        touch,
    })
}

/// Hyprland counts windows as they open.
fn number(window: &Window) -> u64 {
    u64::from_str_radix(&window.stable_id, 16).unwrap_or(0)
}

/// The windows of `browser` that its command line leads to: of its class (an installed web app has one of its
/// own), and not of an instance with settings or a profile of its own.
pub fn own_windows(browser: &App, windows: Vec<Window>) -> Vec<Window> {
    let classes = browser.own_classes();
    let mut apart = std::collections::HashMap::new();
    let mut is_apart = |pid: i64| {
        *apart.entry(pid).or_insert_with(|| {
            let line = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            has_own_settings(&line)
        })
    };
    let own = |w: &Window| w.mapped && classes.contains(&w.class.to_lowercase());
    let mut windows: Vec<Window> = windows.into_iter().filter(own).collect();
    let browsers_own = browser.arguments_for("", &[]).join("\0");
    if !has_own_settings(browsers_own.as_bytes()) {
        windows.retain(|w| !is_apart(w.pid));
    }
    windows
}

/// Whether a command line (its arguments with a zero byte between) starts a browser apart from the usual one.
fn has_own_settings(line: &[u8]) -> bool {
    const APART: [&[u8]; 5] = [
        b"user-data-dir",
        b"profile",
        b"P",
        b"no-remote",
        b"new-instance",
    ];
    line.split(|b| *b == 0).skip(1).any(|argument| {
        let Some(option) = argument.strip_prefix(b"-") else {
            return false;
        };
        let option = option.strip_prefix(b"-").unwrap_or(option);
        let name = option.split(|b| *b == b'=').next();
        name.is_some_and(|name| APART.contains(&name))
    })
}

/// The command that opens `address` in a new window of `browser`; `None` where no way is known.
pub fn in_new_window(browser: &App, address: &str) -> Option<Vec<String>> {
    match Family::of(browser) {
        Family::Chromium | Family::Firefox => {
            Some(browser.arguments_for(address, &["--new-window"]))
        }
        Family::Other => browser.new_window_for(address),
    }
}

/// Has the keyboard on the window at `address` for a moment and back, for the browser to know which was active
/// last. The key is only let go of, and no layout has it. Twice, as a browser may take the coming and going at
/// once for nothing.
pub fn touch(
    mut once: impl FnMut() -> Result<(), skyarch_hypr::Error>,
) -> Result<(), skyarch_hypr::Error> {
    const BETWEEN: std::time::Duration = std::time::Duration::from_millis(50);
    once()?;
    std::thread::sleep(BETWEEN);
    once()?;
    std::thread::sleep(BETWEEN);
    Ok(())
}

#[cfg(test)]
mod tests;
