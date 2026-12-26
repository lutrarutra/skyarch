//! What the map of all workspaces holds, without GTK: the workspaces with their windows at their places, what the
//! agents do on each, and how it is all laid out.

use std::collections::{BTreeSet, HashSet};

use skyarch_hypr::{Address, Instance, Monitor, Window, Workspace, lua_string};
use skyarch_settings::app_icon::AppIcon;

use crate::runs::Id;
use crate::sign::Sign;
use crate::watch::{Agent, SKYARCH};

/// Between the tiles, in layout pixels: beside each other, and under each other.
pub const GAPS: [i32; 2] = [26, 28];
/// The narrowest tile at the usual text size.
const NARROWEST: f64 = 260.0;
/// How many tiles go beside each other, and how many once there are more than [`MANY`].
const BESIDE: usize = 3;
const BESIDE_OF_MANY: usize = 4;
const MANY: usize = 9;
/// The highest picture of a workspace, by its width: one of an upright screen is narrower instead.
const HIGHEST: f64 = 0.65;

/// What Hyprland has.
#[derive(Debug, Clone, Default)]
pub struct Desk {
    pub monitors: Vec<Monitor>,
    pub workspaces: Vec<Workspace>,
    pub windows: Vec<Window>,
}

impl Desk {
    /// As it is now; None when Hyprland doesn't say.
    pub fn read() -> Option<Desk> {
        let hyprland = Instance::find().ok()?;
        Some(Desk {
            monitors: hyprland.monitors().ok()?,
            workspaces: hyprland.workspaces().ok()?,
            windows: hyprland.windows().ok()?,
        })
    }

    /// The monitor the person is on.
    pub fn focused(&self) -> Option<&Monitor> {
        let mut monitors = self.monitors.iter().filter(|m| !m.disabled);
        monitors.clone().find(|m| m.focused).or(monitors.next())
    }

    /// The workspace the person is on.
    pub fn here(&self) -> i64 {
        self.focused().map_or(1, |m| m.active_workspace.id)
    }
}

/// How the work of an agent stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Works,
    /// It waits for the person's approval.
    Waits,
    Done,
    Failed,
    /// The person ended it.
    Stopped,
}

impl State {
    /// From the daemon's word. One this shell doesn't know may be of one that works.
    fn read(state: &str) -> State {
        match state {
            "asking" => State::Waits,
            "done" => State::Done,
            "failed" => State::Failed,
            "declined" | "stopped" => State::Stopped,
            _ => State::Works,
        }
    }

    fn ended(self) -> bool {
        !matches!(self, State::Works | State::Waits)
    }

    /// The mark, as in the bar: what ended is listed only until the person has seen it. None for what they stopped.
    pub fn sign(self) -> Option<Sign> {
        match self {
            State::Works => Some(Sign::Works),
            State::Waits => Some(Sign::Waits),
            State::Done => Some(Sign::Unread),
            State::Failed => Some(Sign::Failed),
            State::Stopped => None,
        }
    }

    pub fn class(self) -> &'static str {
        match self {
            State::Works => "works",
            State::Waits => "waits",
            State::Done => "done",
            State::Failed => "failed",
            State::Stopped => "stopped",
        }
    }
}

/// A request that an agent works on, or did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Work {
    pub id: Id,
    /// The request, in the person's words.
    pub goal: String,
    /// The agent's name.
    pub agent: String,
    pub state: State,
    /// What it does now, or how it ended, in words.
    pub step: String,
    /// The window it works in, and the workspace that was on then.
    pub window: Option<Address>,
    works_on: Option<i64>,
    /// The workspace it was asked on, by name.
    asked_on: String,
}

impl Work {
    /// The workspace it belongs to: of the window it works in, wherever that is by now, else where it last
    /// worked, else where it was asked. None when that has no number.
    pub fn space(&self, windows: &[Window]) -> Option<i64> {
        let window = self
            .window
            .and_then(|at| windows.iter().find(|w| w.address == at));
        window
            .map(|w| w.workspace.hidden_from().unwrap_or(w.workspace.id))
            .filter(|id| *id > 0)
            .or(self.works_on)
            .or_else(|| self.asked_on.parse().ok())
            .filter(|id| *id > 0)
    }
}

