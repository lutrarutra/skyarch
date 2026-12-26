//! Closing what is open before the session ends, in the order that keeps the most (tried on 24 December 2026):
//!
//! - Every window is asked to close, as its close button would, and an app with something unsaved asks then
//!   (GNOME's Text Editor does, and a page in a browser). Nothing is ended that asks.
//! - Then the programs in [`WHOLE`] are asked to quit, with SIGTERM, as systemd would. Window by window they keep
//!   less: of Brave's three windows one came back, and it asks about each with more than one tab; Visual Studio
//!   Code asks whether to save each file. Asked to quit they keep all of it for the next start, Visual Studio Code
//!   also what isn't saved. They come last, so that they still run if the person changes their mind at another app.
//!
//! What is still open is waited for, however long, until the person goes on without it.

use std::time::{Duration, Instant};

use skyarch_hypr::Window;

/// Browsers of Chromium's kind, by their windows' classes. They quit without asking about a page that something was
/// typed on.
const BROWSERS: [&str; 9] = [
    "brave-browser",
    "com.brave.browser",
    "chromium",
    "org.chromium.chromium",
    "google-chrome",
    "com.google.chrome",
    "microsoft-edge",
    "com.microsoft.edge",
    "vivaldi-stable",
];
/// The others that keep what is open: Visual Studio Code and what is made from it.
const WHOLE: [&str; 7] = [
    "code",
    "com.visualstudio.code",
    "code-oss",
    "codium",
    "vscodium",
    "com.vscodium.codium",
    "cursor",
];

/// How long apps may take to close before the person is told which are left.
pub const PATIENCE: Duration = Duration::from_secs(4);
/// How long a program that was asked to quit is waited for where the person goes on anyway.
const QUITS: Duration = Duration::from_secs(5);

pub fn is_browser(window: &Window) -> bool {
    BROWSERS.contains(&window.class.to_lowercase().as_str())
}

/// Whether its program is asked to quit, and not the window to close. An X11 program says itself which process it
/// is, which in a sandbox is another one.
fn is_whole(window: &Window) -> bool {
    let class = window.class.to_lowercase();
    let known = is_browser(window) || WHOLE.contains(&class.as_str());
    known && !window.xwayland && window.pid > 1
}

/// What to do now.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// These are still open.
    Wait(Vec<Window>),
    /// Has these processes quit, and looks again.
    Quit(Vec<i64>),
    /// Nothing is in the way any more.
    Go,
}

#[derive(Debug)]
pub struct Ending {
    /// The shell's own process, whose windows go with it.
    me: i64,
    /// Since when the ones that are waited for are.
    since: Instant,
    quit: bool,
    /// The person goes on without waiting.
    anyway: bool,
}

impl Ending {
    pub fn new(me: i64, now: Instant) -> Ending {
        Ending {
            me,
            since: now,
            quit: false,
            anyway: false,
        }
    }

    /// The windows to be asked to close.
    pub fn to_close(&self, windows: &[Window]) -> Vec<Window> {
        self.split(windows).0
    }

    /// The person doesn't wait for what is still open.
    pub fn go_on(&mut self, now: Instant) {
        self.anyway = true;
        self.since = now;
    }

    pub fn step(&mut self, windows: &[Window], now: Instant) -> Step {
        let (asked, whole) = self.split(windows);
        if !asked.is_empty() && !self.anyway {
            return Step::Wait(asked);
        }
        if whole.is_empty() {
            return Step::Go;
        }
        if !self.quit {
            self.quit = true;
            self.since = now;
            let mut processes: Vec<i64> = whole.iter().map(|window| window.pid).collect();
            processes.sort_unstable();
            processes.dedup();
            return Step::Quit(processes);
        }
        if self.anyway && now.duration_since(self.since) >= QUITS {
            return Step::Go;
        }
        Step::Wait(whole)
    }

    /// Whether what is open has had its time, and the person is told.
    pub fn is_late(&self, now: Instant) -> bool {
        now.duration_since(self.since) >= PATIENCE
    }

    /// The windows that close by themselves, and those whose programs quit: all that such a process has.
    fn split(&self, windows: &[Window]) -> (Vec<Window>, Vec<Window>) {
        let whole: Vec<i64> = windows
            .iter()
            .filter(|w| is_whole(w))
            .map(|w| w.pid)
            .collect();
        let theirs = windows.iter().filter(|w| w.mapped && w.pid != self.me);
        theirs.cloned().partition(|w| !whole.contains(&w.pid))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn window(class: &str, pid: i64) -> Window {
        serde_json::from_value(json!({
            "address": format!("0x{pid}{}", class.len()), "mapped": true, "hidden": false, "at": [0, 0],
            "size": [800, 600], "workspace": { "id": 1, "name": "1" }, "floating": false, "monitor": 0,
            "class": class, "title": "", "initialClass": "", "initialTitle": "", "pid": pid,
            "xwayland": false, "fullscreen": 0, "focusHistoryID": 0,
        }))
        .unwrap()
    }

    const SOON: Duration = Duration::from_millis(100);

    #[test]
    fn windows_close_first_and_then_browsers_quit() {
        let start = Instant::now();
        let mut ending = Ending::new(9, start);
        let editor = window("org.gnome.TextEditor", 20);
        let brave = window("brave-browser", 30);
        // An installed page, and VS Code's question, are the same process's.
        let page = window("brave-abc-Default", 30);
        let code = window("com.visualstudio.code", 40);
        let ours = window("ai.skyarch.Shell", 9);
        let all = [
            editor.clone(),
            brave.clone(),
            page.clone(),
            code.clone(),
            ours.clone(),
        ];
        assert_eq!(ending.to_close(&all), all[..1]);
        assert_eq!(ending.step(&all, start), Step::Wait(vec![editor]));
        assert!(!ending.is_late(start + SOON) && ending.is_late(start + PATIENCE));
        // It was saved: only now are the others asked, and their time begins.
        let later = start + PATIENCE;
        let rest = [brave.clone(), page.clone(), code.clone(), ours.clone()];
        assert_eq!(ending.step(&rest, later), Step::Quit(vec![30, 40]));
        assert_eq!(
            ending.step(&rest, later),
            Step::Wait(vec![brave, page, code])
        );
        assert!(!ending.is_late(later + SOON));
        assert_eq!(ending.step(&[ours], later + SOON), Step::Go);
    }

    #[test]
    fn it_waits_until_the_person_goes_on_anyway() {
        let start = Instant::now();
        let mut ending = Ending::new(9, start);
        let all = [window("org.gnome.TextEditor", 20), window("chromium", 30)];
        let long = start + Duration::from_secs(3600);
        assert_eq!(ending.step(&all, long), Step::Wait(all[..1].to_vec()));
        ending.go_on(long);
        assert_eq!(ending.step(&all, long), Step::Quit(vec![30]));
        assert_eq!(
            ending.step(&all, long + SOON),
            Step::Wait(all[1..].to_vec())
        );
        assert_eq!(ending.step(&all, long + QUITS), Step::Go);
        assert_eq!(ending.step(&[], long), Step::Go);
    }

    #[test]
    fn an_x11_programs_word_for_its_process_isnt_taken() {
        let mut old = window("chromium", 2);
        old.xwayland = true;
        let ending = Ending::new(9, Instant::now());
        assert_eq!(ending.to_close(&[old.clone()]), [old]);
    }
}
