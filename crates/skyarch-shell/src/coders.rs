//! The developer agents in the person's own terminals, whoever started them, as the bar shows them: each main one as its own
//! logo on the workspace of its window, with a mark of how it stands (`sign`). Which there are and how they stand the
//! daemon tells (`ai.skyarch.CodingAgents1`); where their windows are, the shell knows itself. Without GTK.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::Value;
use skyarch_apps::coding;
use skyarch_hypr::{Address, Window};

use crate::sign::Sign;

/// Logos shown on a workspace before the rest fold into a "+N" of their own.
pub const SHOWN: usize = 3;

/// One that runs, as the daemon tells of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coder {
    pub pid: u32,
    /// `claude-code`.
    pub agent: String,
    /// `Claude Code`.
    pub name: String,
    pub sign: Sign,
    /// Something of its own runs in the background: a helper or a command.
    background: bool,
    /// And nothing else of it does, as its own turn is over and read.
    only_background: bool,
    /// Something of it runs, there or not.
    pub runs: bool,
    /// The window it is in; `None` where the daemon can't tell which of its terminal's it is.
    window: Option<Address>,
    /// The workspace that all of those are on then.
    workspace: Option<i64>,
    /// Its pane is the one that shows in the window.
    front: bool,
    /// Nothing but developer agents is in the window.
    alone: bool,
}

impl Coder {
    /// Those in the daemon's `Running`.
    pub fn list(running: &str) -> Vec<Coder> {
        let listed: Vec<Value> = serde_json::from_str(running).unwrap_or_default();
        let one = |of: &Value| {
            let agent = of["agent"].as_str()?;
            let background = of["background"] == true;
            let sign = match of["stands"].as_str()? {
                "waits" => Sign::Waits,
                "failed" => Sign::Failed,
                "done" => Sign::Unread,
                // Its own turn is over and read, but it isn't at rest.
                "ready" if background => Sign::Works,
                "works" => Sign::Works,
                "ready" => Sign::Ready,
                _ => Sign::Unknown,
            };
            let only_background = of["stands"] == "ready" && background;
            Some(Coder {
                pid: u32::try_from(of["pid"].as_u64()?).ok()?,
                name: of["name"].as_str()?.to_owned(),
                agent: agent.to_owned(),
                sign,
                background,
                only_background,
                runs: background || sign == Sign::Works,
                window: of["window"].as_str().and_then(|w| w.parse().ok()),
                workspace: of["workspace"].as_i64(),
                front: of["front"] == true,
                alone: of["alone"] == true,
            })
        };
        listed.iter().filter_map(one).collect()
    }

    /// How it stands, in words: all that the mark's colour and shape say.
    pub fn words(&self) -> &'static str {
        match (self.sign, self.background) {
            (Sign::Works, _) if self.only_background => "Still working in the background",
            (Sign::Works, true) => "Working, also in the background",
            (Sign::Waits, true) => "Waiting for your answer, still working in the background",
            (Sign::Failed, true) => "Stopped with an error, still working in the background",
            (Sign::Unread, true) => "Done, not read yet, still working in the background",
            (Sign::Waits, false) => "Waiting for your answer",
            (Sign::Failed, false) => "Stopped with an error",
            (Sign::Unread, false) => "Done, not read yet",
            (Sign::Works, false) => "Working",
            (Sign::Ready, _) => "Ready",
            (Sign::Unknown, _) => "Running, no more is known",
        }
    }

    /// [`Coder::words`] for a narrow column: the long ones in two lines, broken where the second part begins.
    pub fn lines(&self) -> String {
        /// As long as the longest that has one part only.
        const LONGEST: usize = 31;
        let words = self.words();
        match words.rsplit_once(", ") {
            Some((first, second)) if words.len() > LONGEST => format!("{first},\n{second}"),
            _ => words.to_owned(),
        }
    }

    /// The folder it works in, as people read it. Read when it is shown, and kept nowhere.
    pub fn folder(&self) -> Option<String> {
        let folder = std::fs::read_link(format!("/proc/{}/cwd", self.pid)).ok()?;
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        Some(coding::short(&folder, &home))
    }
}

/// One in the bar.
#[derive(Debug, Clone, PartialEq)]
pub struct Logo {
    pub coder: Coder,
    /// `None` where it isn't known.
    pub window: Option<Window>,
}

impl Logo {
    /// Its window was hidden, or closed a moment ago: it comes back with a click.
    pub fn is_away(&self) -> bool {
        self.window.as_ref().is_some_and(|w| w.workspace.is_away())
    }

    pub fn is_closing(&self) -> bool {
        (self.window.as_ref()).is_some_and(|w| w.workspace.is_closing())
    }