/// The agents' work: what runs, and what ended until the person was where it was done.
#[derive(Debug, Default)]
pub struct Works {
    list: Vec<Work>,
    /// Those that ended and the person has seen, while the daemon still tells of them.
    seen: HashSet<Id>,
}

impl Works {
    pub fn list(&self) -> &[Work] {
        &self.list
    }

    /// What the daemon says now; `step` gives what a request does, in words, where its chat knows.
    pub fn told(&mut self, agent: &Agent, step: impl Fn(Id) -> Option<String>) {
        self.seen.retain(|id| agent.works.contains_key(id));
        // It forgets what ended after a while, and here that stays until it was seen.
        self.list
            .retain(|work| work.state.ended() || agent.works.contains_key(&work.id));
        for (id, told) in &agent.works {
            if self.seen.contains(id) {
                continue;
            }
            let approval = agent.approvals.iter().any(|a| a.request == Some(*id));
            // The daemon says of both that it asks.
            let waits = approval || State::read(&told.state) == State::Waits;
            let state = match State::read(&told.state) {
                State::Works if waits => State::Waits,
                state => state,
            };
            let doing = || {
                let progress = agent.progress.get(id).cloned();
                progress.or_else(|| step(*id))
            };
            let work = Work {
                id: *id,
                goal: told.goal.replace('\n', " "),
                agent: agent_name(agent, told.agent.as_deref()),
                state,
                step: match state {
                    State::Works => doing().unwrap_or_else(|| "Working…".into()),
                    State::Waits if approval => "Waiting for your approval".into(),
                    State::Waits => "Waiting for you".into(),
                    State::Done => "Done".into(),
                    State::Failed => "Failed".into(),
                    State::Stopped => "Stopped".into(),
                },
                window: told.window,
                works_on: told.works_on,
                asked_on: told.asked_on.clone(),
            };
            match self.list.iter_mut().find(|work| work.id == *id) {
                Some(known) => *known = work,
                None => self.list.push(work),
            }
        }
    }

    /// The person is on workspace `here`: what ended there is seen.
    pub fn visited(&mut self, here: i64, windows: &[Window]) {
        self.sees(|work| work.space(windows).is_none_or(|space| space == here));
    }

    /// The map closed: what the person stopped there needs no telling.
    pub fn closed(&mut self) {
        self.sees(|work| work.state == State::Stopped);
    }

    fn sees(&mut self, which: impl Fn(&Work) -> bool) {
        let seen = &mut self.seen;
        self.list.retain(|work| {
            let sees = work.state.ended() && which(work);
            if sees {
                seen.insert(work.id);
            }
            !sees
        });
    }

    /// How many work, and how many wait for the person.
    pub fn counts(&self) -> (usize, usize) {
        let count = |state| self.list.iter().filter(|work| work.state == state).count();
        (count(State::Works), count(State::Waits))
    }
}

fn agent_name(agent: &Agent, id: Option<&str>) -> String {
    match id {
        // Not settled yet.
        None => String::new(),
        Some(SKYARCH) => SKYARCH.to_owned(),
        Some(id) => agent
            .agents
            .iter()
            .find(|a| a.id == id)
            .map_or_else(|| "Another agent".into(), |a| a.name.clone()),
    }
}

/// A workspace on the map.
#[derive(Debug, Clone, PartialEq)]
pub struct Space {
    pub id: i64,
    /// The size of its monitor, in layout pixels.
    pub shape: [i32; 2],
    /// The person is on it.
    pub here: bool,
    /// Another monitor shows it, by its name.
    pub on: Option<String>,
    /// Its apps, by name, in the order their first windows opened.
    pub apps: Vec<String>,
    /// Its windows, those over others last.
    pub windows: Vec<Shown>,
    pub works: Vec<Work>,
}

impl Space {
    /// Something there waits for the person.
    pub fn waits(&self) -> bool {
        self.works.iter().any(|work| work.state == State::Waits)
    }

    pub fn apps_said(&self) -> String {
        match self.apps.is_empty() {
            true => "Empty".into(),
            false => self.apps.join(", "),
        }
    }
}

/// A window on the map.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    pub address: Address,
    pub app: App,
    pub title: String,
    /// Left, top, width and height, as shares of its monitor's.
    pub place: [f64; 4],
    /// An agent works in it.
    pub works: bool,
}

