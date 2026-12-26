//! `skyarch-open-link ADDRESS`: the default app for links in a skyarch session. It opens the address in the
//! person's browser, on the workspace where the link was clicked, and is gone.
//!
//! Whatever fails here, the link opens in the browser as it would without skyarch. It starts the browser
//! itself and never asks for "the default app", so it can't come back to itself. No address is printed: the
//! journal keeps what is.

use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode, Stdio};

use skyarch_apps::{App, Apps};
use skyarch_hypr::{Address, Instance, Opening, Window, lua_string, present};
use skyarch_links::{Family, For, Kinds, Way, address, in_new_window, own_windows, touch, way};

type Error = Box<dyn std::error::Error>;

fn main() -> ExitCode {
    skyarch_own::hand_over("skyarch-open-link");
    let mut links = std::env::args().skip(1);
    let (Some(link), None) = (links.next(), links.next()) else {
        eprintln!("usage: skyarch-open-link ADDRESS");
        return ExitCode::FAILURE;
    };
    let Some(link) = address(&link) else {
        eprintln!("skyarch-open-link: only http and https addresses are opened");
        return ExitCode::FAILURE;
    };
    let scheme = link.split(':').next().unwrap_or("https");
    let apps = Apps::load();
    let browser = apps
        .default_for(&format!("x-scheme-handler/{scheme}"))
        .or_else(|| apps.default_for("text/html"));
    let Some(browser) = browser else {
        eprintln!("skyarch-open-link: no web browser is installed");
        return ExitCode::FAILURE;
    };
    let how = prepare(browser, &link).unwrap_or_else(|e| {
        eprintln!("skyarch-open-link: the link opens wherever the browser is: {e}");
        Start::plain(browser, &link)
    });
    match how.start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("skyarch-open-link: {} didn't start: {e}", browser.id);
            ExitCode::FAILURE
        }
    }
}

/// The browser's command, once everything is ready for it.
struct Start {
    command: Vec<String>,
    /// Without the token of the click, which would bring what opens to the person.
    behind: bool,
}

impl Start {
    fn plain(browser: &App, link: &str) -> Start {
        Start {
            command: browser.arguments_for(link, &[]),
            behind: false,
        }
    }

    fn start(&self) -> std::io::Result<()> {
        let (program, arguments) = self
            .command
            .split_first()
            .ok_or(std::io::ErrorKind::NotFound)?;
        let mut command = Command::new(program);
        // A browser prints addresses too; and Ctrl+C in the terminal of the link isn't for it.
        command
            .args(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        if self.behind {
            command.env_remove("XDG_ACTIVATION_TOKEN");
            command.env_remove("DESKTOP_STARTUP_ID");
        }
        command.spawn().map(drop)
    }
}

/// Makes the browser's window here the one that takes the link, or has its next one open here.
fn prepare(browser: &App, link: &str) -> Result<Start, Error> {
    let hyprland = Instance::find()?;
    let windows = hyprland.windows()?;
    let here = present(&hyprland.monitors()?).ok_or("no workspace is shown")?;
    let (place, opener) = match asked_from(&windows, &ancestors(), &here) {
        Some(place) => (place, For::Behind),
        None => (here, For::Person),
    };
    let active = hyprland.active_window()?.map(|w| w.address);
    let mut kinds = Kinds::new(browser);
    let own = own_windows(browser, windows);
    let mut way = way(
        Family::of(browser),
        &own,
        &place,
        active,
        opener,
        |_| true,
        |w| kinds.ordinary(w),
    );
    if let Way::Tab { window, touch: on } = way
        && let Err(e) = lead(&hyprland, window, on, opener)
    {
        // It closed just now, or the screen is locked.
        eprintln!("skyarch-open-link: a new window instead of a tab: {e}");
        way = Way::Window;
    }
    let behind = opener == For::Behind;
    let command = match way {
        Way::Tab { .. } | Way::Start => None,
        Way::Window => in_new_window(browser, link),
    };
    if !matches!(way, Way::Tab { .. }) {
        hyprland.opens(&Opening {
            workspace: place,
            classes: browser.own_classes(),
            behind,
            ..Opening::default()
        })?;
    }
    Ok(Start {
        command: command.unwrap_or_else(|| browser.arguments_for(link, &[])),
        behind,
    })
}

/// Has the browser take `window` for the one that was active last.
fn lead(
    hyprland: &Instance,
    window: Address,
    on: Option<Address>,
    opener: For,
) -> Result<(), skyarch_hypr::Error> {
    if opener == For::Person {
        let window = lua_string(&format!("address:{window}"));
        hyprland.dispatch(&format!("hl.dsp.focus({{ window = {window} }})"))?;
    }
    let Some(on) = on else { return Ok(()) };
    // The key is evdev's reserved number 0.
    let on = lua_string(&format!("address:{on}"));
    touch(|| {
        hyprland.dispatch(&format!(
            "hl.dsp.send_key_state({{ mods = \"\", key = \"code:8\", state = \"up\", window = {on} }})"
        ))
    })
}

/// The workspace of the window that this link comes from, if that is another than the one the person is on: a
/// command in a terminal they left, or one they clicked in and went on. A click hands the link on through
/// programs without a window often, which says nothing.
fn asked_from(windows: &[Window], ancestors: &[u32], here: &str) -> Option<String> {
    let its = |w: &&Window| u32::try_from(w.pid).is_ok_and(|pid| ancestors.contains(&pid));
    let mut places: Vec<String> = windows
        .iter()
        .filter(|w| w.mapped)
        .filter(its)
        .filter_map(|w| w.workspace.rule())
        .collect();
    places.sort();
    places.dedup();
    match places.as_slice() {
        [place] if place != here => Some(place.clone()),
        _ => None,
    }
}

/// The processes that started this one.
fn ancestors() -> Vec<u32> {
    let mut line = Vec::new();
    let mut pid = std::os::unix::process::parent_id();
    while pid > 1 && line.len() < 32 {
        line.push(pid);
        pid = parent(pid).unwrap_or(0);
    }
    line
}

fn parent(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The program's name, in brackets, may have anything in it.
    let after = stat.rsplit_once(") ")?.1;
    after.split(' ').nth(1)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_from_a_window_elsewhere_belongs_there() {
        let text = include_str!("../../skyarch-hypr/tests/fixtures/hyprland-0.57.2/clients.json");
        let all: Vec<Window> = serde_json::from_str(text).unwrap();
        let window = |pid: i64, id: i64, name: &str| {
            let mut window = all[0].clone();
            (window.pid, window.mapped) = (pid, true);
            (window.workspace.id, window.workspace.name) = (id, name.into());
            window
        };
        let windows = [
            window(5, 2, "2"),
            window(6, 3, "3"),
            window(6, 1, "1"),
            window(7, 0, "special:hidden-4-18"),
        ];
        let from = |line: &[u32]| asked_from(&windows, line, "1");
        assert_eq!(from(&[90, 5, 1]).as_deref(), Some("2"));
        assert_eq!(asked_from(&windows, &[5], "2"), None);
        // A program with windows here and elsewhere: which it was isn't known.
        assert_eq!(from(&[6]), None);
        assert_eq!(from(&[7]).as_deref(), Some("4"));
        assert_eq!(from(&[90]), None);
    }

    #[test]
    fn the_line_of_processes_ends() {
        let line = ancestors();
        assert!(!line.is_empty() && !line.contains(&1), "{line:?}");
        assert_eq!(parent(std::process::id()), line.first().copied());
    }
}