    /// The person is at it.
    pub fn focused(&self) -> bool {
        self.coder.front && self.window.as_ref().is_some_and(Window::has_focus)
    }

    /// What a click does, and how it stands: `Show Claude Code on workspace 2: Waiting for your answer`.
    pub fn spoken(&self, workspace: i64) -> String {
        let to = match self.window {
            Some(_) => format!("Show {} on workspace {workspace}", self.coder.name),
            None => format!("Go to workspace {workspace}, where {} is", self.coder.name),
        };
        let away = match (self.is_closing(), self.is_away()) {
            (true, _) => ", closed a moment ago",
            (false, true) => ", hidden",
            _ => "",
        };
        format!("{to}{away}: {}", self.coder.words())
    }
}

/// Whether a logo stands in for the app's icon of `window`, which has nothing but agents in it.
pub fn stands_in(coders: &[Coder], window: &Window) -> bool {
    let mut its = coders.iter().filter(|c| c.window == Some(window.address));
    its.any(|coder| coder.alone)
}

/// The logos on each workspace, in the order the agents started. `windows` are all there are, those just closed too.
/// One whose window is on a special workspace isn't in the bar, as no app there is.
pub fn logos(coders: &[Coder], windows: &[Window]) -> BTreeMap<i64, Vec<Logo>> {
    let mut all: BTreeMap<i64, Vec<Logo>> = BTreeMap::new();
    for coder in coders {
        let (id, window) = match coder.window {
            Some(address) => {
                let Some(window) = windows.iter().find(|w| w.address == address) else {
                    continue;
                };
                let on = &window.workspace;
                let from = on.hidden_from().or(on.closing_from());
                (from.unwrap_or(on.id), Some(window.clone()))
            }
            None => (coder.workspace.unwrap_or_default(), None),
        };
        if id > 0 {
            let coder = coder.clone();
            all.entry(id).or_default().push(Logo { coder, window });
        }
    }
    all
}