/// What app a window is of.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct App {
    pub name: String,
    pub icon: AppIcon,
}

/// The workspaces, by number: those there are, and those that something is done on. `app` tells whose a window is.
/// Special and named ones have no number, and aren't on the map, as in the bar.
pub fn spaces(desk: &Desk, works: &[Work], app: impl Fn(&Window) -> App) -> Vec<Space> {
    let windows: Vec<&Window> = desk.windows.iter().filter(|w| w.mapped).collect();
    let here = desk.here();
    let of = |work: &Work| work.space(&desk.windows).unwrap_or(here);
    let monitors = || desk.monitors.iter().filter(|m| !m.disabled);
    let ids: BTreeSet<i64> = (desk.workspaces.iter().map(|w| w.id))
        .chain(monitors().map(|m| m.active_workspace.id))
        .chain(windows.iter().map(|w| w.workspace.id))
        .chain(works.iter().map(of))
        .filter(|id| *id > 0)
        .collect();
    ids.into_iter()
        .filter_map(|id| {
            let its = desk.workspaces.iter().find(|w| w.id == id);
            let shows = monitors().find(|m| m.active_workspace.id == id);
            let monitor = shows
                .or_else(|| monitors().find(|m| its.is_some_and(|w| w.monitor == m.name)))
                .or(desk.focused())?;
            let there = || windows.iter().filter(|w| w.workspace.id == id);
            let mut apps: Vec<String> = Vec::new();
            for window in there() {
                let name = app(window).name;
                if !name.is_empty() && !apps.contains(&name) {
                    apps.push(name);
                }
            }
            let mut drawn: Vec<&&Window> = there().filter(|w| !w.hidden).collect();
            // As Hyprland draws them: floating over tiled, then by when they had the focus.
            drawn.sort_by_key(|w| {
                let never = w.focus_history_id < 0;
                (w.floating, !never, -w.focus_history_id)
            });
            let in_window = |window: &Window| {
                let mut works = works.iter().filter(|work| work.state == State::Works);
                works.any(|work| work.window == Some(window.address))
            };
            let shape = size(monitor);
            Some(Space {
                id,
                shape,
                here: id == here,
                on: shows.filter(|_| id != here).map(|m| m.name.clone()),
                apps,
                windows: drawn
                    .into_iter()
                    .map(|window| Shown {
                        address: window.address,
                        app: app(window),
                        title: window.title.clone(),
                        place: place(window, [monitor.x, monitor.y], shape),
                        works: in_window(window),
                    })
                    .collect(),
                works: works.iter().filter(|w| of(w) == id).cloned().collect(),
            })
        })
        .collect()
}

/// The number of a new workspace: right of all others.
pub fn new_space(spaces: &[Space]) -> i64 {
    spaces.iter().map(|space| space.id).max().unwrap_or(0) + 1
}

/// How large `monitor` is in layout pixels.
fn size(monitor: &Monitor) -> [i32; 2] {
    let layout = |pixels: u32| (f64::from(pixels) / monitor.scale.max(0.1)).round() as i32;
    let (width, height) = (layout(monitor.width).max(1), layout(monitor.height).max(1));
    // Hyprland gives them as the panel has them: on its side the other way round.
    match monitor.transform % 2 {
        0 => [width, height],
        _ => [height, width],
    }
}

/// Where `window` is on a monitor at `at` of this `shape`.
fn place(window: &Window, at: [i32; 2], shape: [i32; 2]) -> [f64; 4] {
    let share = |pixels: i32, of: i32| f64::from(pixels) / f64::from(of);
    [
        share(window.at[0] - at[0], shape[0]),
        share(window.at[1] - at[1], shape[1]),
        share(window.size[0], shape[0]),
        share(window.size[1], shape[1]),
    ]
}

/// How the tiles are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sheet {
    pub columns: usize,
    /// The width of a tile, and the height of the pictures' row.
    pub width: i32,
    pub height: i32,
}

impl Sheet {
    /// For these `spaces` and the tile of a new one in this `width`, `text` being how large the text is.
    pub fn of(spaces: &[Space], width: i32, text: f64) -> Sheet {
        let tiles = spaces.len() + 1;
        let most = if tiles > MANY { BESIDE_OF_MANY } else { BESIDE };
        let gap = f64::from(GAPS[0]);
        let fit = (f64::from(width) + gap) / (NARROWEST * text.max(1.0) + gap);
        let columns = most.min(fit as usize).max(1);
        let gaps = GAPS[0] * (columns as i32 - 1);
        let tile = ((width - gaps) / columns as i32).max(1);
        let highest = spaces
            .iter()
            .map(|space| f64::from(space.shape[1]) / f64::from(space.shape[0]))
            .fold(0.0, f64::max)
            .min(HIGHEST);
        Sheet {
            columns,
            width: tile,
            height: (f64::from(tile) * highest).round().max(1.0) as i32,
        }
    }

    /// How large the picture of a workspace with a monitor of this `shape` is.
    pub fn picture(&self, shape: [i32; 2]) -> [i32; 2] {
        let [width, height] = shape.map(f64::from);
        let scale = (f64::from(self.width) / width).min(f64::from(self.height) / height);
        [width, height].map(|side| (side * scale).round().max(1.0) as i32)
    }

    /// Where a window at `place` is in a picture of this `size`: left, top, width, height.
    pub fn window(size: [i32; 2], place: [f64; 4]) -> [i32; 4] {
        let [width, height] = size.map(f64::from);
        let edge = |share: f64, of: f64| (share * of).round() as i32;
        let [left, top] = [edge(place[0], width), edge(place[1], height)];
        let right = edge(place[0] + place[2], width);
        let bottom = edge(place[1] + place[3], height);
        [left, top, (right - left).max(1), (bottom - top).max(1)]
    }
}

/// An arrow key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrow {
    Left,
    Right,
    Up,
    Down,
}

/// The tile that `arrow` leads to from tile `from`, of `count` in so many `columns`: itself where there is none.
/// Down from above a gap in the last row leads to the last tile.
pub fn step(from: usize, arrow: Arrow, columns: usize, count: usize) -> usize {
    let last = count.saturating_sub(1);
    let to = match arrow {
        Arrow::Left => from.saturating_sub(1),
        Arrow::Right => from + 1,
        Arrow::Up => from.checked_sub(columns).unwrap_or(from),
        Arrow::Down if from / columns == last / columns => from,
        Arrow::Down => from + columns,
    };
    to.min(last)
}

/// Hyprland's way to workspace `id`, on whichever monitor that is.
pub fn go(id: i64) -> String {
    format!(
        "hl.dsp.focus({{ workspace = {} }})",
        lua_string(&id.to_string())
    )
}