/// Those that show, and those behind "+N". Few stay where they are; of more, the most pressing are in front, and
/// the one the person is at always shows.
pub fn arranged(mut logos: Vec<Logo>) -> (Vec<Logo>, Vec<Logo>) {
    if logos.len() <= SHOWN {
        return (logos, Vec::new());
    }
    logos.sort_by_key(|logo| logo.coder.sign);
    if let Some(at) = logos.iter().position(Logo::focused)
        && at >= SHOWN
    {
        let focused = logos.remove(at);
        logos.insert(SHOWN - 1, focused);
    }
    let folded = logos.split_off(SHOWN);
    (logos, folded)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn window(address: u64, workspace: &str, focus: i64) -> Window {
        let id: i64 = workspace.parse().unwrap_or(-98);
        serde_json::from_value(json!({
            "address": format!("{address:#x}"), "mapped": true, "hidden": false, "at": [0, 0], "size": [9, 9],
            "workspace": { "id": id, "name": workspace }, "floating": false, "monitor": 0, "class": "kitty",
            "title": "x", "initialClass": "kitty", "initialTitle": "x", "pid": 1, "xwayland": false,
            "fullscreen": 0, "focusHistoryID": focus,
        }))
        .unwrap()
    }

    fn told(pid: u32, stands: &str, window: Option<&str>, workspace: Option<i64>) -> Value {
        json!({ "pid": pid, "agent": "codex", "name": "Codex", "stands": stands, "window": window, "workspace": workspace,
                "front": true, "alone": true })
    }

    #[test]
    fn what_the_daemon_tells_is_read() {
        let running = json!([
            told(7, "waits", Some("0xa"), None),
            told(8, "something new", None, Some(2)),
            { "pid": 9, "stands": "works" },
        ]);
        let coders = Coder::list(&running.to_string());
        assert_eq!(coders.len(), 2);
        assert_eq!(
            (coders[0].name.as_str(), coders[0].sign),
            ("Codex", Sign::Waits)
        );
        assert_eq!(
            (coders[1].sign, coders[1].workspace),
            (Sign::Unknown, Some(2))
        );
        assert!(Coder::list("").is_empty());
    }

    #[test]
    fn colour_shape_and_words_say_the_same() {
        let of = |stands: &str, background: bool| {
            let mut one = told(1, stands, None, Some(1));
            one["background"] = background.into();
            let one = Coder::list(&json!([one]).to_string()).remove(0);
            (one.sign, one.runs, one.words())
        };
        assert_eq!(of("works", false), (Sign::Works, true, "Working"));
        assert_eq!(
            of("done", false),
            (Sign::Unread, false, "Done, not read yet")
        );
        assert_eq!(of("ready", false), (Sign::Ready, false, "Ready"));
        assert!(!of("waits", false).1 && !of("failed", false).1);
        // Green only once nothing runs any more; what needs the person keeps its colour.
        assert_eq!(
            of("ready", true),
            (Sign::Works, true, "Still working in the background")
        );
        for (stands, sign) in [
            ("done", Sign::Unread),
            ("waits", Sign::Waits),
            ("failed", Sign::Failed),
        ] {
            let (is, runs, words) = of(stands, true);
            assert_eq!((is, runs), (sign, true));
            assert!(words.ends_with(", still working in the background"));
        }
    }

    #[test]
    fn long_words_have_two_lines_in_a_list() {
        let lines = |stands: &str, background: bool| {
            let mut one = told(1, stands, None, Some(1));
            one["background"] = background.into();
            Coder::list(&json!([one]).to_string()).remove(0).lines()
        };
        let more = "still working in the background";
        assert_eq!(
            lines("waits", true),
            format!("Waiting for your answer,\n{more}")
        );
        assert_eq!(
            lines("failed", true),
            format!("Stopped with an error,\n{more}")
        );
        assert_eq!(lines("done", true), format!("Done, not read yet,\n{more}"));
        assert_eq!(lines("done", false), "Done, not read yet");
        assert_eq!(lines("ready", true), "Still working in the background");
        assert_eq!(lines("works", true), "Working, also in the background");
        assert_eq!(lines("waits", false), "Waiting for your answer");
    }

    #[test]
    fn a_logo_is_where_its_window_was() {
        let running = json!([
            told(1, "ready", Some("0x1"), None),
            told(2, "ready", Some("0x2"), None),
            told(3, "ready", Some("0x3"), None),
            told(4, "ready", Some("0x4"), None),
            told(5, "ready", Some("0x5"), None),
            told(6, "ready", None, Some(3)),
        ]);
        let coders = Coder::list(&running.to_string());
        let windows = [
            window(1, "1", 0),
            window(2, "special:hidden-2-18000001", 3),
            window(3, "special:closing-2-18000002", 4),
            window(4, "special:magic", 5),
        ];
        let logos = logos(&coders, &windows);
        let pids = |id| -> Vec<u32> { logos[&id].iter().map(|l| l.coder.pid).collect() };
        assert_eq!(logos.keys().copied().collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!((pids(1), pids(2), pids(3)), (vec![1], vec![2, 3], vec![6]));
        assert!(logos[&1][0].focused() && !logos[&1][0].is_away());
        assert!(logos[&2].iter().all(Logo::is_away));
        assert_eq!(logos[&1][0].spoken(1), "Show Codex on workspace 1: Ready");
        assert_eq!(
            logos[&2][0].spoken(2),
            "Show Codex on workspace 2, hidden: Ready"
        );
        assert_eq!(
            logos[&2][1].spoken(2),
            "Show Codex on workspace 2, closed a moment ago: Ready"
        );
        assert_eq!(
            logos[&3][0].spoken(3),
            "Go to workspace 3, where Codex is: Ready"
        );
    }

    #[test]
    fn the_terminals_icon_goes_only_where_nothing_else_is_in_it() {
        let mut one = told(1, "ready", Some("0x1"), None);
        let stands =
            |one: &Value| stands_in(&Coder::list(&json!([one]).to_string()), &window(1, "1", 0));
        assert!(stands(&one));
        one["alone"] = false.into();
        assert!(!stands(&one));
        assert!(!stands(&told(1, "ready", None, Some(1))));
    }

    #[test]
    fn of_many_the_most_pressing_show_and_the_one_in_use() {
        let of = |all: &[(&str, i64)]| -> (Vec<u32>, Vec<u32>) {
            let running: Vec<Value> = (all.iter().zip(1..))
                .map(|((stands, _), pid)| told(pid, stands, Some(&format!("{pid:#x}")), None))
                .collect();
            let windows: Vec<Window> = (all.iter().zip(1..))
                .map(|((_, focus), pid)| window(pid, "1", *focus))
                .collect();
            let coders = Coder::list(&json!(running).to_string());
            let (shown, folded) = arranged(logos(&coders, &windows).remove(&1).unwrap());
            let pids = |logos: Vec<Logo>| logos.iter().map(|l| l.coder.pid).collect();
            (pids(shown), pids(folded))
        };
        // They don't change places while there is room.
        assert_eq!(of(&[("ready", 1), ("works", 2), ("waits", 3)]).0, [1, 2, 3]);
        let many = |focus| {
            [
                ("ready", focus),
                ("works", 1),
                ("waits", 2),
                ("done", 3),
                ("failed", 4),
            ]
        };
        assert_eq!(of(&many(9)), (vec![3, 5, 4], vec![2, 1]));
        assert_eq!(of(&many(0)), (vec![3, 5, 1], vec![4, 2]));
    }
}