/// The same for `window` to workspace `id`, without the person going along.
pub fn bring(window: Address, id: i64) -> String {
    format!(
        "hl.dsp.window.move({{ workspace = {}, follow = false, window = {} }})",
        lua_string(&id.to_string()),
        lua_string(&format!("address:{window}"))
    )
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::runs::nth;
    use crate::watch::{AgentOption, Approval, Worked};
    use serde_json::json;

    pub fn monitor(name: &str, x: i32, workspace: i64, focused: bool) -> Monitor {
        serde_json::from_value(json!({
            "id": x, "name": name, "description": "", "width": 1920, "height": 1200,
            "refreshRate": 60.0, "x": x, "y": 0, "scale": 1.0, "transform": 0, "focused": focused,
            "disabled": false, "activeWorkspace": { "id": workspace, "name": workspace.to_string() },
            "specialWorkspace": { "id": 0, "name": "" },
        }))
        .unwrap()
    }

    pub fn workspace(id: i64, monitor: &str) -> Workspace {
        serde_json::from_value(json!({
            "id": id, "name": id.to_string(), "monitor": monitor, "monitorID": 0, "windows": 1,
            "hasfullscreen": false,
        }))
        .unwrap()
    }

    /// A window of `class` on `workspace`, at this place; `focus` counts from the one that has it.
    pub fn window(address: u64, class: &str, workspace: i64, at: [i32; 4], focus: i64) -> Window {
        serde_json::from_value(json!({
            "address": format!("{address:#x}"), "mapped": true, "hidden": false,
            "at": [at[0], at[1]], "size": [at[2], at[3]],
            "workspace": { "id": workspace, "name": workspace.to_string() },
            "floating": false, "monitor": 0, "class": class, "title": format!("{class}'s title"),
            "initialClass": class, "initialTitle": class, "pid": 100 + address, "xwayland": false,
            "fullscreen": 0, "focusHistoryID": focus, "stableId": "",
        }))
        .unwrap()
    }

    pub fn desk() -> Desk {
        Desk {
            monitors: vec![monitor("DP-1", 0, 1, true), monitor("DP-2", 1920, 4, false)],
            workspaces: vec![
                workspace(2, "DP-1"),
                workspace(1, "DP-1"),
                workspace(4, "DP-2"),
                workspace(-98, "DP-1"),
            ],
            windows: vec![
                window(0x10, "firefox", 1, [0, 0, 960, 1200], 0),
                window(0x20, "kitty", 1, [960, 0, 960, 1200], 2),
                window(0x30, "kitty", 2, [0, 300, 1920, 900], 1),
                window(0x40, "imv", 4, [1920, 0, 960, 600], 3),
                window(0x50, "notes", -98, [0, 0, 960, 600], 4),
            ],
        }
    }

    pub fn told(state: &str, window: Option<u64>, on: Option<i64>, asked_on: &str) -> Worked {
        Worked {
            goal: "Run the tests".into(),
            state: state.into(),
            agent: Some("codex".into()),
            window: window.map(Address),
            works_on: on,
            asked_on: asked_on.into(),
        }
    }

    pub fn agent(works: impl IntoIterator<Item = (u32, Worked)>) -> Agent {
        Agent {
            works: works.into_iter().map(|(n, work)| (nth(n), work)).collect(),
            agents: vec![AgentOption {
                id: "codex".into(),
                name: "Codex".into(),
                ..AgentOption::default()
            }],
            ..Agent::default()
        }
    }

    pub fn approval(request: u32) -> Approval {
        Approval {
            id: nth(100),
            tier: 1,
            action: "Click".into(),
            target: String::new(),
            why: String::new(),
            detail: String::new(),
            facts: Vec::new(),
            script: String::new(),
            command: String::new(),
            wider: String::new(),
            again: String::new(),
            request: Some(nth(request)),
            workspace: "1".into(),
            goal: String::new(),
            timed: false,
            practice: false,
        }
    }

    fn works(agent: &Agent) -> Works {
        let mut works = Works::default();
        works.told(agent, |_| None);
        works
    }

    fn named(window: &Window) -> App {
        App {
            name: window.class.clone(),
            icon: AppIcon::default(),
        }
    }

    #[test]
    fn the_workspaces_are_there_with_their_windows_at_their_places() {
        let spaces = spaces(&desk(), &[], named);
        let ids: Vec<i64> = spaces.iter().map(|s| s.id).collect();
        assert_eq!(ids, [1, 2, 4], "the special one has no number");
        assert_eq!(new_space(&spaces), 5);
        assert!(spaces[0].here && spaces[0].on.is_none());
        assert!(!spaces[2].here);
        assert_eq!(spaces[2].on.as_deref(), Some("DP-2"));
        assert_eq!(spaces[0].apps_said(), "firefox, kitty");
        // The one with the focus is drawn last.
        assert_eq!(spaces[0].windows[1].address, Address(0x10));
        assert_eq!(spaces[0].windows[0].place, [0.5, 0.0, 0.5, 1.0]);
        assert_eq!(spaces[1].windows[0].place, [0.0, 0.25, 1.0, 0.75]);
        // On its own monitor, not where that is in the layout.
        assert_eq!(spaces[2].windows[0].place, [0.0, 0.0, 0.5, 0.5]);
    }

    #[test]
    fn a_floating_window_is_over_the_others_and_a_hidden_tab_isnt_drawn() {
        let mut desk = desk();
        desk.windows[1].floating = true;
        desk.windows[2].hidden = true;
        let spaces = spaces(&desk, &[], named);
        assert_eq!(spaces[0].windows[1].address, Address(0x20));
        assert!(spaces[1].windows.is_empty());
        assert_eq!(spaces[1].apps_said(), "kitty", "it is there all the same");
    }

    #[test]
    fn an_empty_desktop_has_the_workspace_one_is_on() {
        let desk = Desk {
            monitors: vec![monitor("DP-1", 0, 3, true)],
            ..Desk::default()
        };
        let spaces = spaces(&desk, &[], named);
        assert_eq!(spaces.len(), 1);
        assert_eq!((spaces[0].id, spaces[0].apps_said()), (3, "Empty".into()));
    }

    #[test]
    fn an_agent_belongs_to_the_workspace_of_the_window_it_works_in() {
        let on = |told: Worked, desk: &Desk| {
            let works = works(&agent([(1, told)]));
            let spaces = spaces(desk, works.list(), named);
            let space = spaces.iter().find(|s| !s.works.is_empty()).unwrap();
            let windows = space.windows.iter().filter(|w| w.works);
            (space.id, windows.map(|w| w.address.0).collect::<Vec<_>>())
        };
        let mut desk = desk();
        assert_eq!(on(told("acting", None, None, "2"), &desk), (2, vec![]));
        assert_eq!(on(told("acting", None, Some(4), "2"), &desk), (4, vec![]));
        let works_in = told("acting", Some(0x30), Some(2), "1");
        assert_eq!(on(works_in.clone(), &desk), (2, vec![0x30]));
        // Also while the person has hidden that.
        let mut away = desk.clone();
        away.windows[2].workspace =
            serde_json::from_value(json!({ "name": "special:hidden-4-1" })).unwrap();
        assert_eq!(on(works_in.clone(), &away), (4, vec![]));
        // It goes with its window, and stays when that closes.
        desk.windows[2].workspace.id = 1;
        assert_eq!(on(works_in.clone(), &desk), (1, vec![0x30]));
        desk.windows.remove(2);
        assert_eq!(on(works_in, &desk), (2, vec![]));
        // One without a number, and one that nothing is on yet.
        assert_eq!(
            on(told("acting", Some(0x50), None, "3"), &desk),
            (3, vec![])
        );
        assert_eq!(
            on(told("acting", None, None, "special:x"), &desk),
            (1, vec![])
        );
        assert_eq!(on(told("acting", None, Some(9), "1"), &desk), (9, vec![]));
    }

    #[test]
    fn an_agents_work_is_said_in_words() {
        let mut now = agent([
            (1, told("acting", None, None, "1")),
            (2, told("acting", None, None, "1")),
            (3, told("asking", None, None, "2")),
            (4, told("thinking", None, None, "2")),
            (5, told("failed", None, None, "2")),
        ]);
        now.approvals = vec![approval(2)];
        now.progress.insert(nth(4), "Installing GIMP: 40%".into());
        let mut works = Works::default();
        works.told(&now, |id| (id == nth(1)).then(|| "Opened Firefox".into()));
        let said: Vec<(State, &str)> = works
            .list()
            .iter()
            .map(|w| (w.state, w.step.as_str()))
            .collect();
        assert_eq!(
            said,
            [
                (State::Works, "Opened Firefox"),
                (State::Waits, "Waiting for your approval"),
                // The daemon's word alone: the approval isn't told yet, or it is a question.
                (State::Waits, "Waiting for you"),
                (State::Works, "Installing GIMP: 40%"),
                (State::Failed, "Failed"),
            ]
        );
        assert_eq!(works.counts(), (2, 2));
        assert_eq!(works.list()[0].agent, "Codex");
        let spaces = spaces(&desk(), works.list(), named);
        assert!(spaces[0].waits() && spaces[1].waits() && !spaces[2].waits());
    }

    #[test]
    fn what_is_done_stays_until_the_person_was_there() {
        let windows = desk().windows;
        let done = agent([(1, told("done", Some(0x30), Some(2), "1"))]);
        let mut works = works(&done);
        works.visited(1, &windows);
        assert_eq!(
            works.list()[0].step,
            "Done",
            "it was asked here, and done elsewhere"
        );
        // The daemon has forgotten it by now.
        works.told(&agent([]), |_| None);
        assert_eq!(works.list().len(), 1);
        works.visited(2, &windows);
        assert!(works.list().is_empty());
        // Still told of, it doesn't come back.
        let mut works = self::works(&done);
        works.visited(2, &windows);
        works.told(&done, |_| None);
        assert!(works.list().is_empty());
    }

    #[test]
    fn what_works_is_not_over_as_the_person_comes() {
        let mut works = works(&agent([(1, told("acting", None, None, "1"))]));
        works.visited(1, &[]);
        works.closed();
        assert_eq!(works.list().len(), 1);
        // The daemon has gone, and what ran with it.
        works.told(&Agent::default(), |_| None);
        assert!(works.list().is_empty());
    }

    #[test]
    fn what_the_person_stopped_goes_with_the_map() {
        let stopped = told("stopped", None, None, "2");
        let mut works = works(&agent([(1, stopped), (2, told("done", None, None, "2"))]));
        assert_eq!(works.list()[0].step, "Stopped");
        works.closed();
        assert_eq!(works.list().len(), 1);
        assert_eq!(works.list()[0].state, State::Done);
    }

    /// So many workspaces of a monitor of this shape.
    fn many(count: usize, shape: [i32; 2]) -> Vec<Space> {
        let space = |id| Space {
            id: id as i64,
            shape,
            here: false,
            on: None,
            apps: Vec::new(),
            windows: Vec::new(),
            works: Vec::new(),
        };
        (1..=count).map(space).collect()
    }

    #[test]
    fn the_tiles_fit_beside_each_other() {
        let screen = [1920, 1200];
        let columns = |count, width, text| Sheet::of(&many(count, screen), width, text).columns;
        assert_eq!([1, 2, 8].map(|count| columns(count, 1600, 1.0)), [3; 3]);
        assert_eq!(columns(9, 1600, 1.0), 4, "with the new one there are ten");
        // Large text takes more room, and there is always one.
        assert_eq!(columns(9, 1000, 1.5), 2);
        assert_eq!(columns(3, 200, 2.0), 1);
        for (count, width) in [(3, 1600), (12, 1600), (3, 777), (1, 300)] {
            let sheet = Sheet::of(&many(count, screen), width, 1.0);
            let all = sheet.width * sheet.columns as i32 + GAPS[0] * (sheet.columns as i32 - 1);
            assert!(all <= width && all > width - 4, "{sheet:?} in {width}");
            // Its height is a whole number of pixels, so one may be missing.
            assert!(sheet.width - sheet.picture(screen)[0] <= 1, "{sheet:?}");
        }
    }

    #[test]
    fn an_upright_screens_workspace_is_narrower_and_not_higher() {
        let sheet = Sheet::of(&many(1, [1200, 1920]), 1000, 1.0);
        let [width, height] = sheet.picture([1200, 1920]);
        assert_eq!(height, sheet.height);
        assert!(f64::from(height) <= f64::from(sheet.width) * HIGHEST + 1.0);
        assert!((f64::from(width) / f64::from(height) - 0.625).abs() < 0.01);
        let mut on_its_side = monitor("DP-1", 0, 1, true);
        on_its_side.transform = 1;
        assert_eq!(size(&on_its_side), [1200, 1920]);
    }

    #[test]
    fn windows_beside_each_other_are_so_on_the_map() {
        let left = Sheet::window([333, 208], [0.0, 0.0, 0.5, 1.0]);
        let right = Sheet::window([333, 208], [0.5, 0.0, 0.5, 1.0]);
        assert_eq!(left[0] + left[2], right[0]);
        assert_eq!(right[0] + right[2], 333);
        assert_eq!(
            Sheet::window([333, 208], [0.0, 0.0, 0.0001, 0.0001])[2..],
            [1, 1]
        );
    }

    #[test]
    fn the_arrows_lead_from_tile_to_tile() {
        // Three beside each other, and five in all.
        let step = |from, arrow| step(from, arrow, 3, 5);
        assert_eq!(step(0, Arrow::Right), 1);
        assert_eq!(step(2, Arrow::Right), 3, "on to the next row");
        assert_eq!(step(4, Arrow::Right), 4);
        assert_eq!(step(0, Arrow::Left), 0);
        assert_eq!(step(1, Arrow::Down), 4);
        assert_eq!(step(2, Arrow::Down), 4, "over the gap");
        assert_eq!(step(3, Arrow::Down), 3);
        assert_eq!(step(4, Arrow::Up), 1);
        assert_eq!(step(1, Arrow::Up), 1);
    }

    #[test]
    fn a_window_is_moved_without_the_person() {
        assert_eq!(go(3), r#"hl.dsp.focus({ workspace = "3" })"#);
        assert_eq!(
            bring(Address(0x55e3), 5),
            r#"hl.dsp.window.move({ workspace = "5", follow = false, window = "address:0x55e3" })"#
        );
    }
}
