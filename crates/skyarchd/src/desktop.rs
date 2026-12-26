//! The desktop as the daemon holds it: Hyprland, a Wayland session with the virtual keyboard and
//! pointer, and a capture session per monitor that holds the last frame it took.
//!
//! Frames are taken when needed (a screenshot, an observation, waiting for the screen to settle),
//! not continuously: each is a full copy of the screen, and an application that repaints without
//! changing anything would otherwise cost a fifth of a core while the agent idles.
//!
//! One thread holds it at a time, through the seat (`seat.rs`): the desktop thread between
//! requests, and each running request in turn. Requests reach it through [`Desktop::handle`].

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use crate::arranging::{self, Arranged};
use crate::away::Locked;
use crate::card::Asked;
use crate::settings::{self, Settings};
use crate::shortcuts;
use serde_json::{Value, json};
use skyarch_a11y::Node;
use skyarch_apps::{App, Apps};
use skyarch_hypr::{
    AGENT_POINTER, Address, Bind, Deed, Event, EventStream, Instance, KeyboardLayout, Layer,
    Monitor, Pointed, Under, Window, Workspace, WorkspaceRef, lua_string, passes_through,
};
use skyarch_links::{Family, For, Way};
use skyarch_skills::SkillKind;
use skyarch_system::accent;
use skyarch_tools::control::Call;
use skyarch_tools::grammar::{Going, going_to};
use skyarch_tools::{Action, MAX_WORKSPACE, MouseButton, Point};
use skyarch_wayland::{
    Button, Capture, Frame, KeyCombo, Keysym, Layout, LayoutBox, LayoutNames, Level, Modifiers,
    Rect, Session, Settled, Toplevel, Unused, keysym_for_char,
};

use crate::bus::agent_points;
use crate::chats::{Chats, Stopped};
use crate::controls::Control;
use crate::entries::{self, Unagreed};
use crate::kitty::{Asks, Kitty, Pane, Reader};
use crate::left::{self, Left};
use crate::line::Line;
use crate::own::{self, Area, Covers, Layout as Desk, Own, is_shells};
use crate::pointed::{self, InTheWay, Trails};
use crate::policy::{is_sessions_shell, is_shell};
use crate::processes;
use crate::qt;
use crate::startup;
use crate::stops;

/// The layout the session types for, from Hyprland's keyboard options.
pub fn compile(keyboard: &KeyboardLayout) -> Result<Layout, Error> {
    if let Some(file) = &keyboard.file {
        return Err(format!("input:kb_file ({file}) is not supported yet; use kb_layout").into());
    }
    Ok(Layout::compile(&LayoutNames {
        rules: keyboard.rules.clone(),
        model: keyboard.model.clone(),
        layout: keyboard.layout.clone(),
        variant: keyboard.variant.clone(),
        options: keyboard.options.clone(),
    })?)
}

/// The window class of skyarch's shell (its pinned chats).
pub const SHELL_CLASS: &str = "ai.skyarch.Shell";

/// A boxed error with a message for the client.
pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// How long the screen must be still to count as settled. Shorter than half a blink of a text
/// cursor (500 ms in kitty and GTK), which would otherwise never let the screen settle.
const QUIET: Duration = Duration::from_millis(300);
/// The longest a launch or screenshot waits for the screen to settle.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest a look waits when nothing was done since the screen last settled: what moves then
/// is not the agent's doing (a page's animation, a video), and waiting longer won't still it.
const LOOK_TIMEOUT: Duration = Duration::from_secs(1);
/// The longest a launch waits for the window.
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(30);
/// How long one that has a window already may take to open another, and how long after it answered with that one:
/// it asked for the focus, or has it.
const ANOTHER_WITHIN: Duration = Duration::from_secs(5);
const ANSWERED: Duration = Duration::from_millis(1500);
/// How long one that has a single window may take to show in it what it was started for.
const COMES_UP: Duration = Duration::from_secs(1);
/// How long after its splash screen has closed an application may take to open its window.
const AFTER_SPLASH: Duration = Duration::from_secs(3);
/// How long a screenshot waits for a frame of a screen that changed since the last one.
const FRAME_WAIT: Duration = Duration::from_millis(100);
/// The longest a picture waits for skyarch's own surfaces to be gone from it, which closed or moved
/// just before. What isn't by then stays covered.
const CLEAR_TIMEOUT: Duration = Duration::from_millis(1500);
/// How long a hidden window may take to draw after it is woken, and how long it is still then: an
/// application may draw what it missed in more than one step.
const WAKE_TIMEOUT: Duration = Duration::from_secs(1);
const WAKE_QUIET: Duration = Duration::from_millis(100);
/// The pause after each typed character: fast enough to type "hello world" in under 100 ms, slow
/// enough that the kill switch stops a long text part way.
const KEY_DELAY: Duration = Duration::from_millis(5);

/// Said to an agent that may only see one workspace, when the monitor doesn't show that any more.
const GONE_ELSEWHERE: &str =
    "not done: your terminal's workspace isn't on the screen any more: observe again";
/// Why text and keys go nowhere.
pub const NO_WINDOW: &str = "there is no window to send keys to: they go to an application, never to \
                         the desktop's own shortcuts";

/// How long a workspace may take to be shown once Hyprland was told to go there.
const SHOWN_WITHIN: Duration = Duration::from_secs(1);
/// How long a window may take to close before it counts as still open: it may be asking something, or
/// writing a file.
const CLOSES_WITHIN: Duration = Duration::from_secs(3);
/// Why a window of another workspace isn't closed.
const NOT_SEEN: &str = "not done: that window is on another workspace and you haven't seen it: switch to \
                        it and look at it first";
/// Why a window isn't closed that has the address of one that was looked at.
const ANOTHER: &str = "not done: that window isn't one of those last looked at, or another has its \
                       place by now: look at what is there now, then pick the one you mean";
/// The keys that close a window on other desktops. Sent to a window, many applications do nothing with
/// them, as they leave that to the desktop.
const CLOSE_KEYS: &str = "alt+f4";

/// What the agent sees: the focused monitor, scaled down, and the windows on it.
#[derive(Debug)]
pub struct Observation {
    /// The screenshot as PNG.
    pub png: Vec<u8>,
    /// Its size.
    pub width: u32,
    /// Its size.
    pub height: u32,
    /// The monitor it shows.
    pub monitor: Monitor,
    /// The windows on the monitor's workspace.
    pub windows: Vec<Window>,
    /// Those on other workspaces, the numbered ones first. Of them the agent is told what they are, and
    /// can go there; it sees no more of one until it does.
    pub elsewhere: Vec<Window>,
    /// What it is told of a page of skyarch's settings that is open and that only the user uses ([`settings_told`]).
    pub settings: Option<String>,
    /// The window the agent works in, which may be on another workspace.
    pub agent: Option<Address>,
    /// When the picture is of the agent's window alone, as it is while its workspace isn't
    /// shown: where that window is, in layout coordinates (x, y, width, height).
    pub view: Option<[i32; 4]>,
    /// Whether that window can be clicked in all the same ([`Desktop::clicks_unseen`]).
    pub clicks: bool,
    /// Whether the screen was still when it was taken.
    pub settled: bool,
    /// How long waiting for the screen to settle took.
    pub settle_ms: u64,
    /// The changes it waited for: when (after the wait began) and where, in buffer pixels.
    pub changes: Vec<(Duration, Rect)>,
    /// How long scaling and PNG encoding took.
    pub encode_ms: u64,
    /// The areas of the screenshot, in its pixels, where skyarch's own surfaces are covered
    /// (own.rs).
    pub covered: Vec<Rect>,
    /// Whether one of them is the conversation card.
    pub card: bool,
}

impl Observation {
    /// Where a `window` of it is on its workspace, in a few words; nothing of one on a workspace of another monitor
    /// but whether it is maximized or hidden.
    pub fn place(&self, window: &Window) -> String {
        let all: Vec<Window> = self.listed().cloned().collect();
        arranging::place_said(window, &all, std::slice::from_ref(&self.monitor))
    }

    /// The windows as they are numbered for a model, from 1: those here, then those elsewhere.
    pub fn listed(&self) -> impl Iterator<Item = &Window> {
        self.windows.iter().chain(&self.elsewhere)
    }

    /// The layout position at a fraction (0 to 1) of the screenshot's width and height.
    pub fn point(&self, fx: f64, fy: f64) -> Point {
        if let Some([x, y, width, height]) = self.view {
            let (width, height) = (f64::from(width), f64::from(height));
            return Point {
                x: x + (fx * width).round().min(width - 1.0) as i32,
                y: y + (fy * height).round().min(height - 1.0) as i32,
            };
        }
        let m = &self.monitor;
        let width = f64::from(m.width) / m.scale;
        let height = f64::from(m.height) / m.scale;
        Point {
            x: m.x + (fx * width).round().min(width - 1.0) as i32,
            y: m.y + (fy * height).round().min(height - 1.0) as i32,
        }
    }
}

/// A monitor's capture session and the latest frame it delivered.
struct Screen {
    capture: Capture,
    latest: Option<Frame>,
    /// When `latest` arrived, as wall-clock time for the reply.
    latest_at: Option<SystemTime>,
}

/// The window the agent works in, which is not the user's focus: keys and text go to it by
/// address, wherever it is and whatever has the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AgentFocus {
    window: Address,
    /// Its workspace, for when it closes: the agent goes on in the window there that had the
    /// focus last, as a person would.
    workspace: i64,
}

impl AgentFocus {
    fn of(window: &Window) -> AgentFocus {
        AgentFocus {
            window: window.address,
            workspace: home(window),
        }
    }
}

/// How long after an action of the agent in a window what that opens doesn't take the user's focus: a
/// question may come at the end of a long save.
const WORKED_IN: Duration = Duration::from_secs(600);
/// The same for a window that doesn't say which one it belongs to, but is of the same process: that may as well
/// be one the user starts from a terminal.
const PROCESS_WORKED_IN: Duration = Duration::from_secs(30);

/// How long after an action of the agent a window that opens counts as its doing (a dialog its
/// key opened), and becomes the agent's window.
const FOLLOW_WITHIN: Duration = Duration::from_secs(10);

/// The agent's focus during a request.
#[derive(Debug, Default)]
struct Work {
    /// The conversation it was asked in, if any.
    chat: Option<String>,
    /// What the request is, in the user's words: told to another chat that wants a window this
    /// one holds.
    goal: String,
    /// What they wrote while it ran and it has read, latest last.
    heard: Vec<String>,
    /// What they said in the conversation's request before, and answered to questions in this one.
    around: Vec<String>,
    /// The windows it acted in or opened, with their class: other requests leave them alone
    /// until it ends.
    claimed: Vec<(Address, String)>,
    /// The window it works in; `None` until it has one.
    focus: Option<AgentFocus>,
    /// The windows it worked in before, latest last: when a dialog closes, the agent goes back
    /// to the window it came from, as a person's focus would.
    previous: Vec<AgentFocus>,
    /// The windows there were just before its last action, and when that was.
    before: Option<(Vec<Address>, Instant)>,
    /// The windows that opened after an action of its and that it didn't go to, as they may be the
    /// user's doing: to be told, and told already.
    apart: Vec<Address>,
    told_apart: Vec<Address>,
    /// The dialogs its actions opened, the closed ones too.
    dialogs: Vec<Address>,
    /// The window of the application it launched last, with its stable ID.
    launched: Option<(Address, String)>,
    /// That application as it was launched, while that window may be a splash screen.
    starting: Option<Starting>,
    /// The windows it launched or switched to, each with the one of the same application that came in its
    /// place.
    followed: Vec<(Address, Address)>,
    /// Where it may be without having been told: the window it launched or switched to last, and those it
    /// came to or looked at since, with their stable IDs. Empty until it launches or switches.
    reached: Vec<(Address, String)>,
    /// The window the user meant if they named none, with its stable ID: the one its conversation left
    /// off in, or that was in front of them as they asked.
    asked_in: Option<(Address, String)>,
    /// The terminals where a key such as Enter was refused, with their stable IDs: what was typed there
    /// before may stand on the line.
    refused_in: Vec<(Address, String)>,
    /// The workspace it went to on which it has no window yet, without the user: what it starts opens there.
    place: Option<u32>,
    /// What it last looked at.
    looked: Looked,
    /// How many uses of windows ([`Uses::count`]) there were when it last looked.
    seen: u64,
    /// What the person was asked to approve and didn't.
    asked: Asked,
    /// All that it may use, if that isn't the whole desktop.
    within: Option<Within>,
}

/// The instructions of the skills that a request follows: those `called` by name, and those whose words it has. The
/// person turned them on.
fn skills_followed(called: &[String], words: &[String]) -> Vec<String> {
    let state = skyarch_skills::State::load();
    let follows = |skill: &&skyarch_skills::Skill| {
        let mut triggers = skill.header.triggers.iter();
        match skill.kind {
            SkillKind::Developer => false,
            SkillKind::Workflow => called.contains(&skill.id),
            SkillKind::System => {
                called.contains(&skill.id)
                    || triggers.any(|t| crate::context::has_phrase(words, &t.to_lowercase()))
            }
        }
    };
    let found = skyarch_skills::find();
    let followed = found.skills.iter().filter(follows);
    (followed.filter(|skill| state.is_on(skill)))
        .map(|skill| skill.body.clone())
        .collect()
}

/// All that a developer agent in a terminal may use of the desktop: the windows on its terminal's workspace, but for the
/// terminal itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Within {
    workspace: i64,
    /// Its terminal's window, with its stable ID.
    terminal: Vec<(Address, String)>,
}

impl Within {
    /// Around the terminal among `windows` that one of the processes `line` has: an agent's, and those that it was
    /// started by. Why there is none, in words for the agent.
    pub fn of(windows: &[Window], line: &[u32]) -> Result<Within, String> {
        let its = |w: &&Window| u32::try_from(w.pid).is_ok_and(|pid| line.contains(&pid));
        let terminal: Vec<&Window> = windows.iter().filter(|w| w.mapped).filter(its).collect();
        let mut workspaces: Vec<i64> = terminal.iter().map(|w| home(w)).collect();
        workspaces.sort_unstable();
        workspaces.dedup();
        match workspaces[..] {
            [workspace] if workspace > 0 => Ok(Within {
                workspace,
                terminal: terminal.into_iter().map(identity).collect(),
            }),
            [] => Err("not done: the terminal you run in has no window here, and you may only use the \
                       desktop beside it"
                .into()),
            _ => Err("not done: it isn't known which workspace the terminal you run in is on, and you may \
                      only use that one"
                .into()),
        }
    }

    pub fn workspace(&self) -> i64 {
        self.workspace
    }

    fn is_terminal(&self, window: &Window) -> bool {
        self.terminal.contains(&identity(window))
    }

    /// Why `window` isn't one that it may arrange, in words for the agent.
    fn elsewhere(&self, window: &Window) -> Option<String> {
        (home(window) != self.workspace).then(|| {
            format!(
                "not done: {} is on another workspace, and you may only use the windows on your terminal's",
                window.class
            )
        })
    }

    /// Why `window` isn't one that it may use, in words for the agent.
    fn outside(&self, window: &Window) -> Option<String> {
        if self.is_terminal(window) {
            return Some(
                "not done: that is the terminal you run in yourself: use another window".into(),
            );
        }
        if window.class == own::SETTINGS_CLASS {
            return Some(
                "not done: skyarch's settings are the user's: say what you need there".into(),
            );
        }
        self.elsewhere(window)
    }
}

/// The number of the workspace that `window` is on, or was hidden from.
pub(crate) fn home(window: &Window) -> i64 {
    let workspace = &window.workspace;
    workspace.hidden_from().unwrap_or(workspace.id)
}

impl Work {
    fn last_said(&self) -> &str {
        self.heard.last().unwrap_or(&self.goal)
    }

    /// See [`Desktop::request_about`].
    fn about_workspace(&self, number: u32) -> &str {
        let mut said = self.heard.iter().rev().chain([&self.goal]);
        said.find(|said| going_to(said, number) != Going::Unclear)
            .map_or_else(|| self.last_said(), String::as_str)
    }

    /// The window it works in, once it did something there, and the number of its workspace then: the window in
    /// front as it was asked is only where it begins.
    fn whereabouts(&self) -> (Option<Address>, Option<i64>) {
        let Some(focus) = self.focus else {
            return (None, self.place.map(i64::from));
        };
        let acted = self
            .claimed
            .iter()
            .any(|(window, _)| *window == focus.window);
        let workspace = Some(focus.workspace).filter(|id| *id > 0);
        (acted.then_some(focus.window), workspace)
    }

    /// The agent goes to another workspace, to `window` or to none: what it worked in before is
    /// left behind, and nothing that opens there is its last action's doing. `place` is that workspace
    /// where the user doesn't go along.
    fn go_elsewhere(&mut self, window: Option<&Window>, place: Option<u32>) {
        self.focus = window.map(AgentFocus::of);
        self.place = place;
        self.previous.clear();
        self.before = None;
        self.starting = None;
        self.reached.clear();
    }

    /// The agent launched or switched to `window`: what it does next is for that one.
    fn goes_to(&mut self, window: &Window) {
        self.reached = vec![(window.address, window.stable_id.clone())];
    }

    /// The agent came to `window` from there by what it did, or looked at it.
    fn comes_to(&mut self, window: &Window) {
        if !self.reached.is_empty() && self.strayed(window) {
            self.reached
                .push((window.address, window.stable_id.clone()));
        }
    }

    /// Whether the agent is in `window` only because the one it launched or switched to has closed: it
    /// went back to where it was before, which may be the user's.
    fn strayed(&self, window: &Window) -> bool {
        let is = |(address, id): &(Address, String)| {
            *address == window.address && *id == window.stable_id
        };
        !self.reached.is_empty() && !self.reached.iter().any(is)
    }

    /// The window the request was asked in, if it is still among `windows`: the one that may be closed
    /// before anything was looked at.
    fn meant_first(&mut self, windows: &[Window]) -> Option<Address> {
        let (address, id) = self.asked_in.as_ref()?;
        let window = windows
            .iter()
            .find(|w| w.mapped && w.address == *address && w.stable_id == *id)?;
        self.looked = looked_at(Some(window.address), std::slice::from_ref(window));
        Some(window.address)
    }

    /// An action of the agent opened `window`. One that floats is a dialog: Hyprland tiles an
    /// application's other windows, and lets those float that belong to one of them.
    fn opened(&mut self, window: &Window) {
        self.before = None;
        if !window.floating {
            return;
        }
        if !self.dialogs.contains(&window.address) {
            self.dialogs.push(window.address);
        }
        if self.focus.is_some_and(|f| self.looked.at(f.window)) {
            self.looked.dialogs.push(window.address);
            self.looked.knows(window);
        }
    }

    /// These `new` windows opened after an action. The one the agent is in or was in is known to it.
    fn opened_apart(&mut self, new: &[Address]) {
        for address in new {
            let was = self.previous.iter().chain(&self.focus);
            let known = was.map(|f| f.window).any(|w| w == *address);
            if !known && !self.told_apart.contains(address) {
                self.told_apart.push(*address);
                self.apart.push(*address);
            }
        }
    }

    /// The dialog its actions opened last, of those still among `windows`.
    fn dialog<'w>(&self, windows: &'w [Window]) -> Option<&'w Window> {
        let open = |address: &Address| {
            let mut windows = windows.iter();
            windows.find(|w| w.mapped && w.address == *address)
        };
        self.dialogs.iter().rev().find_map(open)
    }
}

/// An application that was launched, whose first window may be a splash screen.
#[derive(Debug, Clone)]
struct Starting {
    at: Instant,
    /// Its window that the agent went to.
    window: Address,
    pid: i64,
    /// The windows there were before.
    before: Vec<Address>,
}

impl Starting {
    /// The window that the application has among `windows` in place of the first, if any opened since:
    /// the one that had the focus last. It is of the same process, or of one that `descends` from it: one
    /// that only calls itself the same may be the user's, who opened the application too.
    fn next<'w>(
        &self,
        windows: impl Iterator<Item = &'w Window>,
        descends: impl Fn(i64, i64) -> bool,
    ) -> Option<&'w Window> {
        windows
            .filter(|w| w.mapped && w.address != self.window && !self.before.contains(&w.address))
            .filter(|w| w.pid == self.pid || descends(w.pid, self.pid))
            .min_by_key(|w| (w.focus_history_id < 0, w.focus_history_id))
    }
}

/// The windows as a request's model or harness was last shown them: what it closes is one of those, and
/// not another that has its place by now.
#[derive(Debug, Default)]
struct Looked {
    /// The window its keys went to then.
    window: Option<Address>,
    /// The dialogs its actions opened since from that one, or from one of these.
    dialogs: Vec<Address>,
    /// Every window it was told of, with its stable ID: Hyprland gives an address again once its window
    /// is gone.
    known: Vec<(Address, String)>,
    /// The same of the windows on other workspaces, which it was told of and didn't see: it may go to
    /// one, and close it after.
    elsewhere: Vec<(Address, String)>,
    /// The windows as they were in what it saw, for the places it takes from that.
    seen: Vec<Window>,
}

/// A window that the browser opened for a page of the agent's.
#[derive(Debug)]
struct Page {
    /// The chat, or the request outside of one.
    of: (Option<String>, u32),
    window: (Address, String),
    /// How often the keyboard had been put on the browser's windows by then.
    keys: u64,
}

/// Which window it is, for as long as Hyprland runs.
fn identity(window: &Window) -> (Address, String) {
    (window.address, window.stable_id.clone())
}

/// Where a window is, and how big: what it shows at a place on the screen stays the same with that.
fn placed(window: &Window) -> (i64, [i32; 2], [i32; 2]) {
    (window.workspace.id, window.at, window.size)
}

impl Looked {
    fn knows(&mut self, window: &Window) {
        self.known.push(identity(window));
    }

    /// Whether `window` is the one it looked at, or a dialog it knows to be there instead.
    fn at(&self, window: Address) -> bool {
        self.window == Some(window) || self.dialogs.contains(&window)
    }

    /// It chose `window`, by its number in what it was told or by its name: that is the one it means
    /// from then on.
    fn chose(&mut self, window: &Window) {
        self.window = Some(window.address);
        self.dialogs.clear();
        if !self.has(window) {
            self.knows(window);
        }
    }

    /// Whether another window has the address of one it was told of.
    fn mistakes(&self, window: &Window) -> bool {
        let mut all = self.known.iter().chain(&self.elsewhere);
        let told_of = all.any(|(a, _)| *a == window.address);
        told_of && !self.has(window) && !self.has_elsewhere(window)
    }

    /// Whether `window` is one of those on other workspaces that it was told of.
    fn has_elsewhere(&self, window: &Window) -> bool {
        self.elsewhere.contains(&identity(window))
    }

    /// Why it may not close `window`, if so.
    fn keeps(&self, window: &Window) -> Option<&'static str> {
        match (self.has(window), self.has_elsewhere(window)) {
            (true, _) => None,
            (false, true) => Some(NOT_SEEN),
            (false, false) => Some(ANOTHER),
        }
    }

    /// Whether `window` is one it was told of, and that one still.
    fn has(&self, window: &Window) -> bool {
        let mut known = self.known.iter();
        known.any(|(address, id)| *address == window.address && *id == window.stable_id)
    }

    /// The window that makes `at`, a place in what it saw, another one by now: the one that is there was moved
    /// or resized since, or the one that was there was, or has closed. While no monitor shows the `agent`'s
    /// window, the place is in a picture of that alone. A window it hasn't seen says nothing.
    fn moved(
        &self,
        windows: &[Window],
        monitors: &[Monitor],
        agent: Option<&Window>,
        at: Point,
    ) -> Option<Window> {
        let same = |all: &[Window], window: &Window| {
            let mut all = all.iter();
            all.find(|w| identity(w) == identity(window)).map(placed)
        };
        let changed = |window: &Window| {
            same(&self.seen, window).is_some_and(|before| before != placed(window))
        };
        if let Some(agent) = agent.filter(|agent| !shown(agent, monitors)) {
            return changed(agent).then(|| agent.clone());
        }
        window_at(windows, monitors, at)
            .filter(changed)
            .or_else(|| {
                window_at(&self.seen, monitors, at)
                    .filter(|before| same(windows, before) != Some(placed(before)))
            })
    }
}

/// A request's last use of a window.
#[derive(Debug)]
struct Use {
    window: Address,
    request: u32,
    /// What the request is, in the user's words.
    goal: String,
    /// Its place among all uses, counted from 1.
    at: u64,
}

/// The requests' uses of windows. One is kept when its request ends, unlike the request's hold on
/// the window: another request that looked before it still plans on what was there.
#[derive(Debug, Default)]
struct Uses {
    last: Vec<Use>,
    /// How many there were.
    count: u64,
}

impl Uses {
    fn note(&mut self, request: u32, goal: &str, window: Address) {
        self.count += 1;
        self.last
            .retain(|u| (u.request, u.window) != (request, window));
        self.last.push(Use {
            window,
            request,
            goal: goal.to_owned(),
            at: self.count,
        });
    }

    /// The goal of the request, other than `serving`, that used `window` last after the first
    /// `seen` uses, if any did.
    fn since(&self, seen: u64, serving: Option<u32>, window: Address) -> Option<&str> {
        self.last
            .iter()
            .filter(|u| Some(u.request) != serving && u.window == window && u.at > seen)
            .max_by_key(|u| u.at)
            .map(|u| u.goal.as_str())
    }

    /// Forgets the uses that every running request has seen: `oldest` is the least any of them
    /// has, `None` when none runs.
    fn forget(&mut self, oldest: Option<u64>) {
        self.last.retain(|u| oldest.is_some_and(|seen| u.at > seen));
    }
}

/// Why another chat keeps an action from being done, in words for the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Busy {
    /// It holds the window, until its request ends.
    Held(String),
    /// It used the window after this request last looked: looking again is enough.
    Used(String),
}

impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Busy::Held(why) | Busy::Used(why)) = self;
        f.write_str(why)
    }
}

/// The goal of the request, other than `serving`, that holds `window`, if one does.
fn holder(works: &HashMap<u32, Work>, serving: Option<u32>, window: Address) -> Option<&str> {
    works
        .iter()
        .find(|(r, w)| Some(**r) != serving && w.claimed.iter().any(|c| c.0 == window))
        .map(|(_, w)| w.goal.as_str())
}

/// Keys or text weren't sent: the agent's window is another one than they were judged for.
#[derive(Debug)]
pub struct OtherWindow(String);

impl std::fmt::Display for OtherWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "not done: the window worked in changed just before, and is now {}. Look again before \
             you go on",
            self.0
        )
    }
}

impl std::error::Error for OtherWindow {}

/// What the policy judged keys and text for.
#[derive(Debug, Clone, Copy)]
pub struct Judged {
    pub window: Address,
    /// They were for a terminal's password prompt.
    pub at_prompt: bool,
    /// The window is a terminal.
    pub terminal: bool,
    /// They aren't sent while another window of the same process has the user's focus, which would
    /// take them ([`qt`]).
    pub not_beside: bool,
}

/// What asks for a password in the agent's window, when it is a terminal ([`Desktop::prompts`]).
#[derive(Debug, Clone, Copy, Default)]
pub struct Prompts {
    /// Something does or may, or kitty doesn't tell.
    pub ask: bool,
    /// What is typed there surely is a line that the terminal doesn't show, even if it may be no
    /// password.
    pub hide: bool,
}

/// Refuses `window` if keys and text were `judged` for another one.
fn still(judged: Option<Address>, window: &Window, title: &str) -> Result<(), OtherWindow> {
    match judged {
        Some(judged) if judged != window.address => {
            Err(OtherWindow(format!("{} ({title})", window.class)))
        }
        _ => Ok(()),
    }
}

/// Whether `action` is done in the agent's window wherever that is: keys, text and controls. The
/// pointer's are done where they point (see [`Desktop::pointer_reaches`]).
fn in_agents_window(action: &Action) -> bool {
    matches!(
        action,
        Action::Activate { .. } | Action::Type { .. } | Action::Key { .. }
    )
}

/// Whether `action` closes a window, also by the keys for it.
pub fn closes_a_window(action: &Action) -> bool {
    match action {
        Action::Close { .. } => true,
        Action::Key { combos } => closes(combos),
        _ => false,
    }
}

/// Whether `combos` are the keys that close a window on other desktops, alone.
fn closes(combos: &[String]) -> bool {
    matches!(combos, [combo] if combo.parse::<KeyCombo>() == CLOSE_KEYS.parse())
}

/// Where `action` uses the pointer.
pub fn pointed(action: &Action) -> Vec<Point> {
    match action {
        Action::Move { at } => vec![*at],
        Action::Click { at, .. } => at.iter().copied().collect(),
        Action::Drag { from, to, .. } => vec![*from, *to],
        _ => Vec::new(),
    }
}

/// The layer that asks for the person's password (skyarch-shell/src/password.rs).
const PASSWORD: &str = "skyarch-password";

/// Whether the person is being asked for their password: by the shell (`shells` tells its layers), as
/// any program could hold the agent's keys back with a layer of that name.
fn asks_password(layers: &[Layer], shells: impl Fn(&Layer) -> bool) -> bool {
    layers.iter().any(|l| l.namespace == PASSWORD && shells(l))
}

/// Whether one of skyarch's surfaces (`shell` tells its layers) may be topmost at one of
/// `points`. A tiled window of its is not where another program's floats over it.
fn on_shell(
    layers: &[Layer],
    windows: &[Window],
    monitors: &[Monitor],
    points: &[Point],
    shell: impl Fn(&Layer) -> bool,
) -> bool {
    points.iter().any(|at| {
        let there: Vec<&Window> = windows
            .iter()
            .filter(|w| w.mapped && shown(w, monitors) && w.contains(at.x, at.y))
            .collect();
        let own = |w: &&&Window| is_shells(w);
        let floats_over = there.iter().any(|w| w.floating && !own(&w));
        layers.iter().any(|l| {
            l.over_windows() && !passes_through(&l.namespace) && l.contains(at.x, at.y) && shell(l)
        }) || there.iter().filter(own).any(|w| w.floating || !floats_over)
    })
}

/// What the pointer lands in at a place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Front {
    /// A layer over the windows, such as a notification.
    Layer(Layer),
    Window(Address),
    Nothing,
}

fn front(layers: &[Layer], windows: &[Window], monitors: &[Monitor], at: Point) -> Front {
    let layer = layers
        .iter()
        .filter(|l| l.over_windows() && !passes_through(&l.namespace) && l.contains(at.x, at.y))
        .max_by_key(|l| l.level);
    match (layer, window_at(windows, monitors, at)) {
        (Some(layer), _) => Front::Layer(layer.clone()),
        (None, Some(window)) => Front::Window(window.address),
        (None, None) => Front::Nothing,
    }
}

/// What is in front of `window` at `at`, or that it isn't there: a layer over the windows, or
/// another window. `None` when a click there lands in it.
fn in_front(
    layers: &[Layer],
    windows: &[Window],
    monitors: &[Monitor],
    window: Address,
    at: Point,
) -> Option<String> {
    let name = match front(layers, windows, monitors, at) {
        Front::Window(there) if there == window => return None,
        Front::Window(there) => windows
            .iter()
            .find(|w| w.address == there)
            .map(|w| w.class.clone())
            .unwrap_or_default(),
        Front::Layer(layer) => layer.namespace,
        Front::Nothing => return Some("it isn't there".into()),
    };
    Some(format!("{name} is in front of it there"))
}

/// Whether `combo` is one of those that answer an approval (Super+Y and Super+N), whatever else
/// is held.
fn answers_approvals(combo: KeyCombo) -> bool {
    combo.modifiers.contains(Modifiers::SUPER)
        && ["y", "n"].iter().any(|key| {
            key.parse::<KeyCombo>()
                .is_ok_and(|k| k.keysym == combo.keysym)
        })
}

/// The window `action` names by its address: the one it goes to or closes.
fn addressed(action: &Action) -> Option<Address> {
    match action {
        Action::Focus { window } | Action::Close { window } => window.parse().ok(),
        _ => None,
    }
}

/// Whether `combo` is one of the desktop's own shortcuts, among its `binds`. A key it is told of by
/// name is compared by its keysym, one told of by number by its place on the keyboard (`position`).
/// Those of a submap work only while that is on.
fn is_bound(binds: &[Bind], combo: KeyCombo, position: Option<u32>) -> bool {
    binds.iter().any(|bind| {
        let key = match bind.key.parse::<KeyCombo>() {
            Ok(key) => key.keysym == combo.keysym,
            Err(_) => bind.keycode != 0 && Some(bind.keycode) == position,
        };
        key && bind.submap.is_empty() && bind.modmask == combo.modifiers.mask()
    })
}

/// The windows `action` is done in: the `agent`'s for keys, text and controls; for the pointer,
/// those under the points it presses at, or the agent's while no monitor shows it, as the points
/// are then of a picture of that window alone.
fn acted_in(
    action: &Action,
    agent: Option<&Window>,
    windows: &[Window],
    monitors: &[Monitor],
) -> Vec<Window> {
    let points = pointed(action);
    if points.is_empty() && !in_agents_window(action) && !matches!(action, Action::Click { .. }) {
        return Vec::new();
    }
    if points.is_empty() || agent.is_some_and(|w| !shown(w, monitors)) {
        return agent.cloned().into_iter().collect();
    }
    let mut found: Vec<Window> = Vec::new();
    for at in points {
        let window = window_at(windows, monitors, at);
        found.extend(window.filter(|w| !found.iter().any(|f| f.address == w.address)));
    }
    found
}

/// Whether `window` is on a workspace a monitor shows, as its workspace or the special one over
/// it, and not a tab of a group hidden behind another.
pub(crate) fn shown(window: &Window, monitors: &[Monitor]) -> bool {
    !window.hidden
        && monitors.iter().any(|m| {
            !m.disabled
                && (same_workspace(&m.active_workspace, &window.workspace)
                    || (!m.special_workspace.name.is_empty()
                        && same_workspace(&m.special_workspace, &window.workspace)))
        })
}

/// skyarch's map of all workspaces, over all of a monitor.
const OVERVIEW: &str = "skyarch-overview";

/// The `monitors`, with nothing shown on one that the map of all workspaces lies over, or the frozen screen that the
/// user takes a picture of (`shell` tells skyarch's layers). The agent goes on behind that as in a window on another workspace: it sees the window alone, uses its
/// controls by their numbers, and is refused the pointer, which would be on the map.
fn beneath_overview(
    mut monitors: Vec<Monitor>,
    layers: &[Layer],
    shell: impl Fn(&Layer) -> bool,
) -> Vec<Monitor> {
    let maps = layers
        .iter()
        .filter(|l| [OVERVIEW, skyarch_hypr::SCREENSHOT].contains(&l.namespace.as_str()));
    let nothing = || WorkspaceRef {
        id: i64::MIN,
        name: String::new(),
    };
    for monitor in &mut monitors {
        if maps.clone().any(|l| l.monitor == monitor.name && shell(l)) {
            monitor.active_workspace = nothing();
            monitor.special_workspace = nothing();
        }
    }
    monitors
}

/// Whether `at`, in layout coordinates, is in `window`.
fn inside(window: &Window, at: Point) -> bool {
    at.x >= window.at[0]
        && at.y >= window.at[1]
        && at.x < window.at[0] + window.size[0]
        && at.y < window.at[1] + window.size[1]
}

/// The identifier the compositor gives `window` among `toplevels`. Hyprland's ends in the
/// window's address (`{list}->{address}` in hex); failing that, the one window of its class and
/// title.
/// The window a pointer at `at` lands in: the topmost of those a monitor shows there (floating
/// over tiled, then the most recently focused).
fn window_at(windows: &[Window], monitors: &[Monitor], at: Point) -> Option<Window> {
    windows
        .iter()
        .filter(|w| w.mapped && shown(w, monitors))
        .filter(|w| {
            at.x >= w.at[0]
                && at.y >= w.at[1]
                && at.x < w.at[0] + w.size[0]
                && at.y < w.at[1] + w.size[1]
        })
        .min_by_key(|w| drawn_after(w))
        .cloned()
}

/// By what the windows a monitor shows are put in order, the topmost first.
fn drawn_after(window: &Window) -> (bool, bool, i64) {
    let last = window.focus_history_id;
    (!window.floating, last < 0, last)
}

/// Whether a window that isn't skyarch's `own` lies over some of `window`.
fn overlapped(
    windows: &[Window],
    monitors: &[Monitor],
    window: &Window,
    own: impl Fn(&Window) -> bool,
) -> bool {
    shown(window, monitors)
        && windows.iter().any(|other| {
            other.address != window.address
                && other.mapped
                && shown(other, monitors)
                && drawn_after(other) < drawn_after(window)
                && meets(window, other.at, other.size)
                && !own(other)
        })
}

/// The class of a window that isn't skyarch's `own` and is over `window` at one of its `places`: a click there
/// wouldn't land in `window` ([`in_front`]).
fn covered_by(
    windows: &[Window],
    monitors: &[Monitor],
    window: &Window,
    places: &[Point],
    own: impl Fn(&Window) -> bool,
) -> Option<String> {
    places
        .iter()
        .filter(|at| shown(window, monitors) && inside(window, **at))
        .filter_map(|at| window_at(windows, monitors, *at))
        .find(|there| there.address != window.address && !own(there))
        .map(|there| there.class)
}

/// Whether what is at `at`, of this `size`, shares any place with `window`.
fn meets(window: &Window, at: [i32; 2], size: [i32; 2]) -> bool {
    (0..2).all(|i| at[i] < window.at[i] + window.size[i] && window.at[i] < at[i] + size[i])
}

/// What a request looked at: `agent`, the window its keys go to, and all the `windows`.
fn looked_at(agent: Option<Address>, windows: &[Window]) -> Looked {
    let mut looked = Looked {
        window: agent,
        seen: windows.to_vec(),
        ..Looked::default()
    };
    for window in windows {
        looked.knows(window);
    }
    looked
}

/// The most windows of other workspaces an agent is told of: those the user was in last.
const MAX_ELSEWHERE: usize = 20;

/// Which of `windows` are on `workspace`, and which on others, by those. None that is skyarch's `own`.
fn listed(
    windows: Vec<Window>,
    workspace: &WorkspaceRef,
    own: impl Fn(&Window) -> bool,
) -> (Vec<Window>, Vec<Window>) {
    let there = windows.into_iter().filter(|w| w.mapped && !w.hidden);
    let there = there.filter(|w| !own(w));
    let (here, mut elsewhere): (Vec<_>, Vec<_>) =
        there.partition(|w| same_workspace(&w.workspace, workspace));
    elsewhere.sort_by_key(|w| (w.focus_history_id < 0, w.focus_history_id));
    elsewhere.truncate(MAX_ELSEWHERE);
    elsewhere.sort_by_key(|w| {
        let WorkspaceRef { id, name } = &w.workspace;
        (*id <= 0, (*id).max(0), name.clone())
    });
    (here, elsewhere)
}

/// What a model is told where one of `windows` is skyarch's settings at a page that only the user sees and uses: it is
/// in no list, and one that isn't told of it takes the settings for shut and launches them again. `here` is the
/// workspace it looks at. Of the page only a name that is known to be one is said.
fn settings_told(windows: &[Window], here: Option<&WorkspaceRef>) -> Option<String> {
    let mut open = windows.iter().filter(|w| w.mapped);
    let (window, page) = open.find_map(|w| Some((w, own::persons_page(w)?)))?;
    let place = match here.is_some_and(|here| same_workspace(here, &window.workspace)) {
        true => "this workspace".to_owned(),
        false => workspace_said(&window.workspace),
    };
    let page = page.map_or_else(
        || "at a page".to_owned(),
        |page| format!("at its page {page},"),
    );
    Some(format!(
        "skyarch's Settings is open already, on {place}, {page} which only the user sees and uses, so it is in no \
         list of windows. Launching it again changes nothing. What is to be changed on that page you do with \
         set, once settings has found it; what is left to the user they do there: say so. A page that you can use is launched by its name, such \
         as Display"
    ))
}

/// Hyprland may leave out the ID of a named or special workspace: those are told by their names.
fn same_workspace(a: &WorkspaceRef, b: &WorkspaceRef) -> bool {
    match a.id > 0 || b.id > 0 {
        true => a.id == b.id,
        false => a.name == b.name,
    }
}

/// How `workspace` is told of: by its number, and its name if it has one.
pub fn workspace_said(workspace: &WorkspaceRef) -> String {
    let WorkspaceRef { id, name } = workspace;
    if *id > 0 && *name == id.to_string() {
        format!("workspace {id}")
    } else if *id > 0 {
        format!("workspace {id} {name:?}")
    } else if let Some(from) = workspace.hidden_from() {
        format!("workspace {from} (hidden)")
    } else if let Some(name) = name.strip_prefix("special") {
        format!("special workspace {:?}", name.trim_start_matches(':'))
    } else {
        format!("workspace {name:?}")
    }
}

/// Which of the `toplevels` the compositor lets capture is `window`: Hyprland gives them its
/// stable ID as their identifier. Never by title, which another window may have as well.
pub(crate) fn identifier_for(window: &Window, toplevels: &[Toplevel]) -> Option<String> {
    let id = |hex: &str| u64::from_str_radix(hex, 16).ok();
    let wanted = id(&window.stable_id)?;
    toplevels
        .iter()
        .find(|t| id(&t.identifier) == Some(wanted))
        .map(|t| t.identifier.clone())
}

/// The window an action of the agent opened, among `windows` as they are now: one that wasn't
/// there `before` and that Hyprland opened behind for the agent's window ([`Desktop::opens_behind`]), or
/// one of the agent's application (`pid`), or else of a program that one `started` (what a
/// file manager opens a file with), or one that took the focus and that a `portal` shows for an
/// application (a file chooser, in a process of its own). Any other the user may have opened, or a
/// program by itself. Of several without the focus it is the topmost: a question about a dialog is over
/// that.
fn opened(
    before: &[Address],
    windows: &[Window],
    agent: Option<&Window>,
    started: impl Fn(i64) -> bool,
    portal: impl Fn(i64) -> bool,
) -> Option<Address> {
    let agent = agent?;
    let new: Vec<&Window> = windows
        .iter()
        .filter(|w| w.mapped && !before.contains(&w.address))
        .collect();
    new.iter()
        .rfind(|w| w.opened_behind == Some(agent.address))
        .or_else(|| {
            new.iter()
                .rev()
                .filter(|w| w.pid == agent.pid)
                .min_by_key(|w| (w.focus_history_id < 0, w.focus_history_id))
        })
        .or_else(|| new.iter().find(|w| started(w.pid)))
        .or_else(|| {
            let focused = new.iter().find(|w| w.focus_history_id == 0);
            focused.filter(|w| portal(w.pid))
        })
        .map(|w| w.address)
}

/// Whether the process `pid` shows the dialogs of the desktop's portal: it has the name of one of the
/// portal's backends on the session `bus`.
fn shows_portals(bus: &zbus::blocking::Connection, pid: i64) -> bool {
    const BACKENDS: &str = "org.freedesktop.impl.portal.desktop.";
    let Ok(dbus) = zbus::blocking::fdo::DBusProxy::new(bus) else {
        return false;
    };
    let names = dbus.list_names().unwrap_or_default();
    names
        .into_iter()
        // The shell's shows none: it only tells apps the accent.
        .filter(|name| name.starts_with(BACKENDS) && name.as_str() != accent::NAME)
        .filter_map(|name| dbus.get_connection_unix_process_id(name.into()).ok())
        .any(|owner| i64::from(owner) == pid)
}

/// Where a conversation's last request left off, for a follow-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LeftOff {
    /// The window it worked in at its end.
    window: Address,
    /// The window the user had focused last by then ([`user_focus`]).
    user: Option<Address>,
}

/// The window the user focused last, skyarch's own aside, on whichever workspace.
fn user_focus(windows: &[Window]) -> Option<Address> {
    windows
        .iter()
        .filter(|w| w.mapped && w.focus_history_id >= 0 && !is_shells(w))
        .min_by_key(|w| w.focus_history_id)
        .map(|w| w.address)
}

/// The window among `windows` that had the focus last, skyarch's own aside (a pinned chat, where
/// the request was typed). One never focused counts too, after the others and the topmost first:
/// the agent opens windows without the focus, and skyarch's card has the keyboard while the user
/// asks about them.
fn focused_last<'a>(windows: impl DoubleEndedIterator<Item = &'a Window>) -> Option<&'a Window> {
    windows
        .rev()
        .filter(|w| w.mapped && !is_shells(w))
        .min_by_key(|w| (w.focus_history_id < 0, w.focus_history_id))
}

/// The window a request asked now is about, of those the focused monitor shows. For a follow-up,
/// the one its conversation's last request `left` off in, unless the user has focused another
/// since; else the one that had the focus last ([`focused_last`]). On an empty workspace there is
/// none, though a window elsewhere had the focus before: the user isn't looking at that one.
fn asked_about(windows: &[Window], monitors: &[Monitor], left: Option<LeftOff>) -> Option<Window> {
    let last = || focused_last(on_focused_monitor(windows, monitors));
    followed_up(windows, monitors, left).or_else(last).cloned()
}

/// The window a follow-up goes on in, if it is one and that window is still in front of the user.
fn followed_up<'w>(
    windows: &'w [Window],
    monitors: &[Monitor],
    left: Option<LeftOff>,
) -> Option<&'w Window> {
    let left = left.filter(|left| left.user == user_focus(windows))?;
    on_focused_monitor(windows, monitors).find(|w| w.address == left.window)
}

/// The one of `windows` on workspace `number` that had the focus last ([`focused_last`]), whether that is
/// shown or not.
fn last_on(windows: &[Window], number: u32) -> Option<&Window> {
    let there = |w: &&Window| w.workspace.id == i64::from(number) && !w.hidden;
    focused_last(windows.iter().filter(there))
}

/// The dispatcher that shows workspace `number` instead of the one the user is on, `active`. None where they
/// are there already, and none where the request (its `goal`) only says that something is there: with the view
/// goes the keyboard, and they may be typing. A `goal` that doesn't tell has been confirmed by them
/// ([`crate::policy`]).
fn shows_workspace(goal: Option<&str>, number: u32, active: i64) -> Option<String> {
    // Told to go where it is, Hyprland may be set up to go back where it was.
    let stays = active == i64::from(number)
        || goal.is_some_and(|goal| going_to(goal, number) == Going::Place);
    (!stays).then(|| format!("hl.dsp.focus({{ workspace = {number} }})"))
}

/// Those of `windows` that the focused one of `monitors` shows.
fn on_focused_monitor<'w>(
    windows: &'w [Window],
    monitors: &[Monitor],
) -> impl DoubleEndedIterator<Item = &'w Window> {
    let monitor = monitors.iter().find(|m| m.focused);
    windows.iter().filter(move |w| {
        monitor.is_some_and(|monitor| {
            w.mapped && w.monitor == monitor.id && shown(w, std::slice::from_ref(monitor))
        })
    })
}

/// The window that is in front of the user now, as a request arrives: it may wait for others before it
/// begins, and they go on meanwhile.
pub fn asked_from(hyprland: &Instance) -> Option<Window> {
    asked_about(&hyprland.windows().ok()?, &hyprland.monitors().ok()?, None)
}

/// Where the user is as they ask: what a request says of "here" and "this" is about it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Place {
    pub workspace: Option<Workspace>,
    /// The window in front of them.
    pub window: Option<Window>,
}

impl Place {
    pub fn now(hyprland: &Instance) -> Place {
        Place {
            workspace: hyprland.active_workspace().ok(),
            window: asked_from(hyprland),
        }
    }
}

/// The most conversations whose last window is kept; the one that ended longest ago goes.
const MAX_LEFT_OFF: usize = 64;

/// Hyprland and the Wayland session.
pub struct Desktop {
    hyprland: Instance,
    session: Session,
    screens: BTreeMap<String, Screen>,
    /// When each request (`None`: none) last acted, if the screen hasn't settled for it since: its
    /// effect may still be showing.
    acted: HashMap<Option<u32>, Instant>,
    /// The computer's settings, which `set` changes.
    settings: Settings,
    /// The compositor's keyboard layout, as the session types for it.
    keyboard: KeyboardLayout,
    /// That layout compiled: where each keysym is, for keys sent to a window.
    layout: Layout,
    /// Where each running request works, by its number. Outside a request, keys go to the
    /// focused window.
    works: HashMap<u32, Work>,
    /// Where each conversation's last request left off, the latest last.
    left_off: VecDeque<(String, LeftOff)>,
    /// What the person said in each conversation's last request, the latest last.
    said_before: VecDeque<(String, Vec<String>)>,
    /// Which windows the requests used, for those that looked before.
    uses: Uses,
    /// The request holding the desktop now, if one is.
    serving: Option<u32>,
    /// Told which windows each request holds, and told when the person stops one.
    chats: Option<Arc<Chats>>,
    /// Whether the harness that asked for the action now done has given it up.
    gave_up: Option<Arc<AtomicBool>>,
    /// Whether the screen is locked: nothing is done there then.
    locked: Locked,
    /// Captures of the agent's windows while their workspace isn't shown, by window.
    windows: BTreeMap<Address, Screen>,
    /// Windows told to go on rendering while not shown, so their capture keeps up.
    rendering: HashSet<Address>,
    /// Where skyarch's own chats and cards are: no picture for a model shows them.
    own: Arc<Own>,
    /// What was last typed or pressed in each window by the requests that run.
    typed: HashMap<Address, Typed>,
    /// What the requests that run typed on the command line of each terminal, and where earlier ones left
    /// something.
    lines: HashMap<Address, Line>,
    /// Where the agent typed at a password prompt and hasn't entered it.
    left: Left,
    /// Whether a popup takes the keyboard only in the window that has it (`menus.rs`).
    popups_need_focus: bool,
    /// Whether this Hyprland clicks in a window without the user's pointer ([`Desktop::click_in`]).
    clicks_in_windows: bool,
    /// Whether this Hyprland leaves the focus alone when an application that the agent works in opens a
    /// window ([`Desktop::opens_behind`]).
    opens_behind: bool,
    /// The windows Hyprland was told of for that, each by the request that worked there; the last one is where
    /// that was last.
    worked_in: Vec<WorkedIn>,
    /// Whether the action being done has told it of one.
    told_behind: bool,
    /// The window where the action being done finds a menu open that its request opened, if there is one.
    own_menu: Option<Address>,
    /// The window behind the person's that the agent last acted in, and when, while the keyboard hasn't
    /// been given back since ([`Desktop::keyboard_back`]).
    behind: Option<(Address, Instant)>,
    /// The browser's windows that opened for the agent's pages, latest last.
    pages: Vec<Page>,
    /// How many times the keyboard was put on each window for a key of the agent's ([`Desktop::keys_sent`]).
    keys_sent: RefCell<HashMap<Address, u64>>,
    /// Tells while requests run whether the user has left keyboard and pointer alone for [`LEFT_ALONE`].
    alone: Option<Unused>,
    /// Where the agent's own pointer is, which the shell draws.
    pointed: Trails,
    /// How the windows were before the agent arranged them, the latest last.
    arranged: Vec<Arranged>,
}

/// How long after an action what it opened may take the keyboard.
const GRABBED: Duration = Duration::from_millis(250);
/// How long Hyprland may take to focus another window once a menu is shut.
const REFOCUSED: Duration = Duration::from_millis(50);
/// How long the user must have used neither keyboard nor pointer before the agent uses the pointer, and
/// how long that is waited for.
const PAUSE: Duration = Duration::from_millis(300);
const PERSON_PAUSES: Duration = Duration::from_secs(5);
/// How long the user must have left both alone before the agent drags in another window than the one they are
/// in, which takes the keyboard while that lasts.
const LEFT_ALONE: Duration = Duration::from_secs(10);
/// Set in the result of going to a workspace that the agent went to without the user: what they see and where
/// they type is as before.
pub const VIEW_STAYS: &str = "view_stays";
/// Set in the result of a launch that ended in a window which was there before: what is to be known of that before
/// anything else is done.
pub const THERE_NOTE: &str = "there_note";
/// Set in the result of a drag after which a menu was shut that had the user's keyboard.
pub const MENU_SHUT: &str = "menu_shut";
/// What Hyprland answers to a click while the user holds a button, drags something or has a menu open, or
/// an application has the pointer locked.
const POINTER_IN_USE: &str = "The pointer is in use";
/// The same where a popup of another window hangs over the place.
const POPUP_THERE: &str = "Another window's popup is there";
const IN_USE: &str = "not done: it needs the pointer, and all the time the user has been using that or the \
                      keyboard, or has had a menu open, or an application kept the pointer. Do it another \
                      way, or try it again later. If the menu is one that you opened, use its items by their \
                      numbers or press escape first";

/// The pointer can't be used for now: whoever wanted it may do it otherwise.
fn in_use() -> Error {
    Stopped::changed("the pointer is in use", IN_USE.into()).into()
}

/// A drag in a window behind the user's isn't done while they are using the computer.
fn not_dragged() -> Error {
    Stopped::changed(
        "the user is using the computer",
        "not done: a drag in a window that the user isn't in takes the keyboard from them while it lasts, and they \
         have used the keyboard or the pointer in the last 10 seconds. Do it another way than by dragging: select \
         with the keyboard, use a control by its number, or cut and paste. Or try it again later"
            .into(),
    )
    .into()
}

/// `e` ended an action of several keys: with `begun`, some had gone out by then, and whoever isn't told
/// would send them all again.
fn partway(begun: bool, e: Error) -> Error {
    // These say it themselves.
    if !begun || e.is::<Stopped>() || e.is::<qt::Elsewhere>() {
        return e;
    }
    let why = format!(
        "done in part: some of the keys went out before this, so look at what is there before you go on: {e}"
    );
    Stopped::from(why)
        .logged(Some("done in part: the rest of the keys failed"))
        .into()
}

/// Hyprland doesn't click there, for the reason `e`: what is on screen isn't what the click was meant for.
fn not_clicked(e: &skyarch_hypr::Error) -> Error {
    Stopped::changed(
        "the click can't be done there",
        format!(
            "not done: the click can't be done there ({e}). Look again at what is there now, or use a control by \
             its number"
        ),
    )
    .into()
}

/// Of the windows `before` and `now` at the same places, the first that isn't there any more or has another
/// place or size, or has come there.
fn other_place<'w>(before: &'w [Option<Window>], now: &'w [Option<Window>]) -> Option<&'w Window> {
    let same = |w: &Option<Window>| w.as_ref().map(|w| (identity(w), placed(w)));
    let mut pairs = before.iter().zip(now);
    let (before, now) = pairs.find(|(before, now)| same(before) != same(now))?;
    before.as_ref().or(now.as_ref())
}

/// Nothing is clicked, as `window` was moved or resized since the place was chosen, or has closed.
fn not_there(window: &Window) -> Stopped {
    Stopped::changed(
        "a window was moved or resized",
        format!(
            "not done: {} was moved, resized or closed since you looked, so something else may be at that place \
             now. Look again, then use the place it has now",
            window.class
        ),
    )
}

/// Nothing is pressed at the edge of `window`, where that would resize it.
fn on_edge(window: &Window) -> Stopped {
    Stopped::changed(
        "the place is on the edge of a window",
        format!(
            "not done: that place is on the edge of {}, where a press would resize the window instead of clicking \
             something. Choose a place further inside the window",
            window.class
        ),
    )
}

/// Why the pointer can't be used in `window`.
fn not_shown(window: &Window) -> String {
    let workspace = workspace_said(&window.workspace);
    format!("{} is on {workspace}, which isn't shown", window.class)
}

/// Whether a click can be given to `window` alone, wherever it is: `patched` says that Hyprland can.
fn gives_clicks(patched: bool, window: &Window) -> bool {
    patched && clicked_directly(Under::Window(window)).is_some()
}

/// Why `window`, which no monitor shows, gets no click, and what works there. `patched` as for
/// [`gives_clicks`].
fn only_shown(window: &Window, patched: bool) -> String {
    let why = match patched {
        true => "as an X11 window it can only be clicked where it is shown",
        false => "this Hyprland can only click in windows that are shown",
    };
    format!(
        "{}, and {why}. Keys and text work there as it is, and so do the controls of the list that need no \
         click, by their number. Only if none of that does it, tell the user that this click needs the window on the screen",
        not_shown(window)
    )
}

/// Of a double click, the first was done and the second refused as `e` says.
fn clicked_once(e: &skyarch_hypr::Error) -> String {
    format!("done in part: it was clicked once, and not a second time ({e}). Look again")
}

/// The button of an action, as the pointer has it.
fn pressed(button: MouseButton) -> Button {
    match button {
        MouseButton::Left => Button::Left,
        MouseButton::Right => Button::Right,
        MouseButton::Middle => Button::Middle,
    }
}

/// The dispatcher that clicks `button` at `at` in `window`, or without a button only says whether it would.
/// `grabbed` says that a menu open in the window is the agent's.
fn send_click(window: &Window, at: Point, button: Option<Button>, grabbed: bool) -> String {
    let button = button.map_or_else(String::new, |b| format!("button = {}, ", b.code()));
    format!(
        "hl.dsp.send_click({{ {button}x = {}, y = {}, window = {}, grabbed = {grabbed} }})",
        at.x - window.at[0],
        at.y - window.at[1],
        lua_string(&format!("address:{}", window.address)),
    )
}

/// A window that `request` works in: what opens for it leaves the focus alone for `time`, and for
/// `process_time` what belongs to no window and is of the same process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WorkedIn {
    window: Address,
    request: u32,
    time: Duration,
    process_time: Duration,
}

impl WorkedIn {
    /// The dispatcher that says so. It ends with the request ([`opens_in_front`]), and with the daemon however
    /// that stops, as the kill switch leaves it no time to say anything.
    fn told(&self) -> String {
        format!(
            "hl.dsp.open_behind({{ seconds = {}, process_seconds = {}, window = {}, by = {}, pid = {} }})",
            self.time.as_secs(),
            self.process_time.as_secs(),
            lua_string(&format!("address:{}", self.window)),
            self.request,
            std::process::id(),
        )
    }
}

/// The dispatcher that ends it for all windows `request` works in, for those that have closed and what opened
/// for them too. Another request in the same window keeps its own.
fn opens_in_front(request: u32) -> String {
    format!("hl.dsp.open_behind({{ seconds = 0, by = {request} }})")
}

/// `windows` in the order to tell of them: `request` worked last in the last one, as `worked_in` has it, and
/// not at all in the first.
fn last_worked_in_last(windows: &mut [Window], worked_in: &[WorkedIn], request: Option<u32>) {
    windows.sort_by_key(|window| {
        let here = |w: &WorkedIn| w.window == window.address && Some(w.request) == request;
        worked_in.iter().rposition(here)
    });
}

/// Escape's code on every keyboard, as XKB counts them.
const ESCAPE: u32 = 9;
/// The keycode of evdev's KEY_RESERVED, as xkb counts them.
const NO_KEY: u32 = 8;
/// The conversation card.
const CARD: &str = "skyarch-conversation";
/// skyarch's cards that stay up while the agent goes on in the window behind.
const CARDS: [&str; 2] = [CARD, "skyarch-apps"];

/// How long the agent's pointer may take to go for a picture, and the picture after that to come.
const POINTER_LEAVES: Duration = Duration::from_millis(300);
const POINTER_LEFT: Duration = Duration::from_millis(50);

/// What a click with `button` is, for the agent's pointer.
fn deed(button: Button) -> Deed {
    match button {
        Button::Left => Deed::Left,
        Button::Right => Deed::Right,
        Button::Middle => Deed::Middle,
    }
}

/// The window to click in without the user's pointer, of what is `under` the place. Not one of X11: Xwayland
/// gives a click to its topmost window there, which may be another one, on a hidden workspace even.
fn clicked_directly(under: Under<'_>) -> Option<&Window> {
    match under {
        Under::Window(window) if !window.xwayland => Some(window),
        _ => None,
    }
}

/// Whether the agent may go on under this layer ([`crate::policy::UNDER_CARD`]).
pub(crate) fn is_card(layer: &Layer) -> bool {
    CARDS.contains(&layer.namespace.as_str())
}

/// skyarch's surfaces that lie along the edges of the screen or behind the windows.
const BESIDE_WINDOWS: [&str; 3] = ["skyarch-bar", "skyarch-dock", "skyarch-wallpaper"];

/// Whether a surface of skyarch's keeps the agent from seeing or clicking all of `window`, or from being told
/// what has the focus in it: a layer has the keyboard (`held`), or one of the `layers`, or a window that is skyarch's
/// `own`, may lie over it. A window that isn't shown is seen whole.
fn veils(
    held: bool,
    layers: &[Layer],
    windows: &[Window],
    monitors: &[Monitor],
    window: &Window,
    own: impl Fn(&Window) -> bool,
) -> bool {
    let lies_over = |layer: &Layer| {
        layer.over_windows()
            && !passes_through(&layer.namespace)
            && !BESIDE_WINDOWS.contains(&layer.namespace.as_str())
            && is_shell(layer)
            && meets(window, layer.at, layer.size)
    };
    let floats_over = |other: &Window| {
        other.address != window.address
            && other.mapped
            && shown(other, monitors)
            && meets(window, other.at, other.size)
            && own(other)
    };
    shown(window, monitors)
        && (held || layers.iter().any(lies_over) || windows.iter().any(floats_over))
}

/// Whether what is topmost at `at`, in `window`, is a surface of skyarch's: a layer, or a window that is its
/// `own`.
fn under_shell(
    layers: &[Layer],
    windows: &[Window],
    monitors: &[Monitor],
    window: &Window,
    at: Point,
    own: impl Fn(&Window) -> bool,
) -> bool {
    shown(window, monitors)
        && inside(window, at)
        && match skyarch_hypr::under(monitors, windows, layers, at.x, at.y) {
            Under::Layer(layer) => is_shell(layer),
            Under::Window(there) => there.address != window.address && own(there),
            Under::Nothing => false,
        }
}

/// Whether the conversation card is among the `layers` of the output `monitor`.
fn has_card(layers: &[Layer], monitor: &str) -> bool {
    (layers.iter()).any(|l| l.namespace == CARD && l.monitor == monitor)
}

/// Whether the person types in `window`: it is the one in `front`, and no layer has `held` on to the
/// keyboard. Where Hyprland doesn't say, none is taken to have it.
fn types_in<E>(front: Option<&Window>, held: &Result<bool, E>, window: &Window) -> bool {
    front.is_some_and(|front| front.address == window.address) && matches!(held, Ok(false))
}

/// The last input of the agent in a window: its card isn't made before it shows there.
#[derive(Clone)]
pub struct Typed {
    /// The text that must show once the window has drawn it; `None` after a key, or for text that
    /// does more than stand there (Tab).
    pub text: Option<String>,
    /// The control it went into, where that is known.
    into: Option<Node>,
    /// It was Escape, or ended with it: a terminal's program takes a key right after for Alt with
    /// that key.
    pub escape: bool,
    pub at: Instant,
}

impl Typed {
    fn went_into(&mut self, control: Node, began: Instant) {
        if self.at >= began {
            self.into = Some(control);
        }
    }

    /// The text that must show in `field`: none for what went into another one of the window.
    pub fn shows_in(&self, field: &Node) -> Option<&str> {
        let here = self.into.as_ref().is_none_or(|into| into == field);
        self.text.as_deref().filter(|_| here)
    }
}

/// Not the text, which may be a password.
impl std::fmt::Debug for Typed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Typed")
            .field("at", &self.at)
            .finish_non_exhaustive()
    }
}

/// How long after Escape a key may still be taken for Alt with it: zsh waits 0.4 s for one, and
/// what the application has yet to read takes longer.
const ESCAPED: Duration = Duration::from_secs(1);

/// What of a typed `text` stands where it was typed: its last line, as each before it was entered.
fn stands(text: &str) -> Option<String> {
    let last = text.rsplit(['\n', '\r']).next().unwrap_or_default();
    (!last.trim().is_empty() && !last.contains(char::is_control)).then(|| last.to_owned())
}

/// How it goes while the user is waited for to have left keyboard and pointer alone.
struct Waiting {
    since: Instant,
    /// They paused in the meantime.
    paused: bool,
}

impl Waiting {
    fn since(since: Instant) -> Waiting {
        Waiting {
            since,
            paused: false,
        }
    }

    /// Whether they have, once that is known: `alone` says so, and `pauses` that they do nothing at the moment. One
    /// who goes on after a pause, or doesn't pause at all, is using the computer.
    fn over(&mut self, now: Instant, alone: bool, pauses: bool) -> Option<bool> {
        let waited = now.saturating_duration_since(self.since);
        let goes_on = self.paused && !pauses;
        self.paused |= pauses;
        match alone {
            true => Some(true),
            false if goes_on || waited >= LEFT_ALONE + 2 * PAUSE => Some(false),
            false if !self.paused && waited >= PERSON_PAUSES => Some(false),
            false => None,
        }
    }
}

impl std::fmt::Debug for Desktop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Desktop")
            .field("hyprland", &self.hyprland.signature())
            .field("screens", &self.screens.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl Desktop {
    /// Connects to the running Hyprland and its Wayland display, and starts capturing every
    /// monitor.
    pub fn connect(hyprland: Instance) -> Result<Desktop, Error> {
        let display = hyprland
            .wayland_display()
            .ok_or("Hyprland's lock file names no Wayland display")?
            .to_owned();
        let keyboard = hyprland.keyboard_layout()?;
        let layout = compile(&keyboard)?;
        let mut session = Session::connect(Some(&display), layout.clone())?;
        session.set_key_delay(KEY_DELAY);
        let settings = Settings::new(hyprland.clone());
        let version = hyprland.version()?;
        let (popups_need_focus, clicks_in_windows, opens_behind) = (
            version.popup_grabs_need_focus(),
            version.clicks_in_windows(),
            version.opens_behind(),
        );
        if !popups_need_focus {
            eprintln!(
                "skyarchd: this Hyprland gives a popup the keyboard whatever window the user is in, so \
                 the agent opens no menus in the windows behind (hyprland-skyarch has the fix)"
            );
        }
        if !opens_behind {
            eprintln!(
                "skyarchd: with this Hyprland a dialog that the agent's action opens takes the user's keyboard \
                 (hyprland-skyarch has the fix)"
            );
        }
        let mut desktop = Desktop {
            hyprland,
            session,
            screens: BTreeMap::new(),
            acted: HashMap::new(),
            settings,
            keyboard,
            layout,
            works: HashMap::new(),
            left_off: VecDeque::new(),
            said_before: VecDeque::new(),
            uses: Uses::default(),
            serving: None,
            chats: None,
            gave_up: None,
            locked: Locked::default(),
            windows: BTreeMap::new(),
            rendering: HashSet::new(),
            own: Arc::default(),
            typed: HashMap::new(),
            lines: HashMap::new(),
            left: Left::default(),
            popups_need_focus,
            clicks_in_windows,
            opens_behind,
            worked_in: Vec::new(),
            told_behind: false,
            own_menu: None,
            behind: None,
            pages: Vec::new(),
            keys_sent: RefCell::default(),
            alone: None,
            pointed: Trails::default(),
            arranged: Vec::new(),
        };
        desktop.watch_monitors()?;
        desktop.locked.follow(display);
        Ok(desktop)
    }

    /// Whether any monitor is being captured.
    pub fn has_screens(&self) -> bool {
        !self.screens.is_empty()
    }

    /// Reads the compositor's events until `deadline` (waiting on the first screen only), and
    /// collects any frame asked for earlier.
    pub fn pump(&mut self, deadline: Instant) -> Result<(), Error> {
        // An application takes a moment to open what grabs.
        if self.behind.is_some_and(|(_, at)| at.elapsed() >= GRABBED) {
            self.keyboard_back();
        }
        let mut deadline = deadline;
        let mut stopped = Vec::new();
        for (name, screen) in &mut self.screens {
            match self.session.collect(&mut screen.capture, deadline) {
                Ok(Some(frame)) => {
                    screen.latest = Some(frame);
                    screen.latest_at = Some(SystemTime::now());
                }
                Ok(None) => {}
                Err(skyarch_wayland::Error::CaptureStopped(_)) => stopped.push(name.clone()),
                Err(e) => return Err(e.into()),
            }
            // The other screens only collect what has already arrived.
            deadline = Instant::now();
        }
        for name in stopped {
            eprintln!("skyarchd: capture of {name} stopped (monitor gone?)");
            self.screens.remove(&name);
        }
        let mut closed = Vec::new();
        for (address, screen) in &mut self.windows {
            match self.session.collect(&mut screen.capture, Instant::now()) {
                Ok(Some(frame)) => {
                    screen.latest = Some(frame);
                    screen.latest_at = Some(SystemTime::now());
                }
                Ok(None) => {}
                Err(_) => closed.push(*address),
            }
        }
        for address in closed {
            self.windows.remove(&address);
        }
        Ok(())
    }

    /// Carries out one call. The value is the reply's result; the error its message.
    pub fn handle(&mut self, call: &Call) -> Result<Value, Error> {
        match call {
            Call::Hello => Ok(json!({
                "daemon": "skyarchd",
                "version": env!("CARGO_PKG_VERSION"),
                "protocol": skyarch_tools::control::PROTOCOL,
                "pid": std::process::id(),
                "hyprland": self.hyprland.signature(),
                "screens": self.screens.keys().collect::<Vec<_>>(),
            })),
            Call::Act { action } => self.act(action),
            Call::Settings { query } => Ok(self.settings.list(query)),
            Call::Ask { .. } | Call::Context { .. } | Call::Lookup { .. } => {
                Err("a request in words is planned by the agent, not the desktop".into())
            }
            Call::Skill { .. } => Err("skills are turned on and off by the agent".into()),
            Call::OwnBuild { .. } => Err("a build is chosen by the agent, not the desktop".into()),
            Call::Observe => Err("the agent observes, with its accessibility tree".into()),
            Call::Questions { .. } => Err("only an agent asks the user, in its request".into()),
            Call::ReadPage { .. }
            | Call::ReadAttachment { .. }
            | Call::Todo { .. }
            | Call::Development { .. } => Err("only an agent does that, in its request".into()),
            Call::Screenshot { .. } => self.take_screenshot(call, false),
        }
    }

    /// The screenshot `call` asks for, for an agent: skyarch's own chats and cards are covered, and there is
    /// none of a locked screen.
    pub fn screenshot_for_agent(&mut self, call: &Call) -> Result<Value, Error> {
        self.locked.refuses(false)?;
        self.take_screenshot(call, true)
    }

    fn take_screenshot(&mut self, call: &Call, covered: bool) -> Result<Value, Error> {
        match call {
            Call::Screenshot {
                path,
                window: Some(address),
                settle_ms,
                ..
            } => self.window_screenshot(path, address, *settle_ms, covered),
            Call::Screenshot {
                path,
                output,
                settle_ms,
                ..
            } => self.screenshot(path, output.as_deref(), *settle_ms, covered),
            _ => Err("not a screenshot".into()),
        }
    }

    pub fn act(&mut self, action: &Action) -> Result<Value, Error> {
        self.act_in(action, None, &mut |_| true)
    }

    /// Carries out `action`. Keys and text go to the agent's window only if that is still `judged`,
    /// the one the policy judged them for, when it is given ([`OtherWindow`]).
    pub fn act_in(
        &mut self,
        action: &Action,
        judged: Option<Judged>,
        go_on: &mut dyn FnMut(usize) -> bool,
    ) -> Result<Value, Error> {
        self.told_behind = false;
        let done = self.carry_out(action, judged, go_on);
        self.tell_whereabouts();
        // Also one that stopped partway.
        self.still_opens_behind();
        done
    }

    fn carry_out(
        &mut self,
        action: &Action,
        judged: Option<Judged>,
        go_on: &mut dyn FnMut(usize) -> bool,
    ) -> Result<Value, Error> {
        self.may_begin(action)?;
        let at_prompt = judged.is_some_and(|j| j.at_prompt);
        let terminal = judged.is_some_and(|j| j.terminal);
        let not_beside = judged.is_some_and(|j| j.not_beside);
        let judged = judged.map(|j| j.window);
        if matches!(action, Action::Click { .. } | Action::Drag { .. }) {
            self.nothing_left(action)?;
        }
        if matches!(action, Action::Type { .. } | Action::Key { .. }) {
            self.follow_layout()?;
        }
        self.acted.insert(self.serving, Instant::now());
        let started = Instant::now();
        let mut result = match action {
            Action::Type { text } => {
                let window = self.keyboard_target(judged)?;
                // Also one that began to ask since this was judged.
                let hidden = self.hides(&window);
                let panes = match hidden || at_prompt || self.left.in_kitty(&window) {
                    true => self.panes_for(&window, at_prompt)?,
                    false => Vec::new(),
                };
                self.note_action()?;
                self.note_hidden(&window, text, hidden);
                // From the first character on: it may end, or be stopped, partway.
                let prompt = self.left.typing(&window, &panes);
                let on_line = terminal && prompt.is_empty();
                if on_line {
                    self.starts_line(&window);
                    self.pressed(&window, action);
                }
                let beside = not_beside.then_some(terminal);
                let by = self.type_in(&window, text, &prompt, beside, go_on);
                if by.is_err() && on_line {
                    self.lines.entry(window.address).or_default().unsure();
                }
                let by = by?;
                self.note_typed(&window, text);
                json!({ "chars": text.chars().count(), "window": window.address, "by": by })
            }
            Action::Key { combos } => {
                let parsed = combos
                    .iter()
                    .map(|c| c.parse::<KeyCombo>())
                    .collect::<Result<Vec<_>, _>>()?;
                // Alone, it is a close by now ([`Desktop::closes`]).
                let closes = |c: &KeyCombo| CLOSE_KEYS.parse() == Ok(*c);
                if self.work().is_some() && parsed.len() > 1 && parsed.iter().any(closes) {
                    return Err(format!(
                        "not done: {CLOSE_KEYS} closes the window, so it is pressed alone, as an \
                         action of its own"
                    )
                    .into());
                }
                let window = self.keyboard_target(judged)?;
                self.note_action()?;
                let escape = parsed.last() == "escape".parse().ok().as_ref();
                self.note_pressed(&window, escape);
                // Whether a program may have begun to ask for a password since this was judged: a key
                // that types nothing may run one. Reading that for every key would slow them all.
                let mut may_ask = judged.is_none();
                if terminal {
                    self.starts_line(&window);
                }
                for (i, (name, combo)) in combos.iter().zip(parsed).enumerate() {
                    self.go_on(i > 0)?;
                    if i > 0 && !go_on(i) {
                        return Err("the rest of the keys may go elsewhere".into());
                    }
                    let clears = left::clears(combo);
                    let types = combo.types_a_character();
                    let first = at_prompt && i == 0;
                    let typed = self.left.in_kitty(&window);
                    let panes = if clears && typed {
                        self.panes(&window).unwrap_or_default()
                    } else if !clears && (typed || first || (types && may_ask)) {
                        self.panes_for(&window, first)?
                    } else {
                        Vec::new()
                    };
                    let asking = match types {
                        true => self.left.typing(&window, &panes),
                        false => Vec::new(),
                    };
                    may_ask = !types;
                    let begun = i > 0;
                    if not_beside {
                        self.none_beside(&window, begun, terminal)
                            .map_err(|e| partway(begun, e))?;
                    }
                    self.press_in(&window, name, combo, begun)
                        .map_err(|e| partway(begun, e))?;
                    if terminal && asking.is_empty() {
                        let combos = vec![name.clone()];
                        self.pressed(&window, &Action::Key { combos });
                    }
                    if left::cuts(combo) && typed && terminal {
                        self.lines.entry(window.address).or_default().cut_off();
                    }
                    if clears || left::enters(combo) {
                        self.left.over(&window, &panes);
                    }
                }
                self.note_pressed(&window, escape);
                let mut result = json!({ "window": window.address });
                if self.shortcut(combos) {
                    result["shortcut"] = json!(true);
                }
                result
            }
            Action::Move { at } => {
                self.pointer_reaches(Some(*at))?;
                self.wait_for_person(&[*at])?;
                self.move_to(*at)?;
                if let Some(window) = self.windows_at(&[*at])?.pop().flatten() {
                    self.points(&window, Deed::Move, None, *at);
                }
                json!({})
            }
            Action::Click { at, button, double } => {
                self.pointer_reaches(*at)?;
                self.note_action()?;
                let button = pressed(*button);
                let at = match at {
                    Some(at) => *at,
                    None => self.pointer()?,
                };
                self.click_at(at, button, *double)?;
                json!({})
            }
            Action::Drag { from, to, button } => {
                self.pointer_reaches(Some(*from))?;
                self.pointer_reaches(Some(*to))?;
                let behind = self.drags_behind(&[*from, *to])?;
                if behind {
                    self.wait_until_alone()?;
                }
                self.note_action()?;
                let monitors = self.hyprland.monitors()?;
                let pressed_in = window_at(&self.hyprland.windows()?, &monitors, *from);
                if let Some(window) = &pressed_in {
                    self.opens_behind(window, WORKED_IN);
                }
                let layout = layout_box(&monitors);
                let button = pressed(*button);
                let front = self.hyprland.active_window()?.map(|w| w.address);
                self.with_pointer(&[*from, *to], |desktop| {
                    desktop.clear_of_shell(&[*from, *to])?;
                    desktop.pointing();
                    if let Some(window) = &pressed_in {
                        desktop.points(window, Deed::Drag, Some(*from), *to);
                    }
                    let dragged =
                        desktop
                            .session
                            .drag((from.x, from.y), (to.x, to.y), button, layout);
                    desktop.pointing();
                    Ok(dragged?)
                })?;
                let left = front.zip(pressed_in.as_ref()).filter(|_| behind);
                let shut =
                    left.is_some_and(|(front, window)| self.front_again(front, window, *from));
                // The press focuses the window, as a click's does.
                if let Some(window) = pressed_in {
                    self.work_in(&window);
                }
                match shut {
                    true => json!({ MENU_SHUT: true }),
                    false => json!({}),
                }
            }
            // From a client, without the agent's accessibility tree: the click.
            Action::Activate { at, .. } => {
                self.pointer_reaches(Some(*at))?;
                self.note_action()?;
                self.click_at(*at, Button::Left, false)?;
                json!({ "by": "pointer" })
            }
            Action::Launch { query, settle } => self.launch(query, *settle)?,
            Action::Focus { window } => self.work_in_window(window)?,
            Action::Close { window } => self.close(window)?,
            Action::Workspace { number } => self.go_to_workspace(*number)?,
            Action::Arrange(asked) => self.arrange(asked)?,
            Action::Open { url } => self.open(url)?,
            Action::Set { setting, value } => self.settings.set(setting, value)?,
            Action::Revert if self.arranged_last() => self.unarrange()?,
            Action::Revert => self.settings.undo()?,
            Action::Tool {
                skill,
                tool,
                params,
            } => {
                let stop = || self.goes_on(true).is_err();
                match run_tool(skill, &|id| self.is_called(id), tool, params, &stop) {
                    Ok(result) => result,
                    Err(e) => {
                        self.goes_on(true)?;
                        return Err(e);
                    }
                }
            }
            Action::SaveSkill { id, skill, scripts } => {
                save_skill(id, skill, scripts, &|id| self.is_called(id))?
            }
            // Nor this one, in a window of its own (commands.rs).
            Action::Run { .. } => {
                return Err("a command is run by asking the agent, which asks you first".into());
            }
            // Nor this one (develop.rs).
            Action::Develop { .. } => {
                return Err(
                    "a developer agent is started by asking the agent, which asks you first".into(),
                );
            }
            // No window's business, and never without the person's approval, which a call that comes
            // here directly doesn't ask for (software.rs).
            Action::Install { .. }
            | Action::InstallScript { .. }
            | Action::Remove { .. }
            | Action::Upgrade => {
                return Err(
                    "software is installed, removed and upgraded by asking the agent, which asks \
                     you first"
                        .into(),
                );
            }
        };
        result["ms"] = json!(started.elapsed().as_millis() as u64);
        Ok(result)
    }

    /// Clicks where the pointer is, at `at`: never on skyarch's own surfaces, where an approval's
    /// buttons may have come up since the click was judged.
    fn click(&mut self, at: Point, button: Button) -> Result<(), Error> {
        self.clear_of_shell(&[at])?;
        self.go_on(false)?;
        self.pointing();
        self.session.click(button)?;
        self.pointing();
        Ok(())
    }

    /// Where the pointer is.
    pub fn pointer(&self) -> Result<Point, Error> {
        let (x, y) = self.hyprland.cursor_position()?;
        Ok(Point {
            x: x.round() as i32,
            y: y.round() as i32,
        })
    }

    /// The agent uses the pointer now: an approval isn't taken by pointer for a moment.
    fn pointing(&self) {
        if self.work().is_some() {
            agent_points();
        }
    }

    /// Refuses the pointer at `points` during a request while a surface of skyarch's is there.
    fn clear_of_shell(&self, points: &[Point]) -> Result<(), Error> {
        if self.work().is_none() || !self.on_shell(points)? {
            return Ok(());
        }
        Err("skyarch's own window is there now: the agent doesn't click in it".into())
    }

    /// Whether a surface of skyarch's that takes clicks is at one of `points`: a layer, or a
    /// window shown there. Hyprland doesn't tell what is topmost, so one that may be counts.
    pub fn on_shell(&self, points: &[Point]) -> Result<bool, Error> {
        if points.is_empty() {
            return Ok(false);
        }
        let layers = self.hyprland.layers()?;
        let windows = self.hyprland.windows()?;
        let monitors = self.hyprland.monitors()?;
        Ok(on_shell(&layers, &windows, &monitors, points, is_shell))
    }

    /// The agent's window, while no monitor shows it: the points of its actions are then of a
    /// picture of that window alone, and what is on screen there is something else.
    pub fn unseen(&self) -> Result<Option<Window>, Error> {
        if self.work().is_none() {
            return Ok(None);
        }
        let Some(window) = self.agent_window()? else {
            return Ok(None);
        };
        Ok((!shown(&window, &self.monitors_in_sight()?)).then_some(window))
    }

    /// What the pointer lands in at each of `points`, or the agent's window where they are of a
    /// picture of it ([`Desktop::unseen`]).
    pub fn fronts(&self, points: &[Point]) -> Result<Vec<Front>, Error> {
        if points.is_empty() {
            return Ok(Vec::new());
        }
        if let Some(window) = self.unseen()? {
            return Ok(vec![Front::Window(window.address); points.len()]);
        }
        let layers = self.hyprland.layers()?;
        let windows = self.hyprland.windows()?;
        let monitors = self.hyprland.monitors()?;
        Ok(points
            .iter()
            .map(|at| front(&layers, &windows, &monitors, *at))
            .collect())
    }

    /// What keeps a click at `at` from landing in `window`: what is in front of it, if anything is.
    pub fn in_front(&self, window: &Window, at: Point) -> Result<Option<String>, Error> {
        Ok(in_front(
            &self.hyprland.layers()?,
            &self.hyprland.windows()?,
            &self.hyprland.monitors()?,
            window.address,
            at,
        ))
    }

    fn move_to(&mut self, at: Point) -> Result<(), Error> {
        let layout = layout_box(&self.hyprland.monitors()?);
        Ok(self.session.move_to(at.x, at.y, layout)?)
    }

    /// Clicks `button` at `at`, twice if `double`. During a request that is done in the window there, where Hyprland can
    /// ([`Desktop::click_in`]), else with the virtual pointer. The window clicked in becomes the agent's,
    /// read before the pointer moves back (with focus following the mouse, the window under the user's
    /// pointer takes the focus again).
    fn click_at(&mut self, at: Point, button: Button, double: bool) -> Result<(), Error> {
        if self.clicks_in_windows && self.work().is_some() {
            let windows = self.hyprland.windows()?;
            let (monitors, layers) = (self.hyprland.monitors()?, self.hyprland.layers()?);
            let under = skyarch_hypr::under(&monitors, &windows, &layers, at.x, at.y);
            if let Under::Window(window) = under {
                self.opens_behind(window, WORKED_IN);
            }
            if let Some(window) = clicked_directly(under) {
                return self.click_in(window, at, button, double);
            }
        }
        let window = self.windows_at(&[at])?.pop().flatten();
        self.with_pointer(&[at], |desktop| {
            desktop.pointing();
            let clicked = desktop
                .move_to(at)
                .and_then(|()| desktop.click(at, button))
                .and_then(|()| match double {
                    true => desktop.click(at, button),
                    false => Ok(()),
                })
                .and_then(|()| desktop.follow_click());
            desktop.pointing();
            if let Some(window) = window.filter(|_| clicked.is_ok()) {
                desktop.points(&window, deed(button), None, at);
            }
            clicked
        })
    }

    /// What is done next may click in or beside a menu that its own request opened in the window at `window`:
    /// any other menu there is taken for the user's.
    pub fn menu_of_its_own(&mut self, window: Option<Address>) {
        self.own_menu = window;
    }

    /// Clicks `button` at `at` in `window` without the user's pointer, which stays where it is, as does the
    /// focus. While they hold a button or have a menu open, or an application has the pointer locked,
    /// Hyprland doesn't: that is waited for. It knows by itself of a menu that such a click opened, and is
    /// told of one that the agent opened otherwise.
    fn click_in(
        &mut self,
        window: &Window,
        at: Point,
        button: Button,
        double: bool,
    ) -> Result<(), Error> {
        self.clear_of_shell(&[at])?;
        self.send_in(window, at, button, double)
    }

    /// Clicks at `at` in the agent's `window`, though that isn't what is on the screen there: a surface of
    /// skyarch's lies over it ([`Desktop::under_shell`]), or no monitor shows the window. The click is for the
    /// window alone, so nothing else is pressed, and the user's focus and view stay. Under skyarch's surface
    /// only for a text field, which it gives the focus. Refused where Hyprland can't
    /// ([`Desktop::clicks_unseen`]).
    pub fn click_unseen(
        &mut self,
        window: &Window,
        at: Point,
        button: MouseButton,
        double: bool,
    ) -> Result<Value, Error> {
        self.clicks_unseen(window)?;
        self.nothing_left(&Action::Click {
            at: Some(at),
            button,
            double,
        })?;
        self.not_held(window)?;
        self.go_on(false)?;
        self.acted.insert(self.serving, Instant::now());
        self.note_action()?;
        self.send_in(window, at, pressed(button), double)?;
        Ok(json!({}))
    }

    /// Refuses a click for `window` alone ([`Desktop::click_unseen`]) where Hyprland can't give it one, and says
    /// what is left.
    pub fn clicks_unseen(&self, window: &Window) -> Result<(), Error> {
        if self.work().is_some() && gives_clicks(self.clicks_in_windows, window) {
            return Ok(());
        }
        Err(match shown(window, &self.monitors_in_sight()?) {
            true => {
                "skyarch's own window lies over it, and it can't be clicked through that".into()
            }
            false => only_shown(window, self.clicks_in_windows).into(),
        })
    }

    /// Has Hyprland give `window` a click, or two right after each other if it is `double`
    /// ([`Desktop::click_in`]). It is for a place in the window, wherever
    /// that is by then, but not once the window has another size: what the user held may have been its edge.
    fn send_in(
        &mut self,
        window: &Window,
        at: Point,
        button: Button,
        double: bool,
    ) -> Result<(), Error> {
        let click = send_click(
            window,
            at,
            Some(button),
            self.own_menu == Some(window.address),
        );
        let until = Instant::now() + PERSON_PAUSES;
        loop {
            self.go_on(false)?;
            match self.hyprland.dispatch(&click) {
                Ok(()) => break,
                Err(e) if !e.to_string().contains(POINTER_IN_USE) => return Err(not_clicked(&e)),
                Err(_) if Instant::now() >= until => return Err(in_use()),
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
            let windows = self.hyprland.windows()?;
            let mut now = windows.iter().filter(|w| identity(w) == identity(window));
            if now.any(|now| now.size != window.size) {
                return Err(not_there(window).into());
            }
        }
        // Later it would be another click, so it isn't waited for.
        let second = match double {
            true => self.hyprland.dispatch(&click),
            false => Ok(()),
        };
        self.points(window, deed(button), None, at);
        self.work_in(window);
        second.map_err(|e| clicked_once(&e).into())
    }

    /// Has the agent's own pointer shown at `to` in `window`, during a request. Outside one it is the person who
    /// clicks, with their pointer.
    fn points(&mut self, window: &Window, deed: Deed, from: Option<Point>, to: Point) {
        self.tell_place(window, deed, from, to, false);
    }

    /// The same for a control used through the accessibility tree, without any pointer: at its middle, if its
    /// application says where it is.
    pub fn points_to(&mut self, window: &Window, control: &Control) {
        let [_, _, width, height] = control.rect;
        if !control.astray && width > 0 && height > 0 {
            self.tell_place(window, Deed::Left, None, control.center(), control.rough);
        }
    }

    fn tell_place(
        &mut self,
        window: &Window,
        deed: Deed,
        from: Option<Point>,
        to: Point,
        rough: bool,
    ) {
        let Some(request) = self.serving.filter(|_| self.work().is_some()) else {
            return;
        };
        let pointed = Pointed {
            deed,
            from: from.map(|at| [at.x, at.y]),
            was: None,
            to: [to.x, to.y],
            window: window.address,
            at: window.at,
            size: window.size,
            rough,
        };
        self.pointed.acts(request, window, pointed, Instant::now());
    }

    /// Has `tell` told where the agent acts.
    pub fn tell_pointed(&mut self, tell: pointed::Tell) {
        self.pointed.tell(tell);
    }

    /// Has the agent's pointers leave `output` before a picture of it, and keeps its frame up to date meanwhile.
    fn unpoint(&mut self, output: &str) -> Result<(), Error> {
        self.pointed.away();
        let until = Instant::now() + POINTER_LEAVES;
        while Instant::now() < until {
            let (layers, monitors) = (self.hyprland.layers()?, self.hyprland.monitors()?);
            let monitor = monitors.iter().find(|m| m.name == output);
            if monitor.is_none_or(|m| pointed::listed(&layers, m).next().is_none()) {
                break;
            }
            if !stops::pause(Duration::from_millis(5)) {
                break;
            }
        }
        // The next picture is drawn without it.
        self.keep_up(output, Instant::now() + POINTER_LEFT)
    }

    /// `window` as it is now, by itself, from a capture that begins with it: one that is held gives nothing until
    /// something changes.
    fn picture_of(&mut self, window: &Window) -> Result<Frame, Error> {
        self.windows.remove(&window.address);
        let picture = self.settle_window(window, Duration::ZERO, LOOK_TIMEOUT);
        self.windows.remove(&window.address);
        Ok(picture?.frame)
    }

    /// Does what `act` does with the virtual pointer, a press at the first of `points` and what follows at the
    /// others, once the user has paused, and puts it back
    /// where it was, even when that fails: the pointer is the user's, lent for it. So is the focus, which a press
    /// takes to the window it is in: if the way back of the pointer doesn't give it back, Hyprland is told
    /// to. That puts the pointer in the window with the focus, as it does for every focus it is told.
    fn with_pointer(
        &mut self,
        points: &[Point],
        act: impl FnOnce(&mut Desktop) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.wait_for_person(points)?;
        if let Some(at) = points.first() {
            self.resizes_nothing(*at)?;
        }
        let was = self.pointer()?;
        let front = self.hyprland.active_window()?.map(|w| w.address);
        let done = act(self);
        let back = self.move_to(was);
        if self.work().is_some()
            && let Some(front) = front
            && let Ok(now) = self.hyprland.active_window()
            && now.is_none_or(|now| now.address != front)
        {
            let window = lua_string(&format!("address:{front}"));
            // It may have closed.
            if let Err(e) = self
                .hyprland
                .dispatch(&format!("hl.dsp.focus({{ window = {window} }})"))
            {
                eprintln!("skyarchd: could not focus the user's window again: {e}");
            }
        }
        done.and(back)
    }

    /// Whether a drag between `points` touches a window that isn't the one the user is in, during a request.
    fn drags_behind(&self, points: &[Point]) -> Result<bool, Error> {
        if self.work().is_none() {
            return Ok(false);
        }
        let front = self.hyprland.active_window()?.map(|w| w.address);
        let (windows, monitors) = (self.hyprland.windows()?, self.hyprland.monitors()?);
        let mut touched = points
            .iter()
            .filter_map(|at| window_at(&windows, &monitors, *at));
        Ok(touched.any(|window| Some(window.address) != front))
    }

    /// Refuses `action` if it is a drag that the user would be asked about for nothing: behind their window it
    /// isn't done while they use the computer ([`Desktop::wait_until_alone`]), as they do now if they don't pause.
    pub fn drags_alone(&mut self, action: &Action) -> Result<(), Error> {
        let Action::Drag { from, to, .. } = action else {
            return Ok(());
        };
        if !self.drags_behind(&[*from, *to])? {
            return Ok(());
        }
        if self.alone.is_none() {
            return Err(not_dragged());
        }
        let pause = self.session.watch_unused(PAUSE)?;
        let until = Instant::now() + 3 * PAUSE;
        while !self.session.wait_unused(&pause, 2 * stops::LOOK)? {
            self.go_on(false)?;
            if Instant::now() >= until {
                return Err(not_dragged());
            }
        }
        Ok(())
    }

    /// Waits until the user has left keyboard and pointer alone for [`LEFT_ALONE`], as they may have nearly, or
    /// the agent's own use of the pointer or their answer to a card was the last. Refused as soon as they are seen
    /// to use one of them.
    fn wait_until_alone(&mut self) -> Result<(), Error> {
        let Some(alone) = self.alone.take() else {
            return Err(not_dragged());
        };
        let waited = self.is_left_alone(&alone);
        self.alone = Some(alone);
        match waited? {
            true => Ok(()),
            false => Err(not_dragged()),
        }
    }

    fn is_left_alone(&mut self, alone: &Unused) -> Result<bool, Error> {
        let mut waiting = Waiting::since(Instant::now());
        let pause = self.session.watch_unused(PAUSE)?;
        loop {
            self.go_on(false)?;
            let is_alone = self.session.wait_unused(alone, 2 * stops::LOOK)?;
            if let Some(done) = waiting.over(Instant::now(), is_alone, pause.is_unused()) {
                return Ok(done);
            }
        }
    }

    /// After a drag at `at` in `window`: has the user in `front` again, where they were. What they typed while it
    /// lasted may have opened a menu in `window`, which gives that the focus once more when it shuts, so such a
    /// one is shut first. Whether there was one: what is dropped may open it too, to ask what to do with it.
    fn front_again(&self, front: Address, window: &Window, at: Point) -> bool {
        let until = Instant::now() + GRABBED;
        let mut shut = false;
        let own = self.own_menu == Some(window.address);
        loop {
            if !own && self.popup_grabs(window, at) {
                shut |= self.escape_menu(window.address).is_ok();
            }
            // Whoever is in a third one went there.
            if let Ok(Some(now)) = self.hyprland.active_window()
                && now.address == window.address
            {
                let front = lua_string(&format!("address:{front}"));
                let focus = format!("hl.dsp.focus({{ window = {front} }})");
                if let Err(e) = self.hyprland.dispatch(&focus) {
                    eprintln!("skyarchd: could not focus the user's window again: {e}");
                    return shut;
                }
            }
            if Instant::now() >= until {
                return shut;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// Whether a popup of `window` has the keyboard and pointer: a click at `at` is refused as in use, but not
    /// where the caller says that the menu is its own.
    fn popup_grabs(&self, window: &Window, at: Point) -> bool {
        let asked = |own| self.hyprland.dispatch(&send_click(window, at, None, own));
        let in_use = |e: skyarch_hypr::Error| e.to_string().contains(POINTER_IN_USE);
        self.clicks_in_windows && asked(false).is_err_and(in_use) && asked(true).is_ok()
    }

    /// Refuses a press of the virtual pointer at `at` where Hyprland would take it for one on the edge of a
    /// window, and resize that. On a menu of the agent's own that hangs over the edge it is a click.
    fn resizes_nothing(&self, at: Point) -> Result<(), Error> {
        let Some(edges) = self.hyprland.edges()? else {
            return Ok(());
        };
        let windows = self.hyprland.windows()?;
        let (monitors, layers) = (self.hyprland.monitors()?, self.hyprland.layers()?);
        let Some(window) = skyarch_hypr::edge_at(&monitors, &windows, &layers, edges, at.x, at.y)
        else {
            return Ok(());
        };
        let menus = windows
            .iter()
            .find(|w| self.clicks_in_windows && self.own_menu == Some(w.address) && !w.xwayland);
        let on_menu = |w: &Window| {
            !inside(w, at)
                && self
                    .hyprland
                    .dispatch(&send_click(w, at, None, true))
                    .is_ok()
        };
        match menus.is_some_and(on_menu) {
            true => Ok(()),
            false => Err(on_edge(window).into()),
        }
    }

    /// Refuses `action` where the places it names are of what the agent saw before the windows there were moved
    /// or resized, by the user or as another one opened: something else may be there now.
    pub fn still_there(&self, action: &Action) -> Result<(), Error> {
        self.places_stay(&pointed(action))
    }

    /// The same for `points`.
    pub fn places_stay(&self, points: &[Point]) -> Result<(), Error> {
        let Some(work) = self.work().filter(|_| !points.is_empty()) else {
            return Ok(());
        };
        let agent = self.agent_window()?;
        let (windows, monitors) = (self.hyprland.windows()?, self.monitors_in_sight()?);
        let moved = |at: &Point| work.looked.moved(&windows, &monitors, agent.as_ref(), *at);
        match points.iter().find_map(moved) {
            Some(window) => Err(not_there(&window).into()),
            None => Ok(()),
        }
    }

    /// During a request, waits until the user has used neither keyboard nor pointer for a moment, and the
    /// pointer is free to be used at the first of `points`: a press of the virtual pointer takes the focus to
    /// where it is, and what they type with it, and drops what they hold still. Refused if the windows at the
    /// points are others by then, or have another place or size.
    fn wait_for_person(&mut self, points: &[Point]) -> Result<(), Error> {
        let Some(&at) = points.first().filter(|_| self.work().is_some()) else {
            return Ok(());
        };
        let before = self.windows_at(points)?;
        let until = Instant::now() + PERSON_PAUSES;
        let watch = match self.session.watch_unused(PAUSE) {
            Ok(watch) => Some(watch),
            Err(skyarch_wayland::Error::MissingProtocol(_)) => None,
            Err(e) => return Err(e.into()),
        };
        loop {
            self.go_on(false)?;
            let left = until.saturating_duration_since(Instant::now());
            // Not too long at once, as the person may stop the request.
            let step = left.min(2 * stops::LOOK);
            let unused = match &watch {
                Some(watch) => self.session.wait_unused(watch, step)?,
                None => true,
            };
            if unused && !self.pointer_in_use(at)? {
                let now = self.windows_at(points)?;
                return match other_place(&before, &now) {
                    Some(window) => Err(not_there(window).into()),
                    None => Ok(()),
                };
            }
            if left <= step {
                return Err(in_use());
            }
            if unused {
                std::thread::sleep(left.min(Duration::from_millis(100)));
            }
        }
    }

    /// The window at each of `points`.
    fn windows_at(&self, points: &[Point]) -> Result<Vec<Option<Window>>, Error> {
        let (windows, monitors) = (self.hyprland.windows()?, self.hyprland.monitors()?);
        let there = |at: &Point| window_at(&windows, &monitors, *at);
        Ok(points.iter().map(there).collect())
    }

    /// Whether the user holds a button or has a menu open, or an application has the pointer locked, as far
    /// as this Hyprland tells: it is asked whether it would click at `at` ([`Desktop::click_in`]). Refused where
    /// that is on a popup of another window.
    fn pointer_in_use(&self, at: Point) -> Result<bool, Error> {
        if !self.clicks_in_windows {
            return Ok(false);
        }
        let windows = self.hyprland.windows()?;
        let (monitors, layers) = (self.hyprland.monitors()?, self.hyprland.layers()?);
        let window = match skyarch_hypr::under(&monitors, &windows, &layers, at.x, at.y) {
            Under::Window(window) => Some(window.clone()),
            // Any window will do to ask about a button.
            _ => self.hyprland.active_window()?,
        };
        let Some(window) = window else {
            return Ok(false);
        };
        let own = self.own_menu == Some(window.address);
        match self.hyprland.dispatch(&send_click(&window, at, None, own)) {
            Err(e) if e.to_string().contains(POINTER_IN_USE) => Ok(true),
            Err(e) if e.to_string().contains(POPUP_THERE) => Err(not_clicked(&e)),
            // Whatever else it says is of its own clicks.
            _ => Ok(false),
        }
    }

    /// The agent's window, if a click at `at` is meant for it: the window is what a monitor
    /// shows there, or no monitor shows it and the point is in it (the agent's picture is then of
    /// that window alone, see [`Desktop::observe`]). Refused while another chat holds it.
    pub fn agent_window_at(&self, at: Point) -> Result<Option<Window>, Error> {
        let Some(window) = self.agent_window()? else {
            return Ok(None);
        };
        if !inside(&window, at) {
            return Ok(None);
        }
        let monitors = self.monitors_in_sight()?;
        let meant = !shown(&window, &monitors) || {
            let (windows, layers) = (self.hyprland.windows()?, self.hyprland.layers()?);
            matches!(
                skyarch_hypr::under(&monitors, &windows, &layers, at.x, at.y),
                Under::Window(w) if w.address == window.address
            )
        };
        if !meant {
            return Ok(None);
        }
        self.not_held(&window)?;
        Ok(Some(window))
    }

    /// The agent used a control of `window` through its accessibility tree, as a click would: the
    /// window becomes the agent's (no focus moved to tell), held from the other chats as one it
    /// typed in is, and the effect is waited for.
    pub fn clicked_in(&mut self, window: &Window) {
        self.acted.insert(self.serving, Instant::now());
        self.work_in(window);
        self.tell_whereabouts();
        self.still_opens_behind();
    }

    /// What the person has to agree to before a request does `action`, where that starts an app: see
    /// [`crate::entries`].
    pub fn starts(&self, action: &Action) -> Result<Option<Unagreed>, String> {
        let apps = Apps::load();
        let app = match action {
            Action::Launch { query, .. } => apps.find(query),
            Action::Open { url } => {
                skyarch_links::address(url).and_then(|url| browser_for(&apps, &url))
            }
            _ => None,
        };
        app.map_or(Ok(None), |app| entries::standing(app, self.hyprland.pid()))
    }

    /// The entries that came while the agent worked and that nobody agreed to.
    pub fn new_entries(&self) -> Vec<Unagreed> {
        entries::came(self.hyprland.pid())
    }

    /// Refuses a request the start of `app` where the person hasn't agreed to it as it is now. What they start
    /// themselves is theirs.
    fn may_start(&self, app: &App) -> Result<(), Error> {
        match self.serving {
            Some(_) => Ok(entries::may_start(app, self.hyprland.pid())?),
            None => Ok(()),
        }
    }

    /// Launches the best match for `query` and waits for its window; with `settle`, also for the
    /// screen to stop changing. During a request the window opens without the user's focus (see
    /// [`Placement`]).
    fn launch(&mut self, query: &str, settle: bool) -> Result<Value, Error> {
        let apps = Apps::load();
        let app = apps
            .find(query)
            .ok_or_else(|| format!("no installed application matches {query:?}"))?;
        self.may_start(app)?;
        let placement = self.placement()?;
        let windows = self.hyprland.windows()?;
        let before = windows.iter().map(|w| w.address).collect();
        let place = self.workspace_of(&placement)?;
        self.another_opens_behind(app, &place)?;
        self.announce(app, &place, &placement);
        let classes = app.own_classes();
        let has = |w: &&Window| w.mapped && classes.contains(&w.class.to_lowercase());
        let command = match windows.iter().any(|w| has(&w)) {
            true => app.another_window(),
            false => app.exec.clone(),
        };
        let started = Instant::now();
        let there = There {
            windows: windows.iter().filter(has).map(|w| w.address).collect(),
            one: app.one_window,
        };
        let arrived = start(
            &self.hyprland,
            app,
            &command,
            &there,
            &placement,
            LAUNCH_TIMEOUT,
        )?;
        let mut window = match arrived {
            Arrived::Opened(window) => *window,
            Arrived::Answered(answered) => {
                return self.launched_there(app, &there, answered, &place, started, settle);
            }
        };
        self.belongs_on(&mut window, &place)?;
        let ready = started.elapsed();
        self.work_in(&window);
        self.opens_behind(&window, WORKED_IN);
        if let Some(work) = self.work_mut() {
            work.launched = Some((window.address, window.stable_id.clone()));
            work.starting = Some(Starting {
                at: started,
                window: window.address,
                pid: window.pid,
                before,
            });
            work.goes_to(&window);
        }
        // What comes now is the application's own, not what an action before this opened.
        self.forget_action();
        let mut settled = None;
        if settle {
            let still = self.settle_started(&window);
            if let Some(next) = self.follow_launched()? {
                window = next;
                settled = Some(self.settle_started(&window)?);
            } else {
                settled = Some(still?);
            }
        }
        let mut result = json!({
            "app": app.id,
            "name": app.name,
            "window": window.address,
            "title": self.own.title(&window),
            "workspace": window.workspace.name,
            "ready_ms": ready.as_millis() as u64,
        });
        if let Some(settled) = settled {
            let still = started.elapsed().saturating_sub(QUIET);
            result["settled"] = json!(settled);
            result["still_ms"] = json!(still.as_millis() as u64);
        }
        Ok(result)
    }

    /// `app` was launched and opened no other window: it goes on in one that was `there`, the one that `answered`, else
    /// one of the request's own, else one on `place`, else the one used last. It stays where it is. During a request
    /// that is as if the agent switched to it; a page of the settings that only the user uses isn't gone to.
    fn launched_there(
        &mut self,
        app: &App,
        there: &There,
        answered: Option<Address>,
        place: &str,
        started: Instant,
        settle: bool,
    ) -> Result<Value, Error> {
        let mut windows = self.hyprland.windows()?;
        windows.retain(|w| w.mapped && there.windows.contains(&w.address));
        let claimed = |w: &Window| {
            let work = self.work();
            work.is_some_and(|work| work.claimed.iter().any(|c| c.0 == w.address))
        };
        windows.sort_by_key(|w| {
            (
                answered != Some(w.address),
                !claimed(w),
                w.workspace.rule().as_deref() != Some(place),
                w.focus_history_id < 0,
                w.focus_history_id,
            )
        });
        let Some(window) = windows.into_iter().next() else {
            return Err(Stopped::changed(
                NOT_OPENED,
                format!(
                    "not done: {} ran already, and its window has closed: look again",
                    app.name
                ),
            )
            .into());
        };
        let its = claimed(&window);
        let works = self.work().is_some();
        let settings = settings_told(std::slice::from_ref(&window), None);
        if !works {
            self.hyprland.dispatch(&format!(
                "hl.dsp.focus({{ window = \"address:{}\" }})",
                window.address
            ))?;
        } else if settings.is_none() {
            self.not_held(&window)?;
            self.work_in(&window);
            if let Some(work) = self.work_mut() {
                work.looked.chose(&window);
                work.starting = None;
                work.goes_to(&window);
            }
        }
        self.forget_action();
        let ready = started.elapsed();
        let settled = match settle && settings.is_none() {
            true => Some(self.settle_started(&window)?),
            false => None,
        };
        let mut result = json!({
            "app": app.id,
            "name": app.name,
            "window": window.address,
            "title": self.own.title(&window),
            "workspace": window.workspace.name,
            "ready_ms": ready.as_millis() as u64,
            "there": true,
        });
        if let Some(settled) = settled {
            result["settled"] = json!(settled);
            result["still_ms"] = json!(started.elapsed().as_millis() as u64);
        }
        if settings.is_some() {
            // Whoever looks next is told the rest ([`settings_told`]).
            result[THERE_NOTE] =
                json!("it is open already, at a page that only the user sees and uses");
        } else if works && !its {
            result[THERE_NOTE] = json!(format!(
                "{} runs already and opened no other window. You are in the one that was there, on {}: the user may \
                 be using it, so look at it first",
                app.name,
                workspace_said(&window.workspace)
            ));
        }
        Ok(result)
    }

    /// Starts `command`, which opens the terminal for the commands of the request: beside the agent's window,
    /// without the user's focus. The agent stays in the window it is in. `entry` is the one that says so, which the
    /// person agreed to if they had to.
    pub fn opens_terminal(
        &mut self,
        command: &str,
        entry: Option<&Path>,
    ) -> Result<Opening, Error> {
        // A window its last action opened is still the agent's, and this one isn't that.
        self.follow_opened()?;
        self.forget_action();
        let placement = self.placement()?;
        let before = self.hyprland.windows()?.iter().map(|w| w.address).collect();
        let apps = Apps::load();
        let terminal = match entry {
            Some(entry) => apps.all().iter().find(|app| app.path == entry),
            None => apps.terminal(),
        };
        if let Some(terminal) = terminal {
            let place = self.workspace_of(&placement)?;
            self.another_opens_behind(terminal, &place)?;
            self.announce(terminal, &place, &placement);
        }
        self.hyprland
            .dispatch(&exec_expression(command, &placement))?;
        Ok(Opening {
            hyprland: self.hyprland.clone(),
            placement,
            before,
        })
    }

    /// `window` is the terminal of the request: other chats leave it alone, and what its commands open doesn't
    /// take the user's focus.
    pub fn terminal_opened(&mut self, opening: &Opening, window: &Window) {
        // A terminal that runs already opens its windows itself, where the user is.
        if let Placement::Unfocused {
            workspace: Some(workspace),
        } = &opening.placement
            && workspace_rule(&window.workspace).as_ref() != Some(workspace)
        {
            let moved = self.hyprland.dispatch(&format!(
                "hl.dsp.window.move({{ workspace = {}, follow = false, window = \"address:{}\" }})",
                lua_string(workspace),
                window.address
            ));
            if let Err(e) = moved {
                eprintln!("skyarchd: the terminal stays on another workspace: {e}");
            }
        }
        self.claim(window);
        if let Some(work) = self.work_mut() {
            work.told_apart.push(window.address);
        }
        self.opens_behind(window, WORKED_IN);
    }

    /// A command is about to run in `window`, a terminal that is there: as [`Desktop::terminal_opened`].
    pub fn terminal_used(&mut self, window: &Window) {
        self.claim(window);
        self.opens_behind(window, WORKED_IN);
    }

    /// Whether `window` is on the workspace the request works on, to be seen there.
    fn is_here(&self, window: &Window) -> Result<bool, Error> {
        if !window.mapped || window.workspace.hidden_from().is_some() {
            return Ok(false);
        }
        Ok(match self.placement()? {
            Placement::Unfocused {
                workspace: Some(workspace),
            } => workspace_rule(&window.workspace).as_ref() == Some(&workspace),
            _ => self.hyprland.active_workspace()?.id == window.workspace.id,
        })
    }

    /// The window that was `which` (its address and stable ID), if it is still that one, on the request's workspace
    /// and in no other chat's hands.
    pub fn terminal_here(&self, which: &(Address, String)) -> Option<Window> {
        let windows = self.hyprland.windows().ok()?;
        let window = windows.into_iter().find(|w| identity(w) == *which)?;
        let here = self.is_here(&window).is_ok_and(|here| here);
        (here && self.why_held(&window).is_none()).then_some(window)
    }

    /// The window at `address`, as the request was told of it, for a command to run in; why not, otherwise.
    pub fn terminal_told(&self, address: &str) -> Result<Window, String> {
        let window = self
            .open_window(address)
            .map_err(|_| "not done: that window has closed: observe again".to_owned())?;
        if let Some(why) = self.work().and_then(|work| work.looked.keeps(&window)) {
            return Err(why.into());
        }
        if !self.is_here(&window).map_err(|e| e.to_string())? {
            return Err(
                "not done: that window is on another workspace, and a command runs only on the request's own"
                    .into(),
            );
        }
        self.why_held(&window).map_or(Ok(window), Err)
    }

    /// `window` for a person: its title, and which of several with that title on its workspace it is.
    pub fn told_apart(&self, window: &Window) -> String {
        let title = self.own.title(window);
        let mut title: String = title.chars().take(60).collect();
        if title.trim().is_empty() {
            title.clone_from(&window.class);
        }
        let windows = self.hyprland.windows().unwrap_or_default();
        let mut alike: Vec<&Window> = windows
            .iter()
            .filter(|w| {
                w.mapped && w.workspace.id == window.workspace.id && w.title == window.title
            })
            .collect();
        alike.sort_by_key(|w| (w.at, w.stable_id.clone()));
        let at = alike.iter().position(|w| w.address == window.address);
        match at.filter(|_| alike.len() > 1) {
            Some(at) => format!(
                "“{title}”, number {} of {} from the left",
                at + 1,
                alike.len()
            ),
            None => format!("“{title}”"),
        }
    }

    /// The conversation of the request that is served.
    pub fn chat(&self) -> Option<&str> {
        self.work()?.chat.as_deref()
    }

    /// The agent works in `window` of a request: what its application opens for that from here on, however
    /// late, leaves the user's focus where it is, for `time`. Hyprland decides that as the window opens, and
    /// ends it when the user presses something in the window. What they open there gets the focus. It ends with the
    /// request ([`Desktop::ends_behind`]).
    fn opens_behind(&mut self, window: &Window, time: Duration) {
        let request = self.serving.filter(|_| self.work().is_some());
        let Some(request) = request.filter(|_| self.opens_behind) else {
            return;
        };
        // The portal's shows the dialogs of all applications.
        let bus = self.settings.session();
        let process_time = match bus.is_ok_and(|bus| shows_portals(bus, window.pid)) {
            true => Duration::ZERO,
            false => time.min(PROCESS_WORKED_IN),
        };
        let worked = WorkedIn {
            window: window.address,
            request,
            time,
            process_time,
        };
        self.worked_in
            .retain(|w| (w.window, w.request) != (window.address, request));
        self.worked_in.push(worked);
        self.told_behind = true;
        if let Err(e) = self.hyprland.dispatch(&worked.told()) {
            eprintln!("skyarchd: what the agent's action opens may take the focus: {e}");
        }
    }

    /// The agent's action is over: the time for what that opens counts from here, as typing a long text takes
    /// a while. Of one that did nothing in a window there is nothing to tell.
    fn still_opens_behind(&mut self) {
        if !std::mem::take(&mut self.told_behind) {
            return;
        }
        let request = self.serving.filter(|_| self.work().is_some());
        let last = self.worked_in.iter().rfind(|w| Some(w.request) == request);
        if let Some(worked) = last {
            // The action may have closed it.
            let _ = self.hyprland.dispatch(&worked.told());
        }
    }

    /// `request` is over: what opens from now on for the windows it worked in is the user's.
    fn ends_behind(&mut self, request: u32) {
        let worked = self.worked_in.len();
        self.worked_in.retain(|w| w.request != request);
        if self.worked_in.len() < worked
            && let Err(e) = self.hyprland.dispatch(&opens_in_front(request))
        {
            eprintln!("skyarchd: what the agent's windows open may stay behind for a while: {e}");
        }
    }

    /// `app` is about to be started. One that runs already may open the window itself, and that isn't a
    /// window of the command then, which the rules of its [`Placement`] are for.
    /// Only those on `place`: Hyprland opens it on the workspace of the one that it takes it to be of. Where the
    /// application has none there, [`Desktop::announce`] keeps it behind.
    fn another_opens_behind(&mut self, app: &App, place: &str) -> Result<(), Error> {
        if !self.opens_behind || self.work().is_none() {
            return Ok(());
        }
        let classes = app.window_classes();
        let mut windows = self.hyprland.windows()?;
        windows.retain(|w| w.mapped && classes.contains(&w.class.to_lowercase()));
        windows.retain(|w| w.workspace.rule().as_deref() == Some(place));
        // Hyprland takes the new one to be of the last it is told of.
        last_worked_in_last(&mut windows, &self.worked_in, self.serving);
        for window in &windows {
            self.opens_behind(window, LAUNCH_TIMEOUT);
        }
        Ok(())
    }

    /// Opens `url` in the default browser: the app the user's `mimeapps.list` gives the URL's
    /// scheme to (see [`Apps::default_for`]), started with the URL as its desktop entry says. A
    /// window of it on the workspace that is worked on shows it in a new tab, else a new window there (see
    /// [`skyarch_links`]); that becomes the agent's. It is given the user's focus only outside a request (see
    /// [`Placement`]).
    fn open(&mut self, url: &str) -> Result<Value, Error> {
        let url =
            &skyarch_links::address(url).ok_or_else(|| format!("{url:?} is not a web address"))?;
        let apps = Apps::load();
        let app = browser_for(&apps, url).ok_or("no web browser is installed")?;
        self.may_start(app)?;
        let placement = self.placement()?;
        let place = self.workspace_of(&placement)?;
        self.another_opens_behind(app, &place)?;
        let started = Instant::now();
        let before: Vec<Address> = self.hyprland.windows()?.iter().map(|w| w.address).collect();
        let (command, reused) = self.leads_to_browser(app, url, &place, &placement)?;
        let mut window = open_in(
            &self.hyprland,
            app,
            &command,
            &reused,
            &placement,
            LAUNCH_TIMEOUT,
        )?;
        self.belongs_on(&mut window, &place)?;
        let ready = started.elapsed();
        // The browser chose the window: one another chat works in isn't taken over.
        self.not_held(&window)?;
        self.opened_page(app, &window, &before);
        self.work_in(&window);
        self.opens_behind(&window, WORKED_IN);
        if let Some(work) = self.work_mut() {
            work.goes_to(&window);
        }
        self.forget_action();
        // The window is there before the page shows: wait for it, and report its title then.
        let settled = self.settle_started(&window)?;
        let title = self
            .hyprland
            .windows()?
            .into_iter()
            .find(|w| w.address == window.address)
            .map_or_else(
                || self.own.title(&window).to_owned(),
                |w| self.own.title(&w).to_owned(),
            );
        Ok(json!({
            "app": app.id,
            "name": app.name,
            "window": window.address,
            "title": title,
            "ready_ms": ready.as_millis() as u64,
            "settled": settled,
            "still_ms": started.elapsed().saturating_sub(QUIET).as_millis() as u64,
        }))
    }

    /// The command that opens `url` in `browser` on the workspace of `placement`, and the windows that may show
    /// it in a new tab, once the browser takes the right one for that.
    fn leads_to_browser(
        &self,
        browser: &App,
        url: &str,
        place: &str,
        placement: &Placement,
    ) -> Result<(String, Vec<Address>), Error> {
        let windows = skyarch_links::own_windows(browser, self.hyprland.windows()?);
        let active = self.hyprland.active_window()?.map(|w| w.address);
        let opener = match placement {
            Placement::Focused => For::Person,
            Placement::Unfocused { .. } => For::Behind,
        };
        let mut has_own = false;
        if let Some(page) = self.own_page()
            && let Some(mine) = windows.iter().find(|w| identity(w) == page.window)
            && self.not_held(mine).is_ok()
        {
            has_own = mine.workspace.rule().as_deref() == Some(place);
            let keyed = self.keys_on(&windows) != page.keys;
            let again = skyarch_links::again(mine, &windows, place, active, keyed);
            if let Some(Way::Tab { window, touch }) = again
                && (touch.is_none() || self.touched_twice(mine))
            {
                return Ok((browser.command_for(url), vec![window]));
            }
        }
        let mut kinds = skyarch_links::Kinds::new(browser);
        // One that another chat works in isn't taken over, nor the user's once the chat has its own here.
        let free = |w: &Window| !has_own && self.not_held(w).is_ok();
        let way = skyarch_links::way(
            Family::of(browser),
            &windows,
            place,
            active,
            opener,
            free,
            |w| kinds.ordinary(w),
        );
        let plain = browser.command_for(url);
        if let Way::Tab { window, touch } = way {
            if opener == For::Person {
                let target = lua_string(&format!("address:{window}"));
                self.hyprland
                    .dispatch(&format!("hl.dsp.focus({{ window = {target} }})"))?;
            }
            let led = touch.and_then(|on| windows.iter().find(|w| w.address == on));
            // Not while the user is asked for their password: then a new window.
            if led.is_none_or(|on| self.touched_twice(on)) {
                return Ok((plain, vec![window]));
            }
        }
        self.announce(browser, place, placement);
        let command = match way {
            Way::Start => None,
            _ => skyarch_links::in_new_window(browser, url),
        };
        // What one that isn't known does with a link shows only then.
        let any = match (&command, way) {
            (None, Way::Window | Way::Tab { .. }) => windows.iter().map(|w| w.address).collect(),
            _ => Vec::new(),
        };
        Ok((command.map_or(plain, |c| quoted(&c)), any))
    }

    /// Whose pages are opened now: the chat's, or the request's outside of one.
    fn asks_for_pages(&self) -> Option<(Option<String>, u32)> {
        let chat = self.work()?.chat.clone();
        let request = if chat.is_some() { 0 } else { self.serving? };
        Some((chat, request))
    }

    /// The window that opened last for a page of this chat.
    fn own_page(&self) -> Option<&Page> {
        let of = self.asks_for_pages()?;
        self.pages.iter().rev().find(|page| page.of == of)
    }

    /// `window` opened for a page, and wasn't there `before`.
    fn opened_page(&mut self, browser: &App, window: &Window, before: &[Address]) {
        let Some(of) = self.asks_for_pages() else {
            return;
        };
        if before.contains(&window.address) {
            return;
        }
        let windows = self.hyprland.windows().unwrap_or_default();
        self.pages
            .retain(|page| windows.iter().any(|w| identity(w) == page.window));
        let windows = skyarch_links::own_windows(browser, windows);
        self.pages.push(Page {
            of,
            window: identity(window),
            keys: self.keys_on(&windows),
        });
    }

    fn keys_on(&self, windows: &[Window]) -> u64 {
        windows.iter().map(|w| self.keys_sent(w)).sum()
    }

    fn touched_twice(&self, window: &Window) -> bool {
        (0..2).all(|_| {
            let touched = self.touch_keyboard(window);
            std::thread::sleep(Duration::from_millis(50));
            touched
                .inspect_err(|e| eprintln!("skyarchd: a new browser window, not a tab: {e}"))
                .is_ok()
        })
    }

    /// The workspace that something started with `placement` belongs on, as window rules name it.
    fn workspace_of(&self, placement: &Placement) -> Result<String, Error> {
        let asked = match placement {
            Placement::Unfocused {
                workspace: Some(workspace),
            } => Some(workspace.clone()),
            _ => skyarch_hypr::present(&self.hyprland.monitors()?),
        };
        Ok(asked.ok_or("no workspace is shown")?)
    }

    /// Moves `window`, which was just started, to the workspace `place` if it opened on another: beside a window of
    /// its application that this agent works in, or where the application itself had it.
    fn belongs_on(&self, window: &mut Window, place: &str) -> Result<(), Error> {
        if window.workspace.rule().as_deref() == Some(place) {
            return Ok(());
        }
        // Where it is now is where it isn't to stay.
        if let Some(why) = self.why_others(window) {
            return Err(why.into());
        }
        self.hyprland.dispatch(&format!(
            "hl.dsp.window.move({{ workspace = {}, follow = false, window = {} }})",
            lua_string(place),
            lua_string(&format!("address:{}", window.address)),
        ))?;
        let mut windows = self.hyprland.windows()?.into_iter();
        if let Some(now) = windows.find(|w| w.address == window.address) {
            *window = now;
        }
        Ok(())
    }

    /// Tells Hyprland that a window of `app` is to open on `workspace`, also when one that runs already opens it.
    fn announce(&self, app: &App, workspace: &str, placement: &Placement) {
        let opening = skyarch_hypr::Opening {
            workspace: workspace.to_owned(),
            classes: app.own_classes(),
            behind: *placement != Placement::Focused,
            ..Default::default()
        };
        // Without skyarch's module it opens where Hyprland has it.
        if let Err(e) = self.hyprland.opens(&opening) {
            eprintln!("skyarchd: {} may open on another workspace: {e}", app.id);
        }
    }

    /// How a window `launch` or `open` starts opens: during a request without the user's focus,
    /// beside the agent's window; outside one with the focus, as for a person.
    fn placement(&self) -> Result<Placement, Error> {
        let working = self.work().is_some();
        let agent = if working { self.agent_window()? } else { None };
        let place = self.work().and_then(|work| work.place);
        Ok(Placement::new(working, agent.as_ref(), place))
    }

    /// Waits until a window `start` gave has stopped changing: on the agent's monitor when the
    /// window's workspace is shown, else in the window's own capture. Opened without the focus,
    /// beside the agent's window, it may be on a workspace nobody is looking at, and the monitor
    /// then shows the user's work, not it.
    fn settle_started(&mut self, window: &Window) -> Result<bool, Error> {
        if !shown(window, &self.hyprland.monitors()?) {
            return Ok(self.settle_window(window, QUIET, SETTLE_TIMEOUT)?.still);
        }
        let output = self.agent_monitor()?;
        Ok(self
            .settle(&output, Some(window), QUIET, SETTLE_TIMEOUT, true)?
            .still)
    }

    /// Waits for the focused monitor to settle and takes what the agent sees, scaled to fit
    /// `max_width` × `max_height`.
    /// After an action it waits for the action's effect until `SETTLE_TIMEOUT` from the action;
    /// otherwise only briefly, as nothing it waits for is coming. Another request's action isn't
    /// waited for.
    pub fn observe(&mut self, max_width: u32, max_height: u32) -> Result<Observation, Error> {
        let observation = self.take_in(max_width, max_height)?;
        // It may have been locked while that settled.
        self.locked.refuses_now(&self.hyprland, false)?;
        self.keyboard_back();
        if self.work().is_some() {
            let agent = observation.agent;
            let known = &observation.windows;
            let mut looked = looked_at(agent, known);
            for window in &observation.elsewhere {
                looked.elsewhere.push(identity(window));
            }
            if let Some(agent) = agent.filter(|a| !known.iter().any(|w| w.address == *a)) {
                // One of another workspace, by now or as it opened meanwhile.
                let windows = self.hyprland.windows()?;
                if let Some(window) = windows.iter().find(|w| w.address == agent) {
                    looked.knows(window);
                    looked.seen.push(window.clone());
                }
            }
            if let Some(work) = self.work_mut() {
                work.looked = looked;
            }
            // It knows now where it is, though it may not be where it went.
            let window = self.agent_window()?;
            if let Some((work, window)) = self.work_mut().zip(window) {
                work.comes_to(&window);
            }
            self.tell_whereabouts();
        }
        Ok(observation)
    }

    fn take_in(&mut self, max_width: u32, max_height: u32) -> Result<Observation, Error> {
        self.locked.refuses(false)?;
        // No other request acts before this one lets go of the desktop.
        let uses = self.uses.count;
        if let Some(work) = self.work_mut() {
            work.seen = uses;
        }
        let timeout = self.acted.get(&self.serving).map_or(LOOK_TIMEOUT, |at| {
            SETTLE_TIMEOUT
                .saturating_sub(at.elapsed())
                .max(LOOK_TIMEOUT)
        });
        let monitors = self.hyprland.monitors()?;
        self.follow_opened()?;
        let agent = self.agent_window()?;
        let in_sight = self.monitors_in_sight()?;
        let confined = self.work().is_some_and(|w| w.within.is_some());
        let within = self.monitor_within(&in_sight).cloned();
        let hides = |w: &&Window| !shown(w, &in_sight) || (confined && within.is_none());
        if let Some(window) = agent.as_ref().filter(hides) {
            return self.observe_window(window, &monitors, timeout, max_width, max_height);
        }
        if confined && within.is_none() {
            return Err(GONE_ELSEWHERE.into());
        }
        let monitor = within
            .as_ref()
            .or_else(|| {
                let is = |m: &&Monitor| agent.as_ref().map_or(m.focused, |w| w.monitor == m.id);
                monitors.iter().find(is)
            })
            .or(monitors.first())
            .cloned()
            .ok_or("Hyprland has no monitors")?;
        let started = Instant::now();
        self.own.look(&self.hyprland)?;
        let Settled {
            still: settled,
            changes,
            ..
        } = self.settle_following(&monitor.name, agent, timeout)?;
        let clear = self.clear(&monitor.name, true)?;
        let settle_ms = started.elapsed().as_millis() as u64;
        let agent = self.agent_window()?;
        let mut frame = self.latest(&monitor.name)?;
        // The person may have gone to another workspace meanwhile, and that isn't for it to see.
        if confined
            && self
                .monitor_within(&self.monitors_in_sight()?)
                .map(|m| m.id)
                != Some(monitor.id)
        {
            return Err(GONE_ELSEWHERE.into());
        }
        let covered = self.cover(&mut frame, &clear);
        let layout = clear.layout;
        let card = !covered.is_empty() && has_card(&layout.layers, &monitor.name);
        let encoding = Instant::now();
        let size = (frame.width, frame.height);
        let (width, height, rgb) = frame.rgb_scaled(max_width, max_height);
        let png = encode_png(width, height, &rgb)?;
        let encode_ms = encoding.elapsed().as_millis() as u64;
        let covered = covered
            .into_iter()
            .map(|area| scaled(area, size, (width, height)))
            .collect();
        let own = |window: &Window| self.own.holds(window);
        let settings = self.settings_open(&layout.windows, &monitor.active_workspace);
        let (windows, elsewhere) = listed(layout.windows, &monitor.active_workspace, own);
        Ok(Observation {
            png,
            width,
            height,
            monitor,
            windows,
            elsewhere,
            settings,
            agent: agent.map(|w| w.address),
            view: None,
            clicks: true,
            settled,
            settle_ms,
            changes,
            encode_ms,
            covered,
            card,
        })
    }

    /// Waits until what closed or moved just now of skyarch's own surfaces is gone from `output`,
    /// where a picture would have a covered area over nothing, and keeps the output's frame up to
    /// date meanwhile. With `beside`, not for what lies within the agent's window, whose own
    /// picture is drawn there ([`Desktop::cover`]). The frame has to be current already.
    fn clear(&mut self, output: &str, beside: bool) -> Result<Clear, Error> {
        let end = Instant::now() + CLEAR_TIMEOUT;
        let mut asked = false;
        loop {
            self.goes_on(true)?;
            let taken = Instant::now();
            let layout = self.own.look(&self.hyprland)?;
            let monitor = layout
                .monitors
                .iter()
                .find(|m| m.name == output)
                .ok_or_else(|| format!("no monitor named {output:?}"))?
                .clone();
            let agent = match beside {
                true => (self.agent_window()?)
                    .filter(|w| shown(w, &layout.monitors) && !self.own.holds(w)),
                false => None,
            };
            let hidden = self.hidden(&layout, &monitor, taken, agent.as_ref());
            // The pictures of a turned monitor and of its windows don't fit each other.
            let whole = Area::of(&monitor);
            let place = agent
                .as_ref()
                .map(|w| Area::new(w.at, w.size))
                .filter(|p| monitor.transform == 0 && p.within(whole));
            if let Some(until) = hidden.goes(whole, place).filter(|until| *until <= end) {
                self.keep_up(output, until)?;
                continue;
            }
            let pointers = match self.pointed.patches(&layout, &monitor, Instant::now()) {
                Ok(pointers) => pointers,
                Err(InTheWay) if !asked => {
                    asked = true;
                    self.unpoint(output)?;
                    continue;
                }
                // The shell doesn't answer: it is a small thing to have in the picture.
                Err(InTheWay) => Vec::new(),
            };
            return Ok(Clear {
                pointers,
                window: agent.zip(place),
                layout,
                monitor,
                hidden,
            });
        }
    }

    /// Covers skyarch's chats and cards in `frame`, a picture of the output that is `clear`. Gives
    /// the areas covered, in the frame's pixels.
    ///
    /// Where the agent's window lies over a chat, or took the place of one, the window's own
    /// picture is drawn, which has nothing of what is under it: the agent sees its window whole.
    fn cover(&mut self, frame: &mut Frame, clear: &Clear) -> Vec<Rect> {
        let Clear {
            monitor,
            hidden: Hidden { above, below },
            window,
            pointers,
            ..
        } = clear;
        // Those of one window follow each other: its picture is taken once.
        let mut picture: Option<(Address, Option<Frame>)> = None;
        for (window, area) in pointers {
            if picture.as_ref().is_none_or(|(of, _)| *of != window.address) {
                let taken = self.picture_of(window).inspect_err(|e| {
                    eprintln!("skyarchd: the agent's pointer stays in its picture: {e}");
                });
                picture = Some((window.address, taken.ok()));
            }
            let Some((_, Some(picture))) = &picture else {
                continue;
            };
            let place = Area::new(window.at, window.size).exact(monitor, frame.width, frame.height);
            let area = area.pixels(monitor, frame.width, frame.height);
            let Some((place, area)) = place.zip(area) else {
                continue;
            };
            frame.draw(picture, place, area);
        }
        let window = window
            .as_ref()
            .filter(|(_, place)| below.iter().any(|(a, _)| a.meets(*place)));
        let drawn = window.and_then(|(window, place)| {
            let whole = place.exact(monitor, frame.width, frame.height)?;
            // As new as the screen's: asked for, and it comes at once if anything changed.
            let picture = self
                .settle_window(window, FRAME_WAIT, LOOK_TIMEOUT)
                .inspect_err(|e| eprintln!("skyarchd: the agent's window stays covered: {e}"))
                .ok()?;
            Some((picture.frame, whole))
        });
        let (width, height) = (frame.width, frame.height);
        let pixels = |a: &Area| a.pixels(monitor, width, height);
        let above: Vec<Rect> = above.iter().filter_map(pixels).collect();
        let below = below.iter().filter_map(|(a, _)| pixels(a)).collect();
        let drawn = drawn.as_ref().map(|(picture, place)| (picture, *place));
        paint(frame, &above, below, drawn)
    }

    /// The areas a picture of `monitor` as it was at `taken` must not show.
    fn hidden(
        &self,
        layout: &Desk,
        monitor: &Monitor,
        taken: Instant,
        agent: Option<&Window>,
    ) -> Hidden {
        let Covers {
            now,
            lately,
            unsure,
        } = self.own.covers(taken);
        let mut hidden = Hidden::default();
        for (window, area) in now {
            let under = agent
                .zip(window)
                .is_some_and(|(agent, w)| own::over(&layout.windows, agent, w));
            if under {
                hidden.below.push((area, None));
            } else {
                hidden.above.push(area);
            }
        }
        // The bar has the words of a request that runs: another chat's, when one does.
        let others = |c: &Arc<Chats>| c.others(self.serving, own::FADE);
        if self.chats.as_ref().is_some_and(others) {
            hidden.above.extend(own::bars(layout));
        }
        let lately = lately.into_iter().map(|(area, until)| (area, Some(until)));
        hidden.below.extend(lately);
        // One nobody saw may be anywhere.
        let anywhere = unsure.map(|until| (Area::of(monitor), Some(until)));
        hidden.below.extend(anywhere);
        hidden
    }

    /// Where skyarch's own chats and cards are.
    pub fn own(&self) -> &Arc<Own> {
        &self.own
    }

    /// The window the agent works in, unless it is one of skyarch's: what its text and controls
    /// are read from for a model.
    pub fn agent_window_to_read(&self) -> Option<Window> {
        self.agent_window()
            .ok()
            .flatten()
            .filter(|w| !self.own.holds(w))
    }

    /// Types for the compositor's keyboard layout as it is now: the person, their config or the
    /// `keyboard-layout` setting may have changed it since the last keys.
    fn follow_layout(&mut self) -> Result<(), Error> {
        let keyboard = self.hyprland.keyboard_layout()?;
        if keyboard != self.keyboard {
            let layout = compile(&keyboard)?;
            self.session.set_layout(layout.clone());
            self.layout = layout;
            self.keyboard = keyboard;
        }
        Ok(())
    }

    /// The computer's settings.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The computer's settings, to change them.
    pub fn settings_mut(&mut self) -> &mut Settings {
        &mut self.settings
    }

    /// Hyprland.
    pub fn hyprland(&self) -> &Instance {
        &self.hyprland
    }

    /// The window with keyboard focus, if any.
    pub fn focused_window(&self) -> Result<Option<Window>, Error> {
        Ok(self.hyprland.active_window()?)
    }

    /// Whether `window` surely has the person's keyboard. While a layer has it, such as the conversation's
    /// card that the person types in, no window does, though Hyprland still calls the one in front the
    /// active one: its application was told that it isn't, and says no more what has the focus in it than
    /// one behind. A layer's name doesn't say: the card that asks about a picture of the screen takes no
    /// keys, and what an area is drawn on does.
    pub fn has_keyboard(&self, window: &Window) -> bool {
        let front = self.hyprland.active_window().ok().flatten();
        types_in(front.as_ref(), &self.hyprland.keyboard_held(), window)
    }

    /// Whether a surface of skyarch's lies over `window`, or has the keyboard ([`veils`]).
    pub fn veiled(&self, window: &Window) -> Result<bool, Error> {
        let (monitors, windows) = (self.hyprland.monitors()?, self.hyprland.windows()?);
        let layers = self.hyprland.layers()?;
        let own = |w: &Window| self.own.holds(w);
        // Not known counts as held.
        let held = self.hyprland.keyboard_held().unwrap_or(true);
        Ok(veils(held, &layers, &windows, &monitors, window, own))
    }

    /// Whether another program's window lies over some of `window`.
    pub fn overlapped(&self, window: &Window) -> Result<bool, Error> {
        let (monitors, windows) = (self.hyprland.monitors()?, self.hyprland.windows()?);
        let own = |w: &Window| self.own.holds(w);
        Ok(overlapped(&windows, &monitors, window, own))
    }

    /// The class of another program's window that is over `window` at one of its `places`.
    pub fn covered_by(&self, window: &Window, places: &[Point]) -> Result<Option<String>, Error> {
        let (monitors, windows) = (self.hyprland.monitors()?, self.hyprland.windows()?);
        let own = |w: &Window| self.own.holds(w);
        Ok(covered_by(&windows, &monitors, window, places, own))
    }

    /// Whether a surface of skyarch's is what lies over `window` at `at`.
    pub fn under_shell(&self, window: &Window, at: Point) -> Result<bool, Error> {
        let (monitors, windows) = (self.hyprland.monitors()?, self.hyprland.windows()?);
        let layers = self.hyprland.layers()?;
        let own = |w: &Window| self.own.holds(w);
        Ok(under_shell(&layers, &windows, &monitors, window, at, own))
    }

    /// Waits until the monitor of the agent's window has been still for a moment.
    pub fn settle_agent(&mut self) -> Result<bool, Error> {
        self.follow_opened()?;
        let monitors = self.monitors_in_sight()?;
        let still = match self.agent_window()? {
            Some(window) if !shown(&window, &monitors) => {
                self.settle_window(&window, QUIET, SETTLE_TIMEOUT)?.still
            }
            window => {
                let output = self.agent_monitor()?;
                self.settle_following(&output, window, SETTLE_TIMEOUT)?
                    .still
            }
        };
        self.follow_opened()?;
        self.keyboard_back();
        Ok(still)
    }

    /// Waits until the agent's `window` on `output` is still, and then a dialog the last action
    /// opened meanwhile, which became the agent's window.
    fn settle_following(
        &mut self,
        output: &str,
        window: Option<Window>,
        timeout: Duration,
    ) -> Result<Settled, Error> {
        let started = Instant::now();
        let settled = self.settle(output, window.as_ref(), QUIET, timeout, true)?;
        self.follow_opened()?;
        let now = self.agent_window()?;
        if now.as_ref().map(|w| w.address) == window.map(|w| w.address) {
            return Ok(settled);
        }
        let left = timeout.saturating_sub(started.elapsed()).max(QUIET);
        let mut changes = settled.changes;
        let settled = self.settle(output, now.as_ref(), QUIET, left, true)?;
        changes.extend(settled.changes);
        Ok(Settled { changes, ..settled })
    }

    /// What the agent sees while its window's workspace isn't shown: that window alone, captured
    /// on its own, which Hyprland renders for the capture.
    fn observe_window(
        &mut self,
        window: &Window,
        monitors: &[Monitor],
        timeout: Duration,
        max_width: u32,
        max_height: u32,
    ) -> Result<Observation, Error> {
        let started = Instant::now();
        let Settled {
            mut frame,
            still: settled,
            changes,
        } = self.settle_window(window, QUIET, timeout)?;
        let settle_ms = started.elapsed().as_millis() as u64;
        let layout = self.own.look(&self.hyprland)?;
        let own = self.own.holds(window);
        if own {
            frame.cover(EVERYTHING, own::COVER);
        }
        self.follow_opened()?;
        let agent = self.agent_window()?;
        let encoding = Instant::now();
        let (width, height, rgb) = frame.rgb_scaled(max_width, max_height);
        let png = encode_png(width, height, &rgb)?;
        let encode_ms = encoding.elapsed().as_millis() as u64;
        let monitor = monitors
            .iter()
            .find(|m| m.id == window.monitor)
            .or(monitors.first())
            .cloned()
            .ok_or("Hyprland has no monitors")?;
        // The windows of its workspace, as the model would see them there.
        let is_own = |window: &Window| self.own.holds(window);
        let settings = self.settings_open(&layout.windows, &window.workspace);
        let (windows, elsewhere) = listed(layout.windows, &window.workspace, is_own);
        let whole = Rect {
            x: 0,
            y: 0,
            width,
            height,
        };
        Ok(Observation {
            png,
            width,
            height,
            monitor,
            windows,
            elsewhere,
            settings,
            agent: agent.map(|w| w.address),
            view: Some([window.at[0], window.at[1], window.size[0], window.size[1]]),
            clicks: gives_clicks(self.clicks_in_windows, window),
            settled,
            settle_ms,
            changes,
            encode_ms,
            covered: own.then_some(whole).into_iter().collect(),
            // The window alone is in it.
            card: false,
        })
    }

    /// Waits until `window`'s own capture has been still for `quiet`, at most `timeout`.
    fn settle_window(
        &mut self,
        window: &Window,
        quiet: Duration,
        timeout: Duration,
    ) -> Result<Settled, Error> {
        self.keep_rendering(window);
        if !self.windows.contains_key(&window.address) {
            let toplevels = self.session.toplevels()?;
            let identifier = identifier_for(window, &toplevels).ok_or_else(|| {
                format!(
                    "{} ({}) isn't among the windows the compositor lets capture",
                    window.class, window.address
                )
            })?;
            let capture = self.session.capture_window(&identifier, false)?;
            self.windows.insert(
                window.address,
                Screen {
                    capture,
                    latest: None,
                    latest_at: None,
                },
            );
        }
        let screen = self
            .windows
            .get_mut(&window.address)
            .expect("inserted above");
        let held = screen.latest.clone();
        let held_at = held.as_ref().map(|f| f.captured);
        let settled = self.session.settle(
            &mut screen.capture,
            quiet,
            timeout,
            held,
            &mut Vec::new,
            &|| !stops::stopped(),
        )?;
        self.acted.remove(&self.serving);
        if held_at != Some(settled.frame.captured) {
            screen.latest_at = Some(SystemTime::now());
        }
        screen.latest = Some(settled.frame.clone());
        self.goes_on(true)?;
        Ok(settled)
    }

    /// Asks Hyprland to go on rendering `window` while its workspace isn't shown. A hidden window
    /// is suspended, and a suspended application stops drawing, so its capture would show its last
    /// picture. `render_unfocused` keeps it unsuspended and sends it frames (with skyarch's
    /// Hyprland patch; stock 0.57 still suspends it). Undone by `stop_rendering`.
    fn keep_rendering(&mut self, window: &Window) {
        if !self.rendering.insert(window.address) {
            return;
        }
        if let Err(e) = self.set_render_unfocused(window.address, "1") {
            eprintln!(
                "skyarchd: {} keeps its last picture while not shown: {e}",
                window.class
            );
        }
    }

    /// Lets the windows `keep_rendering` marked be suspended again when hidden, as any other
    /// window. `unset` drops only skyarch's value, not a rule of the user's.
    fn stop_rendering(&mut self) {
        for address in std::mem::take(&mut self.rendering) {
            // A window that has closed since has nothing to undo.
            let _ = self.set_render_unfocused(address, "unset");
        }
    }

    fn set_render_unfocused(&self, window: Address, value: &str) -> Result<(), Error> {
        self.hyprland.dispatch(&format!(
            "hl.dsp.window.set_prop({{ prop = \"render_unfocused\", value = {}, window = {} }})",
            lua_string(value),
            lua_string(&format!("address:{window}")),
        ))?;
        Ok(())
    }

    /// Refuses the pointer while the agent's window isn't shown: it would click the user's
    /// screen, not that window. Refuses it too where it would land in a window another request
    /// holds.
    pub fn pointer_reaches(&self, at: Option<Point>) -> Result<(), Error> {
        if self.work().is_none() {
            return Ok(());
        }
        let monitors = self.hyprland.monitors()?;
        if let Some(at) = at
            && let Some(window) = window_at(&self.hyprland.windows()?, &monitors, at)
        {
            self.not_held(&window)?;
        }
        let Some(window) = self.agent_window()? else {
            return Ok(());
        };
        self.not_held(&window)?;
        if shown(&window, &self.monitors_in_sight()?) {
            return Ok(());
        }
        let why = match shown(&window, &monitors) {
            true => format!(
                "the user has the map of all workspaces open over {}",
                window.class
            ),
            false => not_shown(&window),
        };
        Err(format!("{why}: the pointer would be used on the user's screen instead").into())
    }

    /// Request `request` (`goal`, in the user's words) of the conversation `chat` begins, in the
    /// window it is about ([`asked_about`]), if the workspace the user is on has one. Until it
    /// ends, the agent's focus moves only with what it does: a window it opens, or its action
    /// opened (a dialog), or a window it clicks in. `arrived` is what was in front of the user when they
    /// asked ([`asked_from`]).
    pub fn begin_request(
        &mut self,
        request: u32,
        chat: Option<&str>,
        goal: &str,
        arrived: Option<&Window>,
    ) -> Result<(), Error> {
        let left = self
            .left_off
            .iter()
            .find(|(c, _)| Some(c.as_str()) == chat)
            .map(|(_, left)| *left);
        let (windows, monitors) = (self.hyprland.windows()?, self.hyprland.monitors()?);
        let window = asked_about(&windows, &monitors, left);
        let asked_in = followed_up(&windows, &monitors, left).or(arrived);
        if self.alone.is_none() {
            // Without it nothing is dragged behind the user's window.
            self.alone = self.session.watch_unused(LEFT_ALONE).ok();
        }
        let work = Work {
            chat: chat.filter(|c| !c.is_empty()).map(str::to_owned),
            goal: goal.to_owned(),
            focus: window.as_ref().map(AgentFocus::of),
            asked_in: asked_in.map(|w| (w.address, w.stable_id.clone())),
            around: (self.said_before.iter())
                .find(|(c, _)| Some(c.as_str()) == chat)
                .map(|(_, said)| said.clone())
                .unwrap_or_default(),
            ..Work::default()
        };
        self.begins(request, work);
        Ok(())
    }

    fn begins(&mut self, request: u32, work: Work) {
        entries::begin(request, self.hyprland.pid());
        startup::begin(request, &self.hyprland);
        let seen = self.uses.count;
        self.works.insert(request, Work { seen, ..work });
        self.tell_whereabouts();
    }

    /// Request `request` of a developer agent in a terminal begins, which may use only what is `within` that. It is in no
    /// window until it looks or opens one.
    pub fn begin_within(&mut self, request: u32, goal: &str, within: Within) {
        if self.alone.is_none() {
            self.alone = self.session.watch_unused(LEFT_ALONE).ok();
        }
        let work = Work {
            goal: goal.to_owned(),
            place: u32::try_from(within.workspace).ok(),
            within: Some(within),
            ..Work::default()
        };
        self.begins(request, work);
    }

    /// The same request goes on `within` that: the person may have moved its terminal, or the window it worked in,
    /// since. With `looks` it goes to a window if it is in none: to `last`, else to the one there that had the focus
    /// last.
    pub fn keep_within(
        &mut self,
        within: Within,
        looks: bool,
        last: Option<Address>,
    ) -> Result<(), Error> {
        let agent = self.agent_window()?;
        let windows = self.hyprland.windows()?;
        let place = u32::try_from(within.workspace).ok();
        let moved = self.work().and_then(|w| w.within.as_ref()) != Some(&within);
        let Some(work) = self.work_mut() else {
            return Ok(());
        };
        work.place = place;
        work.within = Some(within.clone());
        if moved || agent.is_none_or(|w| within.outside(&w).is_some()) {
            work.go_elsewhere(None, place);
        }
        if !looks || self.work().is_none_or(|w| w.focus.is_some()) {
            return Ok(());
        }
        let free = |w: &&Window| {
            !w.hidden
                && w.workspace.id == within.workspace
                && !self.own.holds(w)
                && self.why_held(w).is_none()
        };
        let there = || windows.iter().filter(free);
        let to = there().find(|w| Some(w.address) == last);
        let to = to.or_else(|| focused_last(there()));
        let focus = to.map(AgentFocus::of);
        if focus.is_none() && self.monitor_within(&self.hyprland.monitors()?).is_none() {
            return Err(
                "not done: there is no window but your terminal on its workspace, which isn't on the screen \
                 now. Launch what you want to use, or start it yourself, and observe then"
                    .into(),
            );
        }
        if let Some(work) = self.work_mut() {
            work.focus = focus;
        }
        Ok(())
    }

    /// The window the request served now works in, if it is in one.
    pub fn works_at(&self) -> Option<Address> {
        self.work()?.focus.map(|focus| focus.window)
    }

    /// Of a request that may use only its terminal's workspace: the one of `monitors` that shows it, and nothing over
    /// it.
    fn monitor_within<'m>(&self, monitors: &'m [Monitor]) -> Option<&'m Monitor> {
        let within = self.work()?.within.as_ref()?;
        monitors.iter().find(|m| {
            !m.disabled
                && m.active_workspace.id == within.workspace
                && m.special_workspace.name.is_empty()
        })
    }

    /// Whether `window` is the terminal that the agent served now runs in.
    pub fn is_its_terminal(&self, window: &Window) -> bool {
        let within = self.work().and_then(|w| w.within.as_ref());
        within.is_some_and(|within| within.is_terminal(window))
    }

    /// Whether the request served now may know of `window`.
    pub fn may_know(&self, window: &Window) -> bool {
        let within = self.work().and_then(|w| w.within.as_ref());
        within.is_none_or(|within| within.elsewhere(window).is_none())
    }

    /// [`settings_told`] of those `windows` that the request may know of.
    fn settings_open(&self, windows: &[Window], here: &WorkspaceRef) -> Option<String> {
        let known: Vec<Window> = (windows.iter().filter(|w| self.may_know(w)).cloned()).collect();
        settings_told(&known, Some(here))
    }

    /// The request, which the desktop serves now, is over: the windows it held are free again.
    pub fn end_request(&mut self, request: u32) {
        entries::end(request, self.hyprland.pid());
        startup::end(request, &self.hyprland);
        self.keyboard_back();
        self.leave_off();
        self.ends_behind(request);
        let chat = self.works.get(&request).and_then(|w| w.chat.as_deref());
        crate::commands::over(request, chat);
        self.works.remove(&request);
        self.pointed.over(request, Instant::now());
        self.acted.remove(&Some(request));
        // What every running request has seen needs no telling.
        self.uses.forget(self.works.values().map(|w| w.seen).min());
        if self.works.is_empty() {
            self.alone = None;
            self.windows.clear();
            self.stop_rendering();
            self.typed.clear();
            self.forget_lines();
        }
    }

    /// No request runs any more: what they typed in terminals isn't kept, only that something of it may
    /// still be on a line.
    fn forget_lines(&mut self) {
        self.lines.retain(|_, line| {
            line.forget();
            line.may_hold()
        });
        if !self.lines.is_empty()
            && let Ok(open) = self.hyprland.windows()
        {
            self.lines
                .retain(|window, _| open.iter().any(|w| w.address == *window));
        }
    }

    /// Notes where the request served now leaves off, for the next one in its conversation.
    fn leave_off(&mut self) {
        let Some(chat) = self.work().and_then(|w| w.chat.clone()) else {
            return;
        };
        self.said_before.retain(|(c, _)| *c != chat);
        if self.said_before.len() >= MAX_LEFT_OFF {
            self.said_before.pop_front();
        }
        let said = self
            .work()
            .map(|w| [&w.heard[..], std::slice::from_ref(&w.goal)].concat());
        self.said_before
            .push_back((chat.clone(), said.unwrap_or_default()));
        self.left_off.retain(|(c, _)| *c != chat);
        // Hyprland not answering only costs the next request its hint.
        let (Ok(Some(window)), Ok(windows)) = (self.agent_window(), self.hyprland.windows()) else {
            return;
        };
        if self.left_off.len() >= MAX_LEFT_OFF {
            self.left_off.pop_front();
        }
        let left = LeftOff {
            window: window.address,
            user: user_focus(&windows),
        };
        self.left_off.push_back((chat, left));
    }

    /// Notes that `text` was put into `window`. At a password prompt of a terminal it never shows,
    /// and no later card is to miss it.
    pub fn note_typed(&mut self, window: &Window, text: &str) {
        let hidden = stands(text).is_some() && self.hides(window);
        self.note_hidden(window, text, hidden);
    }

    /// Whether a terminal hides what is typed in `window`: a password prompt, or what may be one.
    fn hides(&self, window: &Window) -> bool {
        Kitty::for_window(window).is_some_and(|kitty| kitty.asks() != Asks::No)
    }

    /// The same as [`Desktop::note_typed`], where it is known whether the text is `hidden`.
    fn note_hidden(&mut self, window: &Window, text: &str, hidden: bool) {
        let typed = Typed {
            text: stands(text).filter(|_| !hidden),
            into: None,
            escape: false,
            at: Instant::now(),
        };
        self.typed.insert(window.address, typed);
    }

    /// Notes which control of `window` the text went into that was typed there from `began` on. One
    /// that was refused before leaves what was typed earlier as it was.
    pub fn typed_into(&mut self, window: &Window, control: Node, began: Instant) {
        if let Some(typed) = self.typed.get_mut(&window.address) {
            typed.went_into(control, began);
        }
    }

    /// What was typed last in `window` shows there: nothing has to wait for it any more, and what the
    /// person makes of it isn't a part of it missing.
    pub fn typed_shows(&mut self, window: &Window) {
        if let Some(typed) = self.typed.get_mut(&window.address) {
            typed.text = None;
        }
        if let Some(line) = self.lines.get_mut(&window.address) {
            line.seen();
        }
    }

    /// Notes that keys were pressed in `window`, the last of them Escape or not.
    fn note_pressed(&mut self, window: &Window, escape: bool) {
        let typed = Typed {
            text: None,
            into: None,
            escape,
            at: Instant::now(),
        };
        self.typed.insert(window.address, typed);
    }

    /// Whether the agent is in `window`, its own, only because the one it launched or switched to has
    /// closed, and it hasn't looked since.
    pub fn strayed(&self, window: &Window) -> bool {
        self.work().is_some_and(|work| work.strayed(window))
    }

    /// The window that is there in place of the one at `address`, which the agent launched and which was
    /// a splash screen; itself for any other.
    pub fn in_place_of(&self, address: Address) -> Address {
        let followed = self.work().map_or(&[][..], |work| &work.followed);
        followed
            .iter()
            .fold(address, |at, (was, now)| match at == *was {
                true => *now,
                false => at,
            })
    }

    /// The agent goes on to the next window of the application it launched when the first has closed, as
    /// a splash screen does; that may take its time to come. The window, if there is one. Where none can be
    /// told to be the application's, the agent has to look ([`Desktop::strayed`]).
    fn follow_launched(&mut self) -> Result<Option<Window>, Error> {
        let Some(work) = self.work() else {
            return Ok(None);
        };
        let Some(starting) = work.starting.clone() else {
            return Ok(None);
        };
        let there = work.focus.is_some_and(|f| f.window == starting.window);
        if !there || starting.at.elapsed() > LAUNCH_TIMEOUT {
            self.started();
            return Ok(None);
        }
        let mut until = None;
        loop {
            let windows = self.hyprland.windows()?;
            if windows.iter().any(|w| w.address == starting.window) {
                return Ok(None);
            }
            let free = |w: &&Window| !self.own.holds(w) && self.why_held(w).is_none();
            let next = starting.next(windows.iter().filter(free), processes::descends);
            if let Some(next) = next.cloned() {
                self.work_in(&next);
                if let Some(work) = self.work_mut() {
                    work.goes_to(&next);
                    work.launched = Some((next.address, next.stable_id.clone()));
                    work.followed.push((starting.window, next.address));
                    work.starting = Some(Starting {
                        window: next.address,
                        pid: next.pid,
                        ..starting
                    });
                }
                return Ok(Some(next));
            }
            if Instant::now() >= *until.get_or_insert_with(|| Instant::now() + AFTER_SPLASH) {
                self.started();
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(50));
            self.go_on(false)?;
        }
    }

    /// The application launched last has the window it is to have.
    fn started(&mut self) {
        if let Some(work) = self.work_mut() {
            work.starting = None;
        }
    }

    /// Whether `window` is the one that the request opened last by launching its application.
    pub fn launched(&self, window: &Window) -> bool {
        self.work()
            .and_then(|work| work.launched.as_ref())
            .is_some_and(|(address, id)| *address == window.address && *id == window.stable_id)
    }

    /// Whether the agent pressed Escape in `window` just now, and nothing since.
    pub fn just_escaped(&self, window: &Window) -> bool {
        self.typed_in(window)
            .is_some_and(|t| t.escape && t.at.elapsed() < ESCAPED)
    }

    /// The agent's last input in `window`, if it had any.
    pub fn typed_in(&self, window: &Window) -> Option<&Typed> {
        self.typed.get(&window.address)
    }

    /// Which request the desktop serves now (`None`: none, keys go to the focused window). The
    /// seat sets it when a thread takes the desktop.
    pub fn serve(&mut self, request: Option<u32>) {
        self.serving = request;
        self.gave_up = None;
        stops::serves(request.and_then(|asked| Some((self.chats.clone()?, asked))));
    }

    /// The actions from here on are for a harness that says with `gave_up` when it no longer waits.
    pub fn carries_out(&mut self, gave_up: &Arc<AtomicBool>) {
        self.gave_up = Some(gave_up.clone());
        stops::carries_out(gave_up);
    }

    /// Refuses to go on once the person stopped the request served, or its harness gave up, or the
    /// screen is locked; `begun` says that part of the action was done. Asked right before anything
    /// is done on the screen, and between the parts of what takes a while.
    pub fn go_on(&self, begun: bool) -> Result<(), Stopped> {
        self.goes_on(begun)?;
        self.locked.refuses(begun)
    }

    pub fn locked(&self) -> &Locked {
        &self.locked
    }

    /// Whether the screen may be told of: not while it's locked.
    pub fn in_sight(&self) -> Result<(), Stopped> {
        self.locked.refuses(false)
    }

    /// Whether the screen is locked, or will be in a moment: Hyprland is asked, too.
    pub fn is_locked(&self) -> bool {
        self.locked.is_locked(&self.hyprland)
    }

    /// The same as [`Desktop::go_on`] before `action`, which may have nothing to do with the screen.
    pub fn may_begin(&self, action: &Action) -> Result<(), Stopped> {
        self.locked.may_begin(action, self.goes_on(false))
    }

    /// Whether the person or the harness stopped it.
    pub(crate) fn goes_on(&self, begun: bool) -> Result<(), Stopped> {
        let stopping = self
            .serving
            .zip(self.chats.as_ref())
            .is_some_and(|(asked, chats)| chats.stopping(asked));
        let gave_up = self
            .gave_up
            .as_ref()
            .is_some_and(|gave_up| gave_up.load(Ordering::SeqCst));
        Stopped::over(stopping, gave_up, begun)
    }

    /// The request the desktop serves now, if any.
    pub fn serving(&self) -> Option<u32> {
        self.serving
    }

    /// Whether the person calls the workflow `skill` in the request served now.
    pub fn is_called(&self, skill: &str) -> bool {
        let asked = self.serving.zip(self.chats.as_ref());
        asked.is_some_and(|(asked, chats)| chats.called_in(asked).iter().any(|id| id == skill))
    }

    /// Has the chats told which windows each request holds.
    pub fn tell_claims(&mut self, chats: Arc<Chats>) {
        self.chats = Some(chats);
    }

    /// Has the chats told where the request served now works.
    fn tell_whereabouts(&self) {
        if let (Some(request), Some(work), Some(chats)) = (self.serving, self.work(), &self.chats) {
            let (window, workspace) = work.whereabouts();
            chats.works_in(request, window, workspace);
        }
    }

    /// The monitors as the agent has them: nothing is shown on one that the map of all workspaces lies over
    /// ([`beneath_overview`]).
    fn monitors_in_sight(&self) -> Result<Vec<Monitor>, Error> {
        let layers = self.hyprland.layers()?;
        Ok(beneath_overview(
            self.hyprland.monitors()?,
            &layers,
            is_shell,
        ))
    }

    fn work(&self) -> Option<&Work> {
        self.serving.and_then(|r| self.works.get(&r))
    }

    /// What the user last asked for in the request served now, in their words: the request, or what they wrote
    /// while it ran.
    pub fn request(&self) -> Option<&str> {
        self.work().map(Work::last_said)
    }

    /// Of the same, what tells whether they asked to go to workspace `number`: the last that says anything
    /// of it.
    pub fn request_about(&self, number: u32) -> Option<&str> {
        self.work().map(|w| w.about_workspace(number))
    }

    /// The agent has read `text`, which the user wrote while the request served now ran.
    pub fn heard(&mut self, text: &str) {
        if let Some(work) = self.work_mut() {
            work.heard.push(text.to_owned());
            work.asked.heard();
        }
    }

    /// The person answered questions in the request served now, as `text` has them.
    pub fn answered(&mut self, text: &str) {
        if let Some(work) = self.work_mut() {
            work.around.push(text.to_owned());
        }
    }

    /// Whether the person asked for `setting` to become `value`: in the request served now, in what they wrote or
    /// answered since, in the one before it in the conversation, or by a skill of theirs that it follows. What the agent
    /// only read on a page or in a file is none of these. Outside a request the person themselves asks.
    pub fn asked_for_setting(&self, setting: &str, value: &str) -> bool {
        let Some(work) = self.work() else {
            return self.serving.is_none();
        };
        let said = (work.heard.iter().chain(&work.around)).chain([&work.goal]);
        let words: Vec<String> = said.flat_map(|text| settings::pick::words(text)).collect();
        if self.settings.is_asked_for(setting, value, &words) {
            return true;
        }
        let called = (self.serving.zip(self.chats.as_ref()))
            .map(|(request, chats)| chats.called_in(request))
            .unwrap_or_default();
        skills_followed(&called, &words).iter().any(|body| {
            self.settings
                .is_asked_for(setting, value, &settings::pick::words(body))
        })
    }

    /// What was asked of the person in the request served, if any.
    pub fn asked_mut(&mut self) -> Option<&mut Asked> {
        self.work_mut().map(|w| &mut w.asked)
    }

    fn work_mut(&mut self) -> Option<&mut Work> {
        self.serving.and_then(|r| self.works.get_mut(&r))
    }

    /// The goal of another running request that holds `window`, if one does.
    fn held_by(&self, window: Address) -> Option<&str> {
        holder(&self.works, self.serving, window)
    }

    /// Whether a request that runs works in a window of one of the processes `pids`.
    pub fn works_in_any(&self, pids: &[u32]) -> bool {
        let claimed = |w: &Window| {
            let mut works = self.works.values();
            works.any(|work| {
                work.claimed
                    .iter()
                    .any(|(address, _)| *address == w.address)
            })
        };
        let windows = self.hyprland.windows().unwrap_or_default();
        windows
            .iter()
            .any(|w| u32::try_from(w.pid).is_ok_and(|pid| pids.contains(&pid)) && claimed(w))
    }

    /// Why another request keeps `action` from being done, if one does: it holds a window the
    /// action is done in or goes to, or it used one after this request last looked, whether it
    /// still runs or not. What was planned on the screen before that isn't done blindly.
    pub fn busy(&self, action: &Action) -> Result<Option<Busy>, Error> {
        let Some(work) = self.work() else {
            return Ok(None);
        };
        let windows = self.hyprland.windows()?;
        let agent = self.agent_window()?;
        let acted = acted_in(action, agent.as_ref(), &windows, &self.monitors_in_sight()?);
        // The pointer is refused too while the agent's own window is held.
        let pointer = matches!(action, Action::Click { .. } | Action::Drag { .. });
        let named = addressed(action);
        let named = windows.iter().find(|w| Some(w.address) == named);
        let held = acted
            .iter()
            .chain(named)
            .chain(agent.as_ref().filter(|_| pointer))
            .find_map(|w| self.why_held(w));
        if let Some(why) = held {
            return Ok(Some(Busy::Held(why)));
        }
        // Going to a window changes nothing in it; closing it does.
        let closed = named.filter(|_| matches!(action, Action::Close { .. }));
        Ok(acted.iter().chain(closed).find_map(|w| {
            let goal = self.uses.since(work.seen, self.serving, w.address)?;
            Some(Busy::Used(format!(
                "another chat ({goal:?}) used {} after you last looked at it: look again, what \
                 is there now may be that chat's",
                w.class
            )))
        }))
    }

    /// Refuses `action` when another request keeps it from being done (see [`Desktop::busy`]), or
    /// when it is for the keyboard and there is no window to have it.
    pub fn window_free(&self, action: &Action) -> Result<(), Error> {
        let keyboard = matches!(action, Action::Type { .. } | Action::Key { .. });
        if keyboard && self.agent_window()?.is_none() {
            return Err(NO_WINDOW.into());
        }
        self.busy(action)?
            .map_or(Ok(()), |busy| Err(busy.to_string().into()))
    }

    /// Refuses `window` while another request holds it: two chats typing into one window would
    /// garble both.
    pub(crate) fn not_held(&self, window: &Window) -> Result<(), Error> {
        self.why_held(window).map_or(Ok(()), |why| Err(why.into()))
    }

    /// That another request holds `window`, in words for the model, if one does.
    /// Or that it isn't one the request may use at all.
    fn why_held(&self, window: &Window) -> Option<String> {
        let within = self.work().and_then(|w| w.within.as_ref());
        within
            .and_then(|within| within.outside(window))
            .or_else(|| self.why_others(window))
    }

    fn why_others(&self, window: &Window) -> Option<String> {
        let goal = self.held_by(window.address)?;
        Some(format!(
            "{} is in use by another chat ({goal:?}): work in another window, or say so and stop",
            window.class
        ))
    }

    /// The agent used its window in a way the desktop doesn't carry out itself: a control, or
    /// text, through the accessibility tree.
    pub fn worked_here(&mut self) -> Result<(), Error> {
        if let Some(window) = self.agent_window()? {
            self.work_in(&window);
            self.tell_whereabouts();
        }
        Ok(())
    }

    /// The windows `action` is done in ([`acted_in`]), or the one it goes to or closes. None for what isn't
    /// done in a window.
    pub fn aimed(&self, action: &Action) -> Result<Vec<Window>, Error> {
        let windows = self.hyprland.windows()?;
        if let Some(address) = addressed(action) {
            let found = windows.into_iter().find(|w| w.address == address);
            return Ok(found.into_iter().collect());
        }
        let agent = self.agent_window()?;
        let monitors = self.monitors_in_sight()?;
        Ok(acted_in(action, agent.as_ref(), &windows, &monitors))
    }

    /// Refuses `action` where it can't be done now without disturbing somebody: in a window
    /// another request holds, or, when it is done with the pointer (`by_pointer`), in one that
    /// isn't shown, unless it is a click that such a window can be given.
    pub fn reaches(&self, action: &Action, by_pointer: bool) -> Result<(), Error> {
        self.window_free(action)?;
        for at in pointed(action).into_iter().filter(|_| by_pointer) {
            match self.unseen()?.filter(|window| inside(window, at)) {
                Some(window) if matches!(action, Action::Click { .. }) => {
                    self.clicks_unseen(&window)?;
                }
                _ => self.pointer_reaches(Some(at))?,
            }
        }
        Ok(())
    }

    /// Holds `window` for the request, without going to it.
    pub fn claim(&mut self, window: &Window) {
        let Some(request) = self.serving else {
            return;
        };
        let Some(work) = self.works.get_mut(&request) else {
            return;
        };
        if !work.claimed.iter().any(|c| c.0 == window.address) {
            work.claimed.push((window.address, window.class.clone()));
            if let Some(chats) = &self.chats {
                chats.windows(request, work.claimed.iter().map(|c| c.1.clone()).collect());
            }
        }
    }

    /// Windows that open from now on aren't the last action's doing: the agent's window stays
    /// what it is until it acts again.
    pub fn forget_action(&mut self) {
        if let Some(work) = self.work_mut() {
            work.before = None;
        }
    }

    /// What `window` shows now, or the monitor where there is no window; around `at`, or all of
    /// it. Captured on its own, a window is seen whatever is over it.
    pub fn picture(&mut self, window: Option<&Window>, at: Option<Point>) -> Result<Frame, Error> {
        const AROUND: [i32; 2] = [160, 64];
        let (frame, origin, width) = match (window, at) {
            (Some(window), _) => {
                let settled = self.settle_window(window, QUIET, LOOK_TIMEOUT)?;
                (settled.frame, window.at, f64::from(window.size[0]))
            }
            (None, Some(at)) => {
                let monitor = self
                    .hyprland
                    .monitors()?
                    .into_iter()
                    .find(|m| {
                        let (x, y) = (f64::from(at.x - m.x), f64::from(at.y - m.y));
                        x >= 0.0
                            && y >= 0.0
                            && x < f64::from(m.width) / m.scale
                            && y < f64::from(m.height) / m.scale
                    })
                    .ok_or("no monitor is there")?;
                self.refresh(&monitor.name)?;
                let frame = self.screen(&monitor.name)?.latest.clone();
                (
                    frame.ok_or("no frame of it yet")?,
                    [monitor.x, monitor.y],
                    f64::from(monitor.width) / monitor.scale,
                )
            }
            (None, None) => return Err("there is no window to look at".into()),
        };
        let Some(at) = at else {
            return Ok(frame);
        };
        let scale = f64::from(frame.width) / width.max(1.0);
        let pixels = |v: i32| (f64::from(v.max(0)) * scale).round() as u32;
        frame
            .crop(Rect {
                x: pixels(at.x - origin[0] - AROUND[0] / 2),
                y: pixels(at.y - origin[1] - AROUND[1] / 2),
                width: pixels(AROUND[0]),
                height: pixels(AROUND[1]),
            })
            .ok_or_else(|| "the place is outside the window".into())
    }

    fn work_in(&mut self, window: &Window) {
        self.claim(window);
        let Some(request) = self.serving else {
            return;
        };
        let Some(work) = self.works.get_mut(&request) else {
            return;
        };
        // Others that looked at it before look again.
        self.uses.note(request, &work.goal, window.address);
        let focus = AgentFocus::of(window);
        if let Some(was) = work.focus.replace(focus)
            && was.window != focus.window
        {
            work.previous.retain(|p| p.window != focus.window);
            work.previous.push(was);
        }
        work.comes_to(window);
    }

    /// The agent goes to the open window at `address`: during a request it becomes the agent's
    /// window (the user's focus stays); outside one, it gets the focus.
    fn work_in_window(&mut self, address: &str) -> Result<Value, Error> {
        let window = self.open_window(address)?;
        if self.work().is_some() {
            self.not_held(&window)?;
            if self.work().is_some_and(|w| w.looked.mistakes(&window)) {
                return Err(ANOTHER.into());
            }
            self.work_in(&window);
            if let Some(work) = self.work_mut() {
                work.looked.chose(&window);
                work.goes_to(&window);
            }
        } else {
            self.hyprland.dispatch(&format!(
                "hl.dsp.focus({{ window = \"address:{}\" }})",
                window.address
            ))?;
        }
        Ok(json!({
            "window": window.address.to_string(),
            "class": window.class,
            "title": self.own.title(&window),
        }))
    }

    /// The open window at `address`.
    fn open_window(&self, address: &str) -> Result<Window, Error> {
        let wanted: Address = address
            .parse()
            .map_err(|_| format!("{address:?} is no window address"))?;
        self.hyprland
            .windows()?
            .into_iter()
            .find(|w| w.address == wanted)
            .ok_or_else(|| format!("no window {address} is open").into())
    }

    /// The open window at `address`, which this request may move: another chat's stays where that works in it.
    pub(crate) fn arrangeable(&self, address: &str) -> Result<Window, Error> {
        let window = self.open_window(address)?;
        if let Some(work) = self.work() {
            // A developer agent's own terminal too.
            let elsewhere = (work.within.as_ref()).and_then(|within| within.elsewhere(&window));
            if let Some(why) = elsewhere.or_else(|| self.why_others(&window)) {
                return Err(why.into());
            }
            if work.looked.mistakes(&window) {
                return Err(ANOTHER.into());
            }
        }
        Ok(window)
    }

    /// How the windows were before the agent arranged them, the latest last.
    pub(crate) fn arranged(&self) -> &[Arranged] {
        &self.arranged
    }

    pub(crate) fn arranged_mut(&mut self) -> &mut Vec<Arranged> {
        &mut self.arranged
    }

    /// Asks the window at `address` to close, as its close button would, and waits until it has.
    /// `closed` in the result says whether it did: an application may ask something first, in the
    /// window itself or in one it `opened`. The agent then works in that one; once the window is gone,
    /// in the one it worked in before.
    fn close(&mut self, address: &str) -> Result<Value, Error> {
        let window = self.open_window(address)?;
        if let Some(work) = self.work() {
            if let Some(why) = work.looked.keeps(&window) {
                return Err(why.into());
            }
            self.not_held(&window)?;
            self.work_in(&window);
            // That it closes now isn't a splash screen's doing.
            self.started();
        }
        self.note_action()?;
        let before: Vec<Address> = self.hyprland.windows()?.iter().map(|w| w.address).collect();
        self.go_on(false)?;
        let target = lua_string(&format!("address:{}", window.address));
        self.hyprland
            .dispatch(&format!("hl.dsp.window.close({{ window = {target} }})"))?;
        let mut result = json!({
            "window": window.address.to_string(),
            "class": window.class,
            "title": self.own.title(&window),
            "closed": false,
        });
        let until = Instant::now() + CLOSES_WITHIN;
        loop {
            let windows = self.hyprland.windows()?;
            if !windows
                .iter()
                .any(|w| w.mapped && w.address == window.address)
            {
                result["closed"] = json!(true);
                return Ok(result);
            }
            if let Some(asks) = self.opened_since(&before, &windows, Some(&window)) {
                result["opened"] = json!(self.own.title(asks));
                return Ok(result);
            }
            if Instant::now() >= until {
                return Ok(result);
            }
            std::thread::sleep(Duration::from_millis(50));
            self.go_on(true)?;
        }
    }

    /// The window among `windows` that an action opened in the `agent`'s window since those `before`
    /// ([`opened`]). Another chat's window is not this one's doing, even when it opened just now.
    fn opened_since<'w>(
        &self,
        before: &[Address],
        windows: &'w [Window],
        agent: Option<&Window>,
    ) -> Option<&'w Window> {
        let portal = |pid| {
            let bus = self.settings.session();
            bus.is_ok_and(|bus| shows_portals(bus, pid))
        };
        let started = |new| agent.is_some_and(|agent| processes::descends(new, agent.pid));
        let address = opened(before, windows, agent, started, portal);
        let window = windows.iter().find(|w| Some(w.address) == address)?;
        self.why_held(window).is_none().then_some(window)
    }

    /// The title of a window that the agent's last action opened, if one did ([`Desktop::note_action`]).
    pub fn opened_by_action(&self) -> Option<String> {
        let (before, _) = self.work()?.before.as_ref()?;
        let windows = self.hyprland.windows().ok()?;
        let agent = self.agent_window().ok()?;
        let window = self.opened_since(before, &windows, agent.as_ref())?;
        Some(self.own.title(window).to_owned())
    }

    /// Shows workspace `number` on the monitor the user is on, or goes to the monitor that shows it.
    /// During a request the agent goes along: it works in the window there that a request asked there
    /// would be about, or in none. Where the request only says that something is there, the agent goes alone,
    /// and the user's view and keyboard stay ([`shows_workspace`]).
    fn go_to_workspace(&mut self, number: u32) -> Result<Value, Error> {
        if !(1..=MAX_WORKSPACE).contains(&number) {
            return Err(format!("workspaces are numbered from 1 to {MAX_WORKSPACE}").into());
        }
        let shown = |hyprland: &Instance| -> Result<bool, Error> {
            Ok(hyprland.active_workspace()?.id == i64::from(number))
        };
        let active = self.hyprland.active_workspace()?.id;
        let already = active == i64::from(number);
        let shows = shows_workspace(self.request_about(number), number, active);
        let alone = !already && shows.is_none();
        if let Some(shows) = shows {
            self.hyprland.dispatch(&shows)?;
            let until = Instant::now() + SHOWN_WITHIN;
            while !shown(&self.hyprland)? {
                if !stops::pause_before(until, Duration::from_millis(20)) {
                    self.go_on(true)?;
                    return Err(format!(
                        "Hyprland was told to show workspace {number}, but doesn't show it"
                    )
                    .into());
                }
            }
        }
        let windows = self.hyprland.windows()?;
        let window = match alone {
            true => last_on(&windows, number).cloned(),
            false => asked_about(&windows, &self.hyprland.monitors()?, None),
        };
        if let Some(work) = self.work_mut() {
            work.go_elsewhere(window.as_ref(), alone.then_some(number));
        }
        let mut result = json!({
            "workspace": number,
            "already": already,
            "window": window.map(|w| w.class),
        });
        if alone {
            result[VIEW_STAYS] = json!(true);
        }
        Ok(result)
    }

    /// What `action` is during a request: the keys that close a window on other desktops
    /// ([`CLOSE_KEYS`]) close the agent's. Anything else is itself. Only a window that was looked at is
    /// closed, or a dialog that opened from it since; why not, otherwise. When a window has gone the
    /// agent is in another, which nobody meant to close. One it went to by a switch is as good as looked
    /// at. With `first`, the action is the first of what
    /// the user asked for in their own words: it is for the window they asked it in, and for no other
    /// that the request began in. A place on the screen is meant as it was when the agent looked
    /// ([`Desktop::still_there`]).
    pub fn meant(&mut self, action: &Action, first: bool) -> Result<Action, String> {
        if self.work().is_none() {
            return Ok(action.clone());
        }
        let error = |e: Error| e.to_string();
        self.still_there(action).map_err(error)?;
        match action {
            Action::Close { window } => {
                let window = self
                    .open_window(window)
                    .map_err(|_| "that window has closed: look at what is there now".to_owned())?;
                let work = self.work().expect("there is a request");
                match work.looked.keeps(&window) {
                    None => Ok(action.clone()),
                    Some(why) => Err(why.into()),
                }
            }
            Action::Focus { window } => {
                // One that isn't there any more is told when it is gone to.
                let window = self.open_window(window).ok();
                let mistaken = self.work().zip(window);
                match mistaken.is_some_and(|(work, window)| work.looked.mistakes(&window)) {
                    true => Err(ANOTHER.into()),
                    false => Ok(action.clone()),
                }
            }
            Action::Key { combos } if closes(combos) => {
                self.follow_opened().map_err(error)?;
                if first {
                    let windows = self.hyprland.windows().map_err(|e| e.to_string())?;
                    let work = self.work_mut().expect("there is a request");
                    let window = work.meant_first(&windows).ok_or(
                        "not done: the window that was in front when this was asked isn't there any \
                         more: look at what is there now",
                    )?;
                    return Ok(Action::Close {
                        window: window.to_string(),
                    });
                }
                let Some(window) = self.agent_window().map_err(error)? else {
                    return Ok(action.clone());
                };
                let looked = self
                    .work()
                    .is_some_and(|w| w.looked.at(window.address) && w.looked.has(&window));
                if !looked {
                    return Err(format!(
                        "not done: {CLOSE_KEYS} would close the window {} {:?}, which isn't the one \
                         last looked at: look at what is there now, then close the one you mean",
                        window.class,
                        self.own.title(&window)
                    ));
                }
                Ok(Action::Close {
                    window: window.address.to_string(),
                })
            }
            _ => Ok(action.clone()),
        }
    }

    /// Whether one of `combos` is a shortcut of the desktop's own ([`is_bound`]), which keys sent to
    /// a window don't reach.
    fn shortcut(&self, combos: &[String]) -> bool {
        let combos: Vec<KeyCombo> = combos
            .iter()
            .filter_map(|c| c.parse().ok())
            .filter(|c: &KeyCombo| !c.types_a_character())
            .collect();
        if combos.is_empty() {
            return false;
        }
        // Hyprland not telling only costs the hint.
        let binds = self.hyprland.binds().unwrap_or_default();
        combos.iter().any(|combo| {
            let position = self.position(combo.keysym).map(|(code, _)| code);
            is_bound(&binds, *combo, position)
        })
    }

    /// The agent is about to act (in a way that may open a window): what windows there are now,
    /// so one its action opens can be told from the rest.
    pub fn note_action(&mut self) -> Result<(), Error> {
        if self.work().is_none() {
            return Ok(());
        }
        let windows = self.hyprland.windows()?;
        self.note_apart(&windows);
        if let Some(window) = self.agent_window()? {
            self.opens_behind(&window, WORKED_IN);
        }
        if let Some(work) = self.work_mut() {
            work.before = Some((windows.iter().map(|w| w.address).collect(), Instant::now()));
        }
        Ok(())
    }

    /// Notes which of `windows` opened after the agent's last action without it going there.
    fn note_apart(&mut self, windows: &[Window]) {
        let Some((before, at)) = self.work().and_then(|w| w.before.as_ref()) else {
            return;
        };
        if at.elapsed() > FOLLOW_WITHIN {
            return;
        }
        let new: Vec<Address> = windows
            .iter()
            .filter(|w| w.mapped && !before.contains(&w.address))
            .filter(|w| !self.own.holds(w) && self.why_held(w).is_none())
            .map(|w| w.address)
            .collect();
        if let Some(work) = self.work_mut() {
            work.opened_apart(&new);
        }
    }

    /// The windows that opened after an action of this request and that the agent isn't in, in words;
    /// each is told once. What an action opens in a program that runs already, or that lets go of what
    /// it starts, can't be told from what the user opens.
    pub fn apart(&mut self) -> Option<String> {
        self.work()?;
        self.follow_opened().ok()?;
        let windows = self.hyprland.windows().ok()?;
        self.note_apart(&windows);
        let told = std::mem::take(&mut self.work_mut()?.apart);
        let told: Vec<String> = windows
            .iter()
            .filter(|w| told.contains(&w.address))
            .map(|w| format!("{} {:?}", w.class, self.own.title(w)))
            .collect();
        (!told.is_empty()).then(|| told.join(" and "))
    }

    /// A window the agent's last action opened becomes the agent's window: keys after ctrl+s go
    /// to the save dialog it opened, as a person's would. So does the window that comes after the splash
    /// screen of an application it launched.
    pub fn follow_opened(&mut self) -> Result<(), Error> {
        self.follow_launched()?;
        let Some((before, at)) = self.work().and_then(|w| w.before.as_ref()) else {
            return Ok(());
        };
        if at.elapsed() > FOLLOW_WITHIN {
            if let Some(work) = self.work_mut() {
                work.before = None;
            }
            return Ok(());
        }
        let windows = self.hyprland.windows()?;
        let agent = self.agent_window()?;
        let opened = self.opened_since(before, &windows, agent.as_ref());
        let Some(window) = opened.cloned() else {
            return Ok(());
        };
        // Before the agent goes there: it tells what it was opened from.
        if let Some(work) = self.work_mut() {
            work.opened(&window);
        }
        self.work_in(&window);
        Ok(())
    }

    /// The title of a dialog that this request's actions opened and that is still open.
    pub fn dialog_left(&self) -> Option<String> {
        let work = self.work().filter(|w| !w.dialogs.is_empty())?;
        let windows = self.hyprland.windows().ok()?;
        Some(self.own.title(work.dialog(&windows)?).to_owned())
    }

    /// The window the agent works in. Gone, the one it worked in before that is still there (the
    /// window a closed dialog belonged to), else the window on its workspace that had the focus
    /// last; outside a request, the focused window.
    pub fn agent_window(&self) -> Result<Option<Window>, Error> {
        let Some(work) = self.work() else {
            return self.focused_window();
        };
        let Some(focus) = work.focus else {
            return Ok(None);
        };
        let windows = self.hyprland.windows()?;
        let found = |focus: &AgentFocus| windows.iter().find(|w| w.address == focus.window);
        if let Some(window) = std::iter::once(&focus)
            .chain(work.previous.iter().rev())
            .find_map(found)
        {
            return Ok(Some(window.clone()));
        }
        let there = windows
            .iter()
            .filter(|w| w.workspace.id == focus.workspace && !self.is_its_terminal(w));
        Ok(focused_last(there).cloned())
    }

    /// Where keys and text go: the agent's window, which then stays the agent's. One that opened
    /// since `judged` was looked at becomes the agent's, but doesn't get them.
    fn keyboard_target(&mut self, judged: Option<Address>) -> Result<Window, Error> {
        self.follow_opened()?;
        let window = self.agent_window()?.ok_or(NO_WINDOW)?;
        still(judged, &window, self.own.title(&window))?;
        self.not_held(&window)?;
        self.work_in(&window);
        Ok(window)
    }

    /// Refuses `action` in a terminal where a password prompt ended with what the agent typed not
    /// entered ([`Left`]), but for the keys that clear the line. A click is refused too: it may paste
    /// there, or move the cursor so that ctrl+u clears only a part.
    pub fn nothing_left(&self, action: &Action) -> Result<(), Error> {
        let applies = match action {
            Action::Key { combos } => {
                let first = combos.first().and_then(|c| c.parse().ok());
                !first.is_some_and(left::clears)
            }
            Action::Type { .. } | Action::Click { .. } | Action::Drag { .. } => true,
            _ => false,
        };
        if applies && !self.left.is_empty() {
            for window in self.aimed(action)? {
                self.panes_for(&window, false)?;
            }
        }
        Ok(())
    }

    /// Whether keys for the agent's window go to a password prompt of a terminal.
    pub fn prompts(&self) -> Prompts {
        let window = self.agent_window().ok().flatten();
        let Some(panes) = window.and_then(|window| self.panes(&window)) else {
            return Prompts {
                ask: true,
                hide: false,
            };
        };
        Prompts {
            ask: panes.iter().any(|pane| pane.asks != Asks::No),
            hide: matches!(&panes[..], [pane] if pane.hides_a_line()),
        }
    }

    /// What the agent typed on the line of a terminal's `window`.
    pub fn line_in(&self, window: Address) -> Line {
        self.lines.get(&window).cloned().unwrap_or_default()
    }

    /// The same, as it is once the program that got the keys may have gone ([`Line::starts`]).
    pub fn line_now(&self, window: &Window) -> Line {
        let mut line = self.line_in(window.address);
        line.starts(Desktop::reader(window).as_ref());
        line
    }

    /// Keys are about to go to `window`, a terminal.
    fn starts_line(&mut self, window: &Window) {
        let reader = Desktop::reader(window);
        let line = self.lines.entry(window.address).or_default();
        line.starts(reader.as_ref());
    }

    fn reader(window: &Window) -> Option<Reader> {
        Kitty::for_window(window)?.reader()
    }

    /// Keys or text were refused in the agent's window, a terminal.
    pub fn refused_there(&mut self) {
        let window = self.agent_window().ok().flatten();
        if let Some((work, window)) = self.work_mut().zip(window) {
            let refused = (window.address, window.stable_id);
            if !work.refused_in.contains(&refused) {
                work.refused_in.push(refused);
            }
        }
    }

    /// The terminals where keys were refused and that may still have on their line what this request
    /// typed: each in words, with that line.
    pub fn left_on_lines(&self) -> Vec<(String, Line)> {
        let refused = self.work().map_or(&[][..], |w| &w.refused_in);
        if refused.is_empty() {
            return Vec::new();
        }
        let windows = self.hyprland.windows().unwrap_or_default();
        let open = |(address, id): &(Address, String)| {
            let window = windows.iter().find(|w| w.address == *address);
            window.filter(|w| w.stable_id == *id)
        };
        refused
            .iter()
            .filter_map(open)
            .map(|w| {
                let name = format!("{} “{}”", w.class, self.own.title(w));
                (name, self.line_now(w))
            })
            .filter(|(_, line)| line.may_hold())
            .collect()
    }

    /// Notes what the keys of `action` do to the line in `window`, a terminal's.
    fn pressed(&mut self, window: &Window, action: &Action) {
        let line = self.lines.entry(window.address).or_default();
        line.follow(action);
    }

    /// The panes of kitty that keys for `window` may reach: none for another program's, `None` when
    /// it doesn't tell.
    fn panes(&self, window: &Window) -> Option<Vec<Pane>> {
        match Kitty::for_window(window) {
            Some(kitty) => kitty.panes().ok(),
            None => Some(Vec::new()),
        }
    }

    /// The same, for keys and text that are sent next: refused after a prompt that ended
    /// ([`Left::check`]).
    fn panes_for(&self, window: &Window, at_prompt: bool) -> Result<Vec<Pane>, Stopped> {
        let panes = self.panes(window);
        let at_prompt = at_prompt && panes.as_ref().is_none_or(|panes| !panes.is_empty());
        self.left.check(window, panes.as_deref(), at_prompt)?;
        Ok(panes.unwrap_or_default())
    }

    /// Refuses the next part of a text typed at `prompt` once that has ended; `enters` says that the
    /// part is Enter, which would run in a shell what was typed.
    fn waits_still(&self, window: &Window, prompt: &[Pane], enters: bool) -> Result<(), Stopped> {
        if enters && !prompt.is_empty() {
            self.panes_for(window, true)?;
        } else if !prompt.iter().all(Pane::reads_alike) {
            return Err(left::ended());
        }
        Ok(())
    }

    /// A pointer click focuses the window it lands in, which becomes the agent's.
    fn follow_click(&mut self) -> Result<(), Error> {
        if let Some(window) = self.focused_window()? {
            self.work_in(&window);
        }
        Ok(())
    }

    /// The monitor showing the agent's window (or its workspace, when another is shown there).
    fn agent_monitor(&self) -> Result<String, Error> {
        let Some(window) = self.agent_window()? else {
            return self.focused_monitor();
        };
        let monitors = self.hyprland.monitors()?;
        monitors
            .iter()
            .find(|m| m.id == window.monitor)
            .map(|m| m.name.clone())
            .map_or_else(|| self.focused_monitor(), Ok)
    }

    /// The first character of `text` the user's keyboard layout has no key for, if any.
    pub fn off_layout(&self, text: &str) -> Option<char> {
        text.chars().find(|c| {
            keysym_for_char(*c).is_none_or(|keysym| self.layout.position(keysym).is_none())
        })
    }

    /// Presses `combo` in `window` through Hyprland, which gives the window the key without the
    /// keyboard focus: the user's focus stays where it is. The key is the one the user's layout
    /// has for the keysym, with Shift where the layout needs it; compositor bindings don't fire. `begun`
    /// when others were pressed before it.
    fn press_in(
        &mut self,
        window: &Window,
        name: &str,
        combo: KeyCombo,
        begun: bool,
    ) -> Result<(), Error> {
        if combo.is_kill_switch() {
            return Err(skyarch_wayland::Error::KillSwitch.into());
        }
        // Sent to a window, no key reaches Hyprland's bindings; these two answer approvals, so
        // the agent doesn't press them at all.
        if self.work().is_some() && answers_approvals(combo) {
            return Err(format!("{name} answers approvals: only the user presses it").into());
        }
        self.follow_layout()?;
        let (code, level) = self
            .position(combo.keysym)
            .ok_or_else(|| format!("the key {name} is not on the keyboard layout"))?;
        // Nor whichever keys the user has for these instead.
        if is_bound(&shortcuts::answering(&self.hyprland)?, combo, Some(code)) {
            let error =
                format!("{name} stops the agent or answers approvals: only the user presses it");
            return Err(error.into());
        }
        let modifiers = match level {
            Level::Shift => combo.modifiers | Modifiers::SHIFT,
            Level::Base => combo.modifiers,
        };
        self.send_key(window.address, modifiers, code, begun)
    }

    /// Types `text` in `window`: key by key through Hyprland when the layout has every
    /// character, else into kitty through its own protocol. Says how. `prompt` has the panes that ask
    /// for a password there: what is typed goes on, and is entered, only while they do. `not_beside`
    /// is set for [`Judged::not_beside`], and says whether it is a terminal.
    fn type_in(
        &mut self,
        window: &Window,
        text: &str,
        prompt: &[Pane],
        not_beside: Option<bool>,
        go_on: &mut dyn FnMut(usize) -> bool,
    ) -> Result<&'static str, Error> {
        self.follow_layout()?;
        // Which one isn't said: it may be a password's.
        if self.off_layout(text).is_some() {
            let Some(kitty) = Kitty::for_window(window) else {
                return Err(format!(
                    "the text has a character that is not on the keyboard layout, so it can't be \
                     typed into {}",
                    window.class
                )
                .into());
            };
            if prompt.is_empty() {
                kitty.send_text(text)?;
                return Ok("kitty");
            }
            for part in left::parts(text) {
                let enters = part.starts_with(left::ends_line);
                self.waits_still(window, prompt, enters)?;
                kitty.send_text(part)?;
                if enters {
                    self.left.over(window, prompt);
                }
            }
            return Ok("kitty");
        }
        for (i, c) in text.chars().enumerate() {
            let begun = i > 0;
            self.go_on(begun)?;
            let enters = left::ends_line(c);
            self.waits_still(window, prompt, enters)?;
            let keysym = keysym_for_char(c).expect("checked above");
            let (code, level) = self.position(keysym).expect("checked above");
            let modifiers = match level {
                Level::Shift => Modifiers::SHIFT,
                Level::Base => Modifiers::NONE,
            };
            if let Some(terminal) = not_beside {
                self.none_beside(window, begun, terminal)
                    .map_err(|e| partway(begun, e))?;
            }
            self.send_key(window.address, modifiers, code, begun)
                .map_err(|e| partway(begun, e))?;
            if enters {
                self.left.over(window, prompt);
            }
            std::thread::sleep(KEY_DELAY);
            if !go_on(i + 1) {
                return Err("the text doesn't arrive".into());
            }
        }
        Ok("keys")
    }

    fn position(&self, keysym: Keysym) -> Option<(u32, Level)> {
        self.layout.position(keysym)
    }

    /// Refuses keys for `window`, a `terminal` or not, while another one of its process has the user's
    /// focus; `begun` when some were sent.
    fn none_beside(&self, window: &Window, begun: bool, terminal: bool) -> Result<(), Error> {
        match self.hyprland.active_window()? {
            Some(focused) if qt::beside(window, &focused) => {
                let by = qt::Taker::Window;
                Err(qt::Elsewhere {
                    by,
                    begun,
                    terminal,
                }
                .into())
            }
            _ => Ok(()),
        }
    }

    /// One key press and release, with `modifiers` held, sent to the window at `address`. `begun` when it
    /// isn't the first of its action.
    fn send_key(
        &self,
        address: Address,
        modifiers: Modifiers,
        code: u32,
        begun: bool,
    ) -> Result<(), Error> {
        self.may_put_keyboard(begun)?;
        self.puts_keyboard(address);
        let mods: Vec<&str> = [
            (Modifiers::SHIFT, "SHIFT"),
            (Modifiers::CTRL, "CTRL"),
            (Modifiers::ALT, "ALT"),
            (Modifiers::SUPER, "SUPER"),
        ]
        .into_iter()
        .filter(|(m, _)| modifiers.contains(*m))
        .map(|(_, name)| name)
        .collect();
        self.hyprland.dispatch(&format!(
            "hl.dsp.send_shortcut({{ mods = {}, key = \"code:{code}\", window = {} }})",
            lua_string(&mods.join(" ")),
            lua_string(&format!("address:{address}")),
        ))?;
        Ok(())
    }

    /// Whether a popup in `window` would take the keyboard from the person, who is in another window or
    /// in one of skyarch's own surfaces: `focused` stays what it was under those. With Hyprland not
    /// answering, it might.
    pub fn popup_disturbs(&self, window: &Window) -> bool {
        if self.popups_need_focus {
            return false;
        }
        !self.has_keyboard(window)
    }

    /// Whether this Hyprland leaves the keyboard with a popup whatever window the person is in.
    pub fn popups_keep_keyboard(&self) -> bool {
        !self.popups_need_focus
    }

    /// Does `shut`, which closes menus of windows behind the person's and says of which it did, and has
    /// the person where they were after it: Hyprland answers the end of a popup's grab by focusing its
    /// window, and may show another workspace for that. Whoever is somewhere else by then went there.
    pub fn keeping_front(&self, shut: impl FnOnce() -> Vec<Window>) {
        let was = self.front();
        let shut = shut();
        if shut.is_empty() {
            return;
        }
        std::thread::sleep(REFOCUSED);
        let (Some(was), Some(is)) = (was, self.front()) else {
            return;
        };
        if !is.at_one_of(&shut) {
            return;
        }
        // A workspace comes with its last window, mostly the one they were in: focusing that by itself
        // would move the pointer to it.
        for _ in 0..2 {
            let there = self.front().and_then(|is| way_back(&was, &is));
            let Some(there) = there else {
                return;
            };
            if let Err(e) = self.hyprland.dispatch(&format!("hl.dsp.focus({there})")) {
                eprintln!("skyarchd: could not focus the user's window again: {e}");
            }
        }
    }

    /// Where the person is, if Hyprland says.
    fn front(&self) -> Option<PersonAt> {
        let workspace = self.hyprland.active_workspace().ok()?;
        Some(PersonAt {
            workspace: WorkspaceRef {
                id: workspace.id,
                name: workspace.name,
            },
            window: self.hyprland.active_window().ok()?.map(|w| w.address),
        })
    }

    /// Notes that the agent acted in `window`, whose popups may have taken the keyboard, by themselves too
    /// (a list of completions).
    pub fn acted_behind(&mut self, window: &Window) {
        if self.popup_disturbs(window) {
            self.behind = Some((window.address, Instant::now()));
        }
    }

    /// Whether the person is being asked for their password now.
    fn asks_password(&self) -> Result<bool, Error> {
        Ok(asks_password(&self.hyprland.layers()?, is_sessions_shell))
    }

    /// Has the person's window get the keyboard again, if a popup of the one the agent acted in took it:
    /// a key sent to a window goes back to the one in front after it. This one is only let go of there,
    /// which does nothing, and no keyboard has it (F24).
    fn keyboard_back(&mut self) {
        let Some((window, _)) = self.behind.take() else {
            return;
        };
        // The password's window or the lock screen has it, and Hyprland gives it to the person's window
        // after that.
        if self.asks_password().unwrap_or(true)
            || self.locked.refuses_now(&self.hyprland, false).is_err()
        {
            return;
        }
        self.puts_keyboard(window);
        let sent = self.hyprland.dispatch(&format!(
            "hl.dsp.send_key_state({{ mods = \"\", key = \"code:202\", state = \"up\", window = {} }})",
            lua_string(&format!("address:{window}")),
        ));
        // The window may have closed.
        if let Err(e) = sent {
            eprintln!("skyarchd: could not give the keyboard back: {e}");
        }
    }

    /// Has the keyboard be on `window` for a moment and back, as for each letter that is typed there, with a
    /// key that means nothing: only let go of, and evdev's reserved number 0, for which no layout has a symbol.
    /// Hyprland does it in one go, so that no key of the person's comes between, and sets the modifiers they
    /// hold aside for it and again after it.
    pub fn touch_keyboard(&self, window: &Window) -> Result<(), Error> {
        if window.xwayland || self.own.holds(window) {
            return Err(format!("the keyboard isn't put on {}", window.class).into());
        }
        self.not_held(window)?;
        self.may_put_keyboard(false)?;
        self.puts_keyboard(window.address);
        self.hyprland.dispatch(&format!(
            "hl.dsp.send_key_state({{ mods = \"\", key = \"code:{NO_KEY}\", state = \"up\", window = {} }})",
            lua_string(&format!("address:{}", window.address)),
        ))?;
        Ok(())
    }

    /// Refuses to put the keyboard on a window now. Not on a locked screen: Hyprland leaves the keyboard
    /// with an X11 window that it sent a key to from another one, and what the person types next is their
    /// password. Nor while they are asked for it on an open one: Hyprland moves the keyboard's focus to the
    /// window for the key, and lets go of the Shift they hold. `begun` as for [`Locked::refuses`].
    fn may_put_keyboard(&self, begun: bool) -> Result<(), Error> {
        if self.asks_password()? {
            return Err(
                "the user is being asked for their password: no key is pressed until they \
                 have answered. Wait, look at the window again, then go on"
                    .into(),
            );
        }
        // Last, as the other question may take systemd a moment to answer.
        self.locked.refuses_now(&self.hyprland, begun)
    }

    /// The keyboard is about to be put on the window at `address`.
    fn puts_keyboard(&self, address: Address) {
        *self.keys_sent.borrow_mut().entry(address).or_default() += 1;
    }

    /// How many times the keyboard was put on `window` for a key: while it isn't the active one, its
    /// application may tell what has the focus for each of them, late if it is busy.
    pub fn keys_sent(&self, window: &Window) -> u64 {
        let sent = self.keys_sent.borrow();
        sent.get(&window.address).copied().unwrap_or_default()
    }

    /// Presses Escape in the window at `address`, for a menu that is open there.
    pub fn escape_menu(&self, address: Address) -> Result<(), Error> {
        self.send_key(address, Modifiers::NONE, ESCAPE, false)
    }

    /// One window alone, captured on its own whether its workspace is shown or not.
    fn window_screenshot(
        &mut self,
        path: &Path,
        address: &str,
        settle_ms: Option<u64>,
        covered: bool,
    ) -> Result<Value, Error> {
        if !path.is_absolute() {
            return Err(format!("{} is not an absolute path", path.display()).into());
        }
        let address: Address = address
            .parse()
            .map_err(|_| format!("{address:?} is not a window address"))?;
        let window = self
            .hyprland
            .windows()?
            .into_iter()
            .find(|w| w.address == address)
            .ok_or_else(|| format!("no window has the address {address}"))?;
        let quiet = Duration::from_millis(settle_ms.unwrap_or(0));
        let started = Instant::now();
        let on_screen = shown(&window, &self.hyprland.monitors()?);
        // A window that slept has its last picture at first, however old.
        let asleep = !on_screen && !self.rendering.contains(&address);
        let first = if asleep { Duration::ZERO } else { quiet };
        let mut settled = self.settle_window(&window, first, SETTLE_TIMEOUT)?;
        let mut redrawn = None;
        if asleep {
            let new = self.redrawn(&window, &settled.frame, quiet)?;
            redrawn = Some(new.is_some());
            settled = new.unwrap_or(settled);
        }
        // Outside a request nothing else wants this capture.
        if self.work().is_none() {
            self.windows.remove(&address);
        }
        // Nor, with no request at all, the window drawing while hidden.
        if self.works.is_empty() {
            self.stop_rendering();
        }
        let waited = started.elapsed();
        let unchanged = settled.frame.captured.elapsed();
        self.own.look(&self.hyprland)?;
        if covered {
            self.locked.refuses_now(&self.hyprland, false)?;
            if self.own.holds(&window) {
                settled.frame.cover(EVERYTHING, own::COVER);
            }
        }
        write_png(path, &settled.frame)?;
        Ok(json!({
            "path": path,
            "output": format!("window {address}"),
            "window": address,
            "class": window.class,
            "shown": on_screen,
            // Whether a hidden window that slept drew anything new once woken.
            "redrawn": redrawn,
            "width": settled.frame.width,
            "height": settled.frame.height,
            "settled": settle_ms.map(|_| settled.still),
            "unchanged_ms": unchanged.as_millis() as u64,
            "waited_ms": waited.as_millis() as u64,
            "saved_ms": (started.elapsed() - waited).as_millis() as u64,
        }))
    }

    /// What `window`, just woken, draws in place of `held`, the picture it slept with, once it
    /// has been still for `quiet`. `None` when nothing new comes within [`WAKE_TIMEOUT`]: nothing
    /// had changed, or the application doesn't draw.
    fn redrawn(
        &mut self,
        window: &Window,
        held: &Frame,
        quiet: Duration,
    ) -> Result<Option<Settled>, Error> {
        let deadline = Instant::now() + WAKE_TIMEOUT;
        let screen = self
            .windows
            .get_mut(&window.address)
            .ok_or("the window's capture is gone")?;
        let mut new = None;
        while new.is_none() && Instant::now() < deadline && !stops::stopped() {
            let look = deadline.min(Instant::now() + 2 * stops::LOOK);
            new = self.session.next_change(&mut screen.capture, held, look)?;
        }
        if let Some(new) = new {
            screen.latest = Some(new);
            return self
                .settle_window(window, quiet.max(WAKE_QUIET), SETTLE_TIMEOUT)
                .map(Some);
        }
        // A new capture starts with what the window has now, whatever this one was told of.
        self.windows.remove(&window.address);
        let now = self.settle_window(window, Duration::ZERO, LOOK_TIMEOUT)?;
        Ok(now.frame.changed_since(held).is_some().then_some(now))
    }

    fn screenshot(
        &mut self,
        path: &Path,
        output: Option<&str>,
        settle_ms: Option<u64>,
        covered: bool,
    ) -> Result<Value, Error> {
        if !path.is_absolute() {
            return Err(format!("{} is not an absolute path", path.display()).into());
        }
        let output = match output {
            Some(output) => output.to_owned(),
            None => self.focused_monitor()?,
        };
        let started = Instant::now();
        self.own.look(&self.hyprland)?;
        let quiet = settle_ms.map(Duration::from_millis);
        let settled = match quiet {
            Some(quiet) => {
                let settled = self.settle(&output, None, quiet, SETTLE_TIMEOUT, covered)?;
                Some(settled.still)
            }
            None => None,
        };
        // Settled for less than a frame takes to come, the held one may be old too.
        if quiet.is_none_or(|quiet| quiet < FRAME_WAIT && covered) {
            // The first may have been asked for long ago, and be of then. What is covered is
            // where it is now, so that takes one asked for now.
            if self.refresh(&output)? && covered {
                self.refresh(&output)?;
            }
        }
        let clear = match covered {
            true => Some(self.clear(&output, false)?),
            false => None,
        };
        let mut frame = self.latest(&output)?;
        let age = self
            .screen(&output)?
            .latest_at
            .and_then(|t| t.elapsed().ok())
            .unwrap_or_default();
        let waited = started.elapsed();
        if let Some(clear) = clear {
            self.locked.refuses_now(&self.hyprland, false)?;
            self.cover(&mut frame, &clear);
        }
        write_png(path, &frame)?;
        Ok(json!({
            "path": path,
            "output": output,
            "width": frame.width,
            "height": frame.height,
            "source": "ext-image-copy-capture-v1",
            // Frames come on damage: the screen has looked like this for this long.
            "unchanged_ms": age.as_millis() as u64,
            "waited_ms": waited.as_millis() as u64,
            "saved_ms": (started.elapsed() - waited).as_millis() as u64,
            "settled": settled,
        }))
    }

    /// Waits until `window` on `output`, or all of `output` without one, has been still for
    /// `quiet`, at most `timeout`. What changes on skyarch's own surfaces (the bar's acting
    /// indicator pulses while the agent works) doesn't count, nor does what the user or another
    /// chat does beside the window. Nor, when the picture is to be `covered`, what changes in
    /// skyarch's windows: a pinned chat's dot pulses for as long as its request runs.
    fn settle(
        &mut self,
        output: &str,
        window: Option<&Window>,
        quiet: Duration,
        timeout: Duration,
        covered: bool,
    ) -> Result<Settled, Error> {
        self.watch_monitors()?;
        let screen = self
            .screens
            .get_mut(output)
            .ok_or_else(|| format!("no monitor named {output:?}"))?;
        let held = screen.latest.clone();
        let held_at = held.as_ref().map(|f| f.captured);
        let (hyprland, pointed) = (&self.hyprland, &self.pointed);
        let own = covered.then_some(&*self.own);
        // Asked again when something changes: a surface of skyarch's may come up, or grow, while
        // the screen settles (the progress card, as the agent takes a step).
        let settled = self.session.settle(
            &mut screen.capture,
            quiet,
            timeout,
            held,
            &mut || not_waited_for(hyprland, output, window, own, pointed),
            &|| !stops::stopped(),
        )?;
        self.acted.remove(&self.serving);
        // A still screen gives back the held frame, which arrived when it did.
        if held_at != Some(settled.frame.captured) {
            screen.latest_at = Some(SystemTime::now());
        }
        screen.latest = Some(settled.frame.clone());
        self.goes_on(true)?;
        Ok(settled)
    }

    /// Makes `output`'s held frame current: asks for a frame, which comes at once if the screen
    /// changed since the last one. If none comes, the held one is what is on screen. Says whether
    /// one came: it may be older than this call, asked for by an earlier one.
    fn refresh(&mut self, output: &str) -> Result<bool, Error> {
        let wait = if self.screen(output)?.latest.is_some() {
            FRAME_WAIT
        } else {
            SETTLE_TIMEOUT
        };
        let until = Instant::now() + wait;
        while Instant::now() < until {
            if self.take_frame(output, until.min(Instant::now() + 2 * stops::LOOK))? {
                return Ok(true);
            }
            self.goes_on(true)?;
        }
        Ok(false)
    }

    /// Takes `output`'s frames until `until`, so that the held one is what is on screen then.
    fn keep_up(&mut self, output: &str, until: Instant) -> Result<(), Error> {
        while Instant::now() < until {
            self.take_frame(output, until)?;
        }
        Ok(())
    }

    /// Holds `output`'s next frame, if it comes by `deadline`.
    fn take_frame(&mut self, output: &str, deadline: Instant) -> Result<bool, Error> {
        let screen = self
            .screens
            .get_mut(output)
            .ok_or_else(|| format!("no monitor named {output:?}"))?;
        let Some(frame) = self
            .session
            .next_frame(&mut screen.capture, Some(deadline))?
        else {
            return Ok(false);
        };
        if screen
            .latest
            .as_ref()
            .is_none_or(|held| frame.changed_since(held).is_some())
        {
            screen.latest_at = Some(SystemTime::now());
        }
        screen.latest = Some(frame);
        Ok(true)
    }

    /// The held frame of `output`.
    fn latest(&mut self, output: &str) -> Result<Frame, Error> {
        let latest = self.screen(output)?.latest.clone();
        latest.ok_or_else(|| format!("no frame of {output} yet").into())
    }

    fn screen(&mut self, output: &str) -> Result<&Screen, Error> {
        if !self.screens.contains_key(output) {
            self.watch_monitors()?;
        }
        self.screens
            .get(output)
            .ok_or_else(|| format!("no monitor named {output:?}").into())
    }

    fn focused_monitor(&self) -> Result<String, Error> {
        let monitors = self.hyprland.monitors()?;
        monitors
            .iter()
            .find(|m| m.focused)
            .or(monitors.first())
            .map(|m| m.name.clone())
            .ok_or_else(|| "Hyprland has no monitors".into())
    }

    /// Starts capturing monitors that have appeared.
    fn watch_monitors(&mut self) -> Result<(), Error> {
        for monitor in self.hyprland.monitors()? {
            if monitor.disabled || self.screens.contains_key(&monitor.name) {
                continue;
            }
            let capture = self.session.capture(&monitor.name, false)?;
            self.screens.insert(
                monitor.name,
                Screen {
                    capture,
                    latest: None,
                    latest_at: None,
                },
            );
        }
        Ok(())
    }
}

/// The window rule that opens a window without giving it the keyboard focus: Hyprland 0.57's
/// `no_initial_focus`, one of the rule effects `hl.dsp.exec_cmd` takes for the windows its
/// command opens.
const NO_INITIAL_FOCUS: &str = "no_initial_focus";

/// A terminal that was started for the agent's commands, and whose window isn't known yet.
pub struct Opening {
    hyprland: Instance,
    placement: Placement,
    before: Vec<Address>,
}

impl Opening {
    /// Its window: a new one of a process of `line`, the program in it and those that started it.
    pub fn window(&self, line: &[u32]) -> Option<Window> {
        let windows = self.hyprland.windows().ok()?;
        windows.into_iter().find(|w| {
            let its = u32::try_from(w.pid).is_ok_and(|pid| line.contains(&pid));
            w.mapped && its && !self.before.contains(&w.address)
        })
    }
}

/// Where a window `start` opens goes, and whether it takes the user's keyboard focus.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Placement {
    /// It takes the focus, as a window a person opens does: outside a request (`skyarch
    /// launch`).
    Focused,
    /// It opens without the focus, during a request: the keyboard is the user's, who may be
    /// typing elsewhere. On `workspace` (as Hyprland's rules name workspaces), or, with none,
    /// where Hyprland opens any new window: the workspace the user is on.
    Unfocused { workspace: Option<String> },
}

impl Placement {
    /// During a request (`working`), beside the agent's window if it has one, else on the workspace it
    /// went to (`place`), if it did; outside one, with the focus.
    fn new(working: bool, agent: Option<&Window>, place: Option<u32>) -> Placement {
        if !working {
            return Placement::Focused;
        }
        Placement::Unfocused {
            workspace: match agent {
                Some(window) => workspace_rule(&window.workspace),
                None => place.map(|number| number.to_string()),
            },
        }
    }

    /// The rules for the window, as the Lua table `hl.dsp.exec_cmd` takes; `None` for none.
    /// `silent` keeps Hyprland from showing the workspace, which would move the user there.
    fn rules(&self) -> Option<String> {
        let Placement::Unfocused { workspace } = self else {
            return None;
        };
        let mut rules = format!("{NO_INITIAL_FOCUS} = true");
        if let Some(workspace) = workspace {
            let value = lua_string(&format!("{workspace} silent"));
            rules.push_str(&format!(", workspace = {value}"));
        }
        Some(format!("{{ {rules} }}"))
    }
}

/// The person's browser for `url`.
fn browser_for<'a>(apps: &'a Apps, url: &str) -> Option<&'a App> {
    let scheme = url.split(':').next().unwrap_or("https");
    apps.default_for(&format!("x-scheme-handler/{scheme}"))
        .or_else(|| apps.default_for("text/html"))
}

/// How the `workspace` rule names `workspace`: see [`WorkspaceRef::rule`].
fn workspace_rule(workspace: &WorkspaceRef) -> Option<String> {
    workspace.rule()
}

/// The dispatcher that runs `command` the way Hyprland runs programs from its bindings (the app
/// is the compositor's child, not ours), with `placement`'s rules for the windows it opens.
fn exec_expression(command: &str, placement: &Placement) -> String {
    match placement.rules() {
        Some(rules) => format!("hl.dsp.exec_cmd({}, {rules})", lua_string(command)),
        None => format!("hl.dsp.exec_cmd({})", lua_string(command)),
    }
}

/// `arguments` as one command line for the shell that Hyprland runs commands with: each a word, whatever is in it.
fn quoted(arguments: &[String]) -> String {
    let words = arguments
        .iter()
        .map(|word| format!("'{}'", word.replace('\'', r"'\''")));
    words.collect::<Vec<_>>().join(" ")
}

/// The window `event` shows a started app arriving in: a new window of one of its `classes`, or
/// one it had (`existing`) changing its title, as a browser's does when it shows a link it was
/// given in a new tab.
fn arrival(event: &Event, classes: &[String], existing: &[Address]) -> Option<Address> {
    match event {
        Event::WindowOpened { address, class, .. } if classes.contains(&class.to_lowercase()) => {
            Some(*address)
        }
        Event::WindowTitle { address, .. } if existing.contains(address) => Some(*address),
        _ => None,
    }
}

/// Why `start` gave up on `app` after `timeout`: how far it got, whether a window `arrived`
/// (and didn't get the focus), and whether the app had windows to reuse.
fn not_started(app: &str, arrived: bool, reused: bool, timeout: Duration) -> String {
    let what = if arrived {
        "its window opened but didn't get focus"
    } else if reused {
        "no window of it opened or changed its title"
    } else {
        "its window didn't open"
    };
    format!("not done: {app} was started, but {what} within {timeout:?}")
}

/// What the audit log says where nothing opened.
pub const NOT_OPENED: &str = "it opened no window";

/// The windows an app has as it is launched.
#[derive(Debug, Default)]
struct There {
    windows: Vec<Address>,
    /// It says that it has one and no more.
    one: bool,
}

/// Where a launched app came up.
#[derive(Debug)]
enum Arrived {
    /// In a new window.
    Opened(Box<Window>),
    /// In none: it had one before, and which of them `answered` if that is known.
    Answered(Option<Address>),
}

/// How the wait for another window of an app that has some goes on.
#[derive(Debug)]
struct Another<'a> {
    there: &'a There,
    until: Instant,
    answered: Option<Address>,
}

impl<'a> Another<'a> {
    fn new(there: &'a There, now: Instant) -> Another<'a> {
        let within = match there.one {
            true => COMES_UP,
            false => ANOTHER_WITHIN,
        };
        Another {
            there,
            until: now + within,
            answered: None,
        }
    }

    /// Takes in `event`. One of the windows that asks for the focus, or gets it, is the app's answer; where it has only
    /// one, so is another title. A window may still come after it where there may be several.
    fn takes(&mut self, event: &Event, now: Instant) {
        let address = match event {
            Event::Urgent { address } => Some(*address),
            Event::WindowFocused { address } => *address,
            Event::WindowTitle { address, .. } if self.there.one => Some(*address),
            _ => None,
        };
        if let Some(address) = address.filter(|a| self.there.windows.contains(a)) {
            self.answered = Some(address);
            self.until = match self.there.one {
                true => now,
                false => self.until.min(now + ANSWERED),
            };
        }
    }
}

/// Runs `command` (`app`'s, through Hyprland) and waits until a window of the app has opened, or, where it has some
/// `there`, until it shows that it opens no other ([`Another`]).
fn start(
    hyprland: &Instance,
    app: &App,
    command: &str,
    there: &There,
    placement: &Placement,
    timeout: Duration,
) -> Result<Arrived, Error> {
    let another = (!there.windows.is_empty()).then_some(there);
    opens(hyprland, app, command, &[], another, placement, timeout)
}

/// The same for a window that opens, or one of `existing` whose title changes: a browser shows a link it is given in
/// a new tab of a window it has.
fn open_in(
    hyprland: &Instance,
    app: &App,
    command: &str,
    existing: &[Address],
    placement: &Placement,
    timeout: Duration,
) -> Result<Window, Error> {
    match opens(hyprland, app, command, existing, None, placement, timeout)? {
        Arrived::Opened(window) => Ok(*window),
        Arrived::Answered(_) => unreachable!("only where it has windows"),
    }
}

/// [`start`] and [`open_in`].
///
/// `placement` says whether the window takes the user's focus. Unfocused, a new window opens
/// with a rule that keeps the focus where it is, and a reused one is left as it is. Focused (a
/// person's launch), `start` also waits for the focus, and gives a reused window the focus if the
/// app doesn't take it.
///
/// The event stream is connected before the command runs, so the window's events can't be missed.
/// The window is recognized by its class (see [`App::window_classes`]). A stop ends the wait at once: what opens after
/// it stays as it is.
fn opens(
    hyprland: &Instance,
    app: &App,
    command: &str,
    existing: &[Address],
    there: Option<&There>,
    placement: &Placement,
    timeout: Duration,
) -> Result<Arrived, Error> {
    if app.terminal {
        return Err(format!("{} runs inside a terminal; not supported yet", app.id).into());
    }
    let classes = app.window_classes();
    let mut events = EventStream::connect(hyprland)?;
    let focus = *placement == Placement::Focused;
    let deadline = Instant::now() + timeout;
    hyprland.dispatch(&exec_expression(command, placement))?;
    let mut window = None;
    let mut another = there.map(|there| Another::new(there, Instant::now()));
    loop {
        stops::over()?;
        let now = Instant::now();
        if window.is_none()
            && let Some(another) = another.as_ref().filter(|a| now >= a.until)
        {
            return Ok(Arrived::Answered(another.answered));
        }
        if now >= deadline {
            let why = not_started(&app.id, window.is_some(), !existing.is_empty(), timeout);
            return Err(Stopped::changed(NOT_OPENED, why).into());
        }
        // In short waits, for the stop.
        let look = another.as_ref().map_or(deadline, |a| a.until.max(now));
        let look = look.min(deadline).min(now + stops::LOOK);
        let Some(event) = events.next_before(look)? else {
            continue;
        };
        if window.is_some() {
            if matches!(event, Event::WindowFocused { address: Some(a) } if Some(a) == window) {
                break;
            }
            continue;
        }
        let Some(address) = arrival(&event, &classes, existing) else {
            if let Some(another) = &mut another {
                another.takes(&event, Instant::now());
            }
            continue;
        };
        window = Some(address);
        if !focus {
            break;
        }
        // Focus may have moved before we read this event.
        if hyprland
            .active_window()?
            .is_some_and(|w| w.address == address)
        {
            break;
        }
        // One that opened behind is of an application that the agent works in too.
        let behind = |w: &Window| w.address == address && w.opened_behind.is_some();
        if existing.contains(&address) || hyprland.windows()?.iter().any(behind) {
            let target = lua_string(&format!("address:{address}"));
            hyprland.dispatch(&format!("hl.dsp.focus({{ window = {target} }})"))?;
        }
    }
    hyprland
        .windows()?
        .into_iter()
        .find(|w| Some(w.address) == window)
        .map(|window| Arrived::Opened(Box::new(window)))
        .ok_or_else(|| {
            let why = format!(
                "not done: the window of {} closed right after opening",
                app.id
            );
            Stopped::changed(NOT_OPENED, why).into()
        })
}

/// The rectangle spanning all enabled monitors, in layout coordinates (pixels divided by scale).
fn layout_box(monitors: &[Monitor]) -> LayoutBox {
    let rects = monitors.iter().filter(|m| !m.disabled).map(|m| {
        let width = (f64::from(m.width) / m.scale).round() as i32;
        let height = (f64::from(m.height) / m.scale).round() as i32;
        (m.x, m.y, m.x + width, m.y + height)
    });
    let (left, top, right, bottom) = rects
        .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
        .unwrap_or((0, 0, 0, 0));
    LayoutBox {
        x: left,
        y: top,
        width: (right - left).max(0) as u32,
        height: (bottom - top).max(0) as u32,
    }
}

/// All of a frame, whatever its size.
const EVERYTHING: Rect = Rect {
    x: 0,
    y: 0,
    width: u32::MAX,
    height: u32::MAX,
};

/// The areas of the layout a picture must not show.
#[derive(Debug, Default)]
struct Hidden {
    /// Those over the agent's window.
    above: Vec<Area>,
    /// Those under it, and where a surface closed or moved, until when it may still be drawn.
    below: Vec<(Area, Option<Instant>)>,
}

impl Hidden {
    /// When what closed or moved is gone from all of the picture (of `whole`) that would show it
    /// covered, where nothing else is: not under the agent's window, at `place`, nor where
    /// something is covered anyway. `None` when nothing of it is left.
    fn goes(&self, whole: Area, place: Option<Area>) -> Option<Instant> {
        let lasting = self.below.iter().filter(|(_, until)| until.is_none());
        let there: Vec<Area> = (self.above.iter().copied())
            .chain(lasting.map(|(area, _)| *area))
            .chain(place)
            .collect();
        self.below
            .iter()
            .filter(|(area, _)| {
                area.cut(whole)
                    .is_some_and(|seen| !there.iter().any(|t| seen.within(*t)))
            })
            .filter_map(|(_, until)| *until)
            .max()
    }
}

/// What is to be covered in an output's current frame.
struct Clear {
    layout: Desk,
    monitor: Monitor,
    hidden: Hidden,
    /// Where the agent's pointers are, each in a window that its own picture is drawn of.
    pointers: Vec<(Window, Area)>,
    /// The agent's window and its place, where its own picture can be drawn.
    window: Option<(Window, Area)>,
}

/// Covers `above` and `below` in `frame`, with `window`, the agent's window's picture and the
/// place it has in the frame, drawn over what is `below`. Gives the areas that stay covered.
fn paint(
    frame: &mut Frame,
    above: &[Rect],
    below: Vec<Rect>,
    window: Option<(&Frame, Rect)>,
) -> Vec<Rect> {
    for area in &below {
        frame.cover(*area, own::COVER);
    }
    if let Some((picture, place)) = window {
        for area in &below {
            frame.draw(picture, place, *area);
        }
    }
    for area in above {
        frame.cover(*area, own::COVER);
    }
    let hidden = |a: &Rect| {
        window.is_some_and(|(_, place)| {
            a.x >= place.x
                && a.y >= place.y
                && a.x + a.width <= place.x + place.width
                && a.y + a.height <= place.y + place.height
        })
    };
    let mut covered = above.to_vec();
    covered.extend(below.into_iter().filter(|a| !hidden(a)));
    // A surface is there both now and on its way: told of once.
    let mut told: Vec<Rect> = Vec::new();
    for area in covered {
        if !told.iter().any(|t| area.within(t)) {
            told.retain(|t| !t.within(&area));
            told.push(area);
        }
    }
    told
}

/// `area` of a picture of the size `from`, in one scaled to the size `to`: with every pixel it
/// has a part in.
fn scaled(area: Rect, from: (u32, u32), to: (u32, u32)) -> Rect {
    let along = |start: u32, length: u32, from: u32, to: u32| {
        let scale = f64::from(to) / f64::from(from.max(1));
        let first = (f64::from(start) * scale).floor() as u32;
        let last = (f64::from(start + length) * scale).ceil() as u32;
        (first, last.min(to).saturating_sub(first))
    };
    let (x, width) = along(area.x, area.width, from.0, to.0);
    let (y, height) = along(area.y, area.height, from.1, to.1);
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// Encodes packed RGB rows as PNG in memory.
fn encode_png(width: u32, height: u32, rgb: &[u8]) -> Result<Vec<u8>, Error> {
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    encoder.write_header()?.write_image_data(rgb)?;
    Ok(png)
}

/// Writes `frame` as an RGB PNG, with fast compression: screenshots are taken often.
fn write_png(path: &Path, frame: &Frame) -> Result<(), Error> {
    let file = BufWriter::new(File::create(path)?);
    let mut encoder = png::Encoder::new(file, frame.width, frame.height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    encoder.write_header()?.write_image_data(&frame.rgb())?;
    Ok(())
}

/// What isn't waited for on `output` while it settles: see [`beside`]. Empty if Hyprland can't say:
/// then every change counts.
fn not_waited_for(
    hyprland: &Instance,
    output: &str,
    window: Option<&Window>,
    covered: Option<&Own>,
    pointed: &Trails,
) -> Vec<Rect> {
    let (Ok(monitors), Ok(layers)) = (hyprland.monitors(), hyprland.layers()) else {
        return Vec::new();
    };
    let layout = Desk {
        monitors,
        windows: hyprland.windows().unwrap_or_default(),
        layers,
    };
    let own = |w: &Window| covered.is_some_and(|own| own.holds(w));
    beside(&layout, output, window, own, pointed)
}

/// The parts of `output` where changes don't matter, in the capture's buffer pixels: all outside
/// `window`, if there is one, skyarch's own layer surfaces over windows (bar, dock, cards), and
/// those of its windows that are `covered` in the picture. Not the wallpaper: it lies under the
/// whole screen, and a change inside it is any change at all.
fn beside(
    layout: &Desk,
    output: &str,
    window: Option<&Window>,
    covered: impl Fn(&Window) -> bool,
    pointed: &Trails,
) -> Vec<Rect> {
    let Some(monitor) = layout.monitors.iter().find(|m| m.name == output) else {
        return Vec::new();
    };
    let pixels = |v: i32| (f64::from(v.max(0)) * monitor.scale).round() as u32;
    let taken = |at: [i32; 2], size: [i32; 2]| {
        let (x, y) = (at[0] - monitor.x, at[1] - monitor.y);
        let (left, top) = (pixels(x), pixels(y));
        Rect {
            x: left,
            y: top,
            width: pixels(x + size[0]) - left,
            height: pixels(y + size[1]) - top,
        }
    };
    let place = |w: &Window| taken(w.at, w.size);
    // On a turned monitor a window's place in the buffer is another, so all of the screen counts.
    let upright = monitor.transform == 0;
    // Where the window is now: it may have moved for one that opened.
    let now = window
        .filter(|_| upright)
        .and_then(|was| layout.windows.iter().find(|w| w.address == was.address));
    // One of skyarch's under the window is covered with the window's own picture, so there the
    // window has to be still.
    let hidden = |w: &&Window| {
        upright
            && w.mapped
            && shown(w, &layout.monitors)
            && covered(w)
            && window.is_none_or(|agents| {
                agents.address != w.address && !own::over(&layout.windows, agents, w.address)
            })
    };
    // The agent's pointer moves: all of its way, which stays as it is, and what rounding in the compositor may add.
    let ways = pointed.ways(monitor, &layout.layers, Instant::now());
    let ways = ways.into_iter().map(|way| {
        let ([x, y], [width, height]) = (way.at(), way.size());
        taken([x - 1, y - 1], [width + 2, height + 2])
    });
    layout
        .layers
        .iter()
        .filter(|l| l.monitor == output && l.over_windows() && l.namespace.starts_with("skyarch"))
        .filter(|l| l.namespace != AGENT_POINTER)
        .map(|l| Rect {
            x: pixels(l.at[0] - monitor.x),
            y: pixels(l.at[1] - monitor.y),
            width: pixels(l.size[0]),
            height: pixels(l.size[1]),
        })
        .chain(ways)
        .chain(layout.windows.iter().filter(hidden).map(place))
        .chain(now.into_iter().flat_map(|w| around(place(w))))
        .collect()
}

/// Everything around `area`: above, below, left and right of it.
fn around(area: Rect) -> [Rect; 4] {
    // Farther than any screen reaches.
    const FAR: u32 = 1 << 20;
    let rect = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    [
        rect(0, 0, FAR, area.y),
        rect(0, area.y + area.height, FAR, FAR),
        rect(0, 0, area.x, FAR),
        rect(area.x + area.width, 0, FAR, FAR),
    ]
}

/// Saves a skill in the user's skills, off (see `agent::act`, which turns on one the person
/// approved, if it has no tools).
fn save_skill(
    id: &str,
    skill: &str,
    scripts: &[skyarch_tools::Script],
    called: &dyn Fn(&str) -> bool,
) -> Result<Value, Error> {
    let kind = crate::skills::kind_to_save(id, skill, called)?;
    let root = skyarch_skills::user_dir(kind).ok_or("no home directory")?;
    let scripts: Vec<(String, String)> = scripts
        .iter()
        .map(|s| (s.name.clone(), s.text.clone()))
        .collect();
    let saved = skyarch_skills::save(kind, &root, id, skill, &scripts)?;
    // Saved anew, it is off until consented to: whatever was consented to before was other text.
    let mut state = skyarch_skills::State::load();
    if state.turn_off(id) {
        state.save()?;
    }
    crate::skills::unschedule(id)?;
    Ok(json!({
        "skill": saved.id,
        "tools": saved.header.tools.len(),
        "hash": saved.hash()?,
        "on": false,
    }))
}

/// Runs a tool of a system skill that is on, or of a workflow that was `called`, confined, and gives what it printed.
fn run_tool(
    skill: &str,
    called: &dyn Fn(&str) -> bool,
    tool: &str,
    params: &serde_json::Map<String, Value>,
    stop: &dyn Fn() -> bool,
) -> Result<Value, Error> {
    let found = skyarch_skills::find();
    let skill = found
        .get(skill)
        .ok_or_else(|| format!("there is no skill {skill:?}"))?;
    let its = match skill.kind {
        skyarch_skills::SkillKind::System => true,
        skyarch_skills::SkillKind::Workflow => called(&skill.id),
        // Those are for others, who run its programs themselves.
        skyarch_skills::SkillKind::Developer => false,
    };
    if !its {
        return Err(format!("there is no skill {:?} here", skill.id).into());
    }
    if !skyarch_skills::State::load().is_on(skill) {
        return Err(format!("the skill {} is off", skill.id).into());
    }
    let declared = skill
        .tool(tool)
        .ok_or_else(|| format!("the skill {} has no tool {tool:?}", skill.id))?;
    let output = skyarch_skills::run::run(skill, declared, params, stop)?;
    Ok(json!({
        "output": output.text,
        "cut": output.cut,
        "code": output.code,
        "errors": output.errors,
        "timed_out": output.timed_out,
    }))
}

/// The workspace and the window the person is in.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PersonAt {
    workspace: WorkspaceRef,
    window: Option<Address>,
}

impl PersonAt {
    /// Whether that is one of `windows`, or a workspace of theirs.
    fn at_one_of(&self, windows: &[Window]) -> bool {
        windows
            .iter()
            .any(|w| self.window == Some(w.address) || self.workspace == w.workspace)
    }
}

/// What to focus next to get from `is` to `was`, the workspace first; `None` when there.
fn way_back(was: &PersonAt, is: &PersonAt) -> Option<String> {
    let there = |kind: &str, what: String| format!("{{ {kind} = {} }}", lua_string(&what));
    if was.workspace != is.workspace {
        return workspace_rule(&was.workspace).map(|name| there("workspace", name));
    }
    let window = was.window.filter(|_| was.window != is.window)?;
    Some(there("window", format!("address:{window}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use skyarch_hypr::{PASS_THROUGH, SIGN};

    #[test]
    fn a_drag_behind_waits_only_for_a_user_who_has_left_the_computer() {
        let began = Instant::now();
        // What is known at each time: whether they left it alone, and pause.
        let over = |looks: &[(u64, bool, bool)]| {
            let mut waiting = Waiting::since(began);
            looks.iter().find_map(|(ms, alone, pauses)| {
                let done = waiting.over(began + Duration::from_millis(*ms), *alone, *pauses)?;
                Some((*ms, done))
            })
        };
        assert_eq!(over(&[(0, true, false)]), Some((0, true)));
        // Their yes to a card was the last thing they did.
        let answered = [(300, false, true), (9000, false, true), (9900, true, true)];
        assert_eq!(over(&answered), Some((9900, true)));
        // They type on after a pause, or without one.
        let goes_on = [(300, false, true), (600, false, true), (900, false, false)];
        assert_eq!(over(&goes_on), Some((900, false)));
        assert_eq!(over(&[(300, false, false)]), None);
        let types = [(4900, false, false), (5000, false, false)];
        assert_eq!(over(&types), Some((5000, false)));
        // Nothing tells of them.
        assert_eq!(
            over(&[(300, false, true), (10_600, false, true)]),
            Some((10_600, false))
        );
    }

    #[test]
    fn the_person_is_put_back_only_from_where_a_shut_menu_moved_them() {
        let front = |id: i64, name: &str, window: Option<&str>| PersonAt {
            workspace: WorkspaceRef {
                id,
                name: name.into(),
            },
            window: window.map(|a| a.parse().unwrap()),
        };
        let back = |was: &PersonAt, is: &PersonAt| way_back(was, is).unwrap_or_default();
        let mut menus = window("0x1", "featherpad", 7, 0);
        menus.workspace = front(1, "1", None).workspace;
        let there = front(1, "1", Some("0x1"));
        // Another window of the workspace.
        let beside = front(1, "1", Some("0x2"));
        assert!(there.at_one_of(std::slice::from_ref(&menus)));
        assert_eq!(back(&beside, &there), r#"{ window = "address:0x2" }"#);
        assert_eq!(way_back(&beside, &beside), None);
        // Another workspace, an empty or a named one too; its window comes with it, or is next.
        let away = front(3, "3", Some("0x3"));
        assert_eq!(back(&away, &there), r#"{ workspace = "3" }"#);
        let other = front(3, "3", Some("0x4"));
        assert_eq!(back(&away, &other), r#"{ window = "address:0x3" }"#);
        assert_eq!(
            back(&front(0, "mail", None), &there),
            r#"{ workspace = "name:mail" }"#
        );
        // They went on to another workspace meanwhile.
        assert!(!front(4, "4", None).at_one_of(&[menus]));
    }

    /// A window as Hyprland lists it (its j/clients JSON).
    fn window(address: &str, class: &str, pid: i64, focus_history_id: i64) -> Window {
        serde_json::from_value(json!({
            "address": address, "mapped": true, "hidden": false, "at": [0, 0],
            "size": [800, 600], "workspace": { "id": 1, "name": "1" }, "floating": false,
            "monitor": 0, "class": class, "title": "", "initialClass": class,
            "initialTitle": "", "pid": pid, "xwayland": false, "fullscreen": 0,
            "focusHistoryID": focus_history_id,
        }))
        .unwrap()
    }

    #[test]
    fn an_x11_window_is_clicked_with_the_pointer() {
        let mut firefox = window("0x1", "firefox", 1, 0);
        assert!(clicked_directly(Under::Window(&firefox)).is_some());
        firefox.xwayland = true;
        assert!(clicked_directly(Under::Window(&firefox)).is_none());
        assert!(clicked_directly(Under::Nothing).is_none());
    }

    #[test]
    fn a_covered_picture_shows_nothing_of_a_chat_but_the_agents_window_over_it() {
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        // The screen is 1, the agent's window 2 in its own picture.
        let screen = || Frame::from_rgb(8, 6, &[1; 8 * 6 * 3]);
        let window = Frame::from_rgb(4, 3, &[2; 4 * 3 * 3]);
        let at = |frame: &Frame, x: usize, y: usize| frame.rgb()[(y * 8 + x) * 3];
        let grey = own::COVER[0];

        let mut frame = screen();
        let told = paint(&mut frame, &[rect(0, 0, 3, 2)], vec![], None);
        assert_eq!(told, [rect(0, 0, 3, 2)]);
        assert_eq!((at(&frame, 2, 1), at(&frame, 3, 1)), (grey, 1));
        assert_eq!(at(&frame, 2, 2), 1);

        // The window lies over a chat to the left: its part is seen, the chat's rest isn't.
        let mut frame = screen();
        let place = rect(2, 1, 4, 3);
        let told = paint(
            &mut frame,
            &[],
            vec![rect(0, 0, 4, 6)],
            Some((&window, place)),
        );
        assert_eq!(told, [rect(0, 0, 4, 6)]);
        assert_eq!((at(&frame, 1, 1), at(&frame, 2, 1)), (grey, 2));
        assert_eq!((at(&frame, 3, 4), at(&frame, 4, 1)), (grey, 1));

        // A chat wholly under it isn't told of; a card over both stays covered.
        let mut frame = screen();
        let told = paint(
            &mut frame,
            &[rect(5, 0, 3, 3)],
            vec![rect(2, 1, 4, 3)],
            Some((&window, place)),
        );
        assert_eq!(told, [rect(5, 0, 3, 3)]);
        assert_eq!((at(&frame, 4, 1), at(&frame, 5, 1)), (2, grey));
        // Without its picture the window is covered with the chat.
        let mut frame = screen();
        let told = paint(&mut frame, &[], vec![rect(2, 1, 4, 3)], None);
        assert_eq!((told.len(), at(&frame, 4, 1)), (1, grey));

        // One in another is told of once.
        let areas = [rect(1, 1, 2, 2), rect(0, 0, 4, 4), rect(0, 0, 4, 4)];
        let told = paint(&mut screen(), &areas, vec![], None);
        assert_eq!(told, [rect(0, 0, 4, 4)]);
    }

    #[test]
    fn a_picture_waits_only_for_a_closed_card_that_would_be_seen_covered() {
        let whole = Area::new([0, 0], [1920, 1080]);
        let card = Area::new([600, 400], [640, 680]);
        let until = Instant::now();
        let hidden = |above: &[Area], below: &[(Area, Option<Instant>)]| Hidden {
            above: above.to_vec(),
            below: below.to_vec(),
        };
        let gone = hidden(&[], &[(card, Some(until))]);
        assert_eq!(gone.goes(whole, None), Some(until));
        // Under the agent's window nothing of it shows, unless it reaches out of it.
        assert_eq!(gone.goes(whole, Some(whole)), None);
        let half = Area::new([0, 0], [960, 1080]);
        assert_eq!(gone.goes(whole, Some(half)), Some(until));
        // Nor on another monitor.
        let second = Area::new([1920, 0], [1920, 1080]);
        assert_eq!(gone.goes(second, None), None);
        // One that is there now isn't waited for, and covers what was there before.
        assert_eq!(hidden(&[card], &[]).goes(whole, None), None);
        let again = hidden(&[card], &[(card, Some(until))]);
        assert_eq!(again.goes(whole, None), None);
        assert_eq!(hidden(&[], &[(card, None)]).goes(whole, None), None);
    }

    #[test]
    fn a_covered_area_is_told_in_the_pixels_the_model_sees() {
        let area = Rect {
            x: 5,
            y: 10,
            width: 10,
            height: 11,
        };
        let same = scaled(area, (100, 100), (100, 100));
        assert_eq!(same, area);
        let half = scaled(area, (100, 100), (50, 50));
        assert_eq!((half.x, half.y, half.width, half.height), (2, 5, 6, 6));
        let whole = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1200,
        };
        let seen = scaled(whole, (1920, 1200), (1229, 768));
        assert_eq!((seen.width, seen.height), (1229, 768));
    }

    #[test]
    fn text_is_waited_for_only_in_the_field_it_was_typed_into() {
        let field = |n: u32| Node::new(":1.7", &format!("/org/a11y/{n}")).unwrap();
        let mut typed = Typed {
            text: Some("Ada".into()),
            into: Some(field(1)),
            escape: false,
            at: Instant::now(),
        };
        assert_eq!(typed.shows_in(&field(1)), Some("Ada"));
        assert_eq!(typed.shows_in(&field(2)), None);
        // Where it went isn't known: it may be this one.
        typed.into = None;
        assert_eq!(typed.shows_in(&field(2)), Some("Ada"));
    }

    #[test]
    fn keys_that_fail_partway_say_so() {
        let gone = || -> Error {
            let source = std::io::ErrorKind::ConnectionRefused.into();
            let socket = "/run/hypr".into();
            skyarch_hypr::Error::Io { socket, source }.into()
        };
        let why = |begun, e| partway(begun, e).to_string();
        assert_eq!(why(false, gone()), gone().to_string());
        let begun = why(true, gone());
        assert!(begun.starts_with("done in part") && begun.ends_with(&gone().to_string()));
        // These have words for it themselves.
        let stopped = Stopped::over(true, false, true).unwrap_err();
        assert_eq!(why(true, stopped.clone().into()), stopped.to_string());
        let elsewhere = || qt::Elsewhere {
            by: qt::Taker::Window,
            begun: true,
            terminal: false,
        };
        assert_eq!(why(true, elsewhere().into()), elsewhere().to_string());
    }

    #[test]
    fn text_typed_earlier_isnt_said_to_be_in_the_field_of_a_refused_one() {
        let field = |n: u32| Node::new(":1.7", &format!("/org/a11y/{n}")).unwrap();
        let began = Instant::now();
        let mut typed = Typed {
            text: Some("Ada".into()),
            into: None,
            escape: false,
            at: began,
        };
        typed.went_into(field(1), began);
        assert_eq!(typed.shows_in(&field(1)), Some("Ada"));
        // The next text, for another field, was refused before any of it was typed.
        typed.went_into(field(2), began + Duration::from_millis(1));
        assert_eq!(typed.shows_in(&field(1)), Some("Ada"));
        assert_eq!(typed.shows_in(&field(2)), None);
    }

    #[test]
    fn keys_go_only_to_the_window_they_were_judged_for() {
        let form = window("0x1", "firefox", 1, 0);
        let dialog = window("0x2", "firefox", 1, 0);
        assert!(still(Some(form.address), &form, "").is_ok());
        assert!(still(None, &dialog, "").is_ok());
        let why = Error::from(still(Some(form.address), &dialog, "").unwrap_err());
        assert!(why.is::<OtherWindow>());
        assert!(why.to_string().contains("not done"));
    }

    #[test]
    fn what_was_typed_last_must_show() {
        assert_eq!(stands("echo tester-ok").as_deref(), Some("echo tester-ok"));
        assert_eq!(stands("cd /tmp\nls -l").as_deref(), Some("ls -l"));
        // Run, completed, or nothing to see.
        assert_eq!(stands("ls\n"), None);
        assert_eq!(stands("cat no\t"), None);
        assert_eq!(stands("  "), None);
    }

    #[test]
    fn a_coding_agent_has_its_terminals_workspace_without_the_terminal() {
        let mut windows = vec![
            window("0x1", "kitty", 10, 0),
            window("0x2", "editor", 20, 1),
            window("0x3", "mail", 30, 2),
            window("0x4", "hidden", 40, 3),
        ];
        windows[2].workspace.id = 2;
        windows[3].workspace = WorkspaceRef {
            id: -97,
            name: "special:hidden-1-x".into(),
        };
        let within = Within::of(&windows, &[12, 11, 10, 5]).unwrap();
        assert_eq!(within.workspace(), 1);
        let may = |at: usize| {
            let window = &windows[at];
            (
                within.outside(window).is_none(),
                within.elsewhere(window).is_none(),
            )
        };
        assert_eq!(may(0), (false, true), "it may be arranged, not typed into");
        assert_eq!(may(1), (true, true));
        assert_eq!(may(2), (false, false));
        assert_eq!(may(3), (true, true), "hidden from here");
        let settings = window("0x5", own::SETTINGS_CLASS, 50, 4);
        assert!(within.outside(&settings).is_some());
        assert!(Within::of(&windows, &[12]).is_err());
        // One program with windows on two workspaces: which one is its can't be told.
        windows[2].pid = 10;
        assert!(Within::of(&windows, &[10]).is_err());
    }

    #[test]
    fn a_window_is_held_by_the_other_request_that_acted_in_it() {
        let window = |address: &str| address.parse::<Address>().unwrap();
        let work = |goal: &str, address: &str| Work {
            goal: goal.into(),
            claimed: vec![(window(address), "firefox".into())],
            ..Work::default()
        };
        let mut works = HashMap::from([
            (1, work("write a mail", "0x10")),
            (2, work("search", "0x20")),
        ]);
        assert_eq!(
            holder(&works, Some(2), window("0x10")),
            Some("write a mail")
        );
        assert_eq!(holder(&works, Some(1), window("0x10")), None, "its own");
        assert_eq!(holder(&works, Some(1), window("0x30")), None);
        // Free again once that request is over.
        works.remove(&1);
        assert_eq!(holder(&works, Some(2), window("0x10")), None);
    }

    #[test]
    fn another_requests_use_of_a_window_counts_until_it_is_seen() {
        let window = |address: &str| address.parse::<Address>().unwrap();
        let (kitty, editor) = (window("0x10"), window("0x20"));
        let mut uses = Uses::default();
        // Requests 1 and 2 looked at kitty before anything was done; 1 typed in it and ended.
        let seen = uses.count;
        uses.note(1, "type good", kitty);
        uses.forget(Some(seen));
        assert_eq!(uses.since(seen, Some(2), kitty), Some("type good"));
        // Its own typing doesn't stop a request, nor does what is done in another window.
        assert_eq!(uses.since(seen, Some(1), kitty), None);
        assert_eq!(uses.since(seen, Some(2), editor), None);
        // Once 2 has looked again it may act, until another uses the window again.
        let seen = uses.count;
        assert_eq!(uses.since(seen, Some(2), kitty), None);
        uses.note(2, "type morning", kitty);
        assert_eq!(uses.since(seen, Some(2), kitty), None);
        uses.note(3, "clear it", kitty);
        assert_eq!(uses.since(seen, Some(2), kitty), Some("clear it"));
        // With no request running nothing is kept.
        uses.forget(None);
        assert!(uses.last.is_empty());
    }

    /// Monitor `id`, showing `workspace`.
    fn monitor(id: i64, workspace: i64, focused: bool) -> Monitor {
        serde_json::from_value(json!({
            "id": id, "name": format!("DP-{id}"), "description": "", "width": 1920,
            "height": 1080, "refreshRate": 60.0, "x": 0, "y": 0, "scale": 1.0, "transform": 0,
            "focused": focused, "disabled": false,
            "activeWorkspace": { "id": workspace, "name": workspace.to_string() },
            "specialWorkspace": { "id": 0, "name": "" },
        }))
        .unwrap()
    }

    #[test]
    fn a_request_is_about_a_window_of_the_workspace_it_is_asked_on() {
        let about = |windows: &[&Window], monitors: &[Monitor]| {
            let windows: Vec<Window> = windows.iter().copied().cloned().collect();
            asked_about(&windows, monitors, None).map(|w| w.class)
        };
        let here = [monitor(0, 1, true)];
        let mut elsewhere = window("0x10", "firefox", 7, 0);
        elsewhere.workspace.id = 2;
        // An empty workspace: the window focused before, on another one, isn't it.
        assert_eq!(about(&[&elsewhere], &here), None);
        // Asked in a pinned chat: the window here that had the focus before the chat.
        let chat = window("0x20", SHELL_CLASS, 8, 1);
        let kitty = window("0x30", "kitty", 9, 2);
        let editor = window("0x40", "featherpad", 10, 3);
        let found = about(&[&elsewhere, &chat, &editor, &kitty], &here);
        assert_eq!(found.as_deref(), Some("kitty"));
        // The pinned chat alone is no window to work in.
        assert_eq!(about(&[&elsewhere, &chat], &here), None);
        // Nor is one that another monitor shows.
        elsewhere.monitor = 1;
        let both = [monitor(0, 1, true), monitor(1, 2, false)];
        assert_eq!(about(&[&elsewhere], &both), None);
    }

    #[test]
    fn no_window_has_the_keyboard_while_a_layer_has_it() {
        let front = window("0x10", "firefox", 7, 0);
        let behind = window("0x20", "kitty", 8, 1);
        let types = |held: Result<bool, ()>, window| types_in(Some(&front), &held, window);
        assert!(types(Ok(false), &front) && !types(Ok(false), &behind));
        assert!(!types(Ok(true), &front));
        assert!(!types(Err(()), &front), "Hyprland doesn't say");
        assert!(
            !types_in(None, &Ok::<_, ()>(false), &front),
            "an empty workspace"
        );
    }

    #[test]
    fn a_window_may_go_on_under_the_card() {
        let layer = |namespace: &str| Layer {
            monitor: "DP-0".into(),
            level: 3,
            at: [0, 0],
            size: [720, 760],
            namespace: namespace.into(),
            pid: 1,
        };
        let quiet = [
            "skyarch-bar",
            "skyarch-approval",
            PASS_THROUGH,
            SIGN,
            skyarch_hypr::HEARING,
        ]
        .map(layer);
        assert!(!quiet.iter().any(is_card));
        assert!(CARDS.map(layer).iter().all(is_card));
        // The notes with a picture say only of the card that the window may go on under it.
        assert!(has_card(&[layer("skyarch-bar"), layer(CARD)], "DP-0"));
        assert!(!has_card(&[layer(CARD)], "DP-1"), "on another monitor");
        assert!(!has_card(&quiet, "DP-0"));
    }

    #[test]
    fn skyarchs_surfaces_over_a_window_are_in_the_way_of_it() {
        let monitors = [monitor(0, 1, true)];
        let layer = |namespace: &str, at, size| Layer {
            monitor: "DP-0".into(),
            level: 3,
            at,
            size,
            namespace: namespace.into(),
            pid: -1,
        };
        let form = window("0x10", "form", 7, 0);
        let own = |w: &Window| w.class == "ai.skyarch.Shell";
        let veiled = |layers: &[Layer], windows: &[Window]| {
            veils(false, layers, windows, &monitors, &form, own)
        };
        let (over, beside) = ([700, 500], [800, 0]);
        let size = [300, 300];
        assert!(!veiled(&[], std::slice::from_ref(&form)));
        // One with the keyboard is, wherever it is, and any other where it lies over the window.
        assert!(veils(true, &[], &[], &monitors, &form, own));
        for other in ["skyarch-approval", "skyarch-password", "skyarch-question"] {
            assert!(veiled(&[layer(other, over, size)], &[]), "{other}");
            assert!(!veiled(&[layer(other, beside, size)], &[]), "{other}");
        }
        // Not the bar, the dock, the sheet that clicks go through, or what isn't skyarch's.
        for other in [
            "skyarch-bar",
            "skyarch-dock",
            skyarch_hypr::PASS_THROUGH,
            skyarch_hypr::LEVEL,
            AGENT_POINTER,
            "notifications",
        ] {
            assert!(!veiled(&[layer(other, over, size)], &[]), "{other}");
        }
        let mut chat = window("0x20", "ai.skyarch.Shell", 8, 1);
        chat.at = over;
        assert!(veiled(&[], &[form.clone(), chat.clone()]));
        chat.at = beside;
        assert!(!veiled(&[], &[form.clone(), chat]));
        // A picture of a window that isn't shown has all of it.
        let mut hidden = form.clone();
        hidden.workspace.id = 9;
        let card = [layer(CARD, over, size)];
        assert!(!veils(true, &card, &[], &monitors, &hidden, own));
    }

    #[test]
    fn another_programs_window_is_in_the_way_only_where_it_covers_a_field() {
        let monitors = [monitor(0, 1, true)];
        let form = window("0x10", "form", 7, 1);
        let [x, y] = form.at;
        let [width, height] = form.size;
        let places = [
            Point {
                x: x + 50,
                y: y + 50,
            },
            Point {
                x: x + 50,
                y: y + 100,
            },
        ];
        let own = |w: &Window| w.class == "ai.skyarch.Shell";
        // Whether it may be, and by what a field surely is covered.
        let covered = |other: &Window| {
            let windows = [form.clone(), other.clone()];
            (
                overlapped(&windows, &monitors, &form, own),
                covered_by(&windows, &monitors, &form, &places, own),
            )
        };
        let other = |at, size| {
            let mut other = window("0x20", "firefox", 8, 0);
            (other.at, other.size) = (at, size);
            other
        };
        let browser = || Some("firefox".to_owned());
        // A fullscreen one, and one over the second field alone.
        let mut whole = other([0, 0], [1920, 1080]);
        whole.fullscreen = 2;
        assert_eq!(covered(&whole), (true, browser()));
        let mut small = other([x + 40, y + 90], [30, 30]);
        small.floating = true;
        assert_eq!(covered(&small), (true, browser()));

        // In front of the form, but beside it, or over what isn't a field: work goes on there as ever.
        assert_eq!(covered(&other([x + width, y], [300, 300])), (false, None));
        assert_eq!(covered(&other([x, y + height], [300, 300])), (false, None));
        small.at = [x + 200, y + 200];
        assert_eq!(covered(&small), (true, None));
        // Behind the form, on another workspace, or skyarch's, for which there is a rule already.
        let mut behind = whole.clone();
        behind.focus_history_id = 5;
        assert_eq!(covered(&behind), (false, None));
        let mut elsewhere = whole.clone();
        elsewhere.workspace.id = 9;
        assert_eq!(covered(&elsewhere), (false, None));
        let mut chat = whole.clone();
        chat.class = "ai.skyarch.Shell".into();
        assert_eq!(covered(&chat), (false, None));
        // The form is on a workspace that nobody sees, where it is clicked in by its address.
        let mut hidden = form.clone();
        hidden.workspace.id = 9;
        let windows = [hidden.clone(), whole];
        assert!(!overlapped(&windows, &monitors, &hidden, own));
        assert_eq!(covered_by(&windows, &monitors, &hidden, &places, own), None);
    }

    #[test]
    fn a_window_nobody_sees_is_given_any_click_unless_hyprland_cannot() {
        let mut page = window("0x10", "web", 7, 3);
        page.workspace = WorkspaceRef {
            id: -98,
            name: "special:hidden-1-10".into(),
        };
        page.at = [100, 40];
        assert!(gives_clicks(true, &page) && !gives_clicks(false, &page));
        let mut old = page.clone();
        old.xwayland = true;
        assert!(!gives_clicks(true, &old));
        // Each says what doesn't work there, what does, and that the user is asked last.
        for (why, said) in [
            ("an X11 window", only_shown(&old, true)),
            ("this Hyprland", only_shown(&page, false)),
        ] {
            assert!(said.contains(why) && said.contains("isn't shown"), "{said}");
            assert!(said.contains("Keys and text work there"), "{said}");
            assert!(said.contains("Only if none of that"), "{said}");
        }
        // The place counts from the window's corner, wherever that is, and any button is one.
        let at = Point { x: 150, y: 60 };
        for (button, code) in [
            (MouseButton::Left, 272),
            (MouseButton::Right, 273),
            (MouseButton::Middle, 274),
        ] {
            let click = send_click(&page, at, Some(pressed(button)), false);
            let place = format!("button = {code}, x = 50, y = 20, window = \"address:0x10\"");
            assert!(click.contains(&place), "{click}");
        }
    }

    #[test]
    fn a_field_is_picked_through_skyarchs_surfaces_only() {
        let monitors = [monitor(0, 1, true)];
        let layer = |namespace: &str| Layer {
            monitor: monitors[0].name.clone(),
            level: 3,
            at: [0, 0],
            size: [400, 600],
            namespace: namespace.into(),
            pid: -1,
        };
        let mut form = window("0x10", "form", 7, 1);
        form.workspace.name = monitors[0].active_workspace.name.clone();
        let own = |w: &Window| w.class == "ai.skyarch.Shell";
        let at = Point { x: 100, y: 100 };
        let under = |layers: &[Layer], windows: &[Window], at| {
            under_shell(layers, windows, &monitors, &form, at, own)
        };
        let alone = [form.clone()];
        for ours in [CARD, "skyarch-apps", "skyarch-approval"] {
            assert!(under(&[layer(ours)], &alone, at), "{ours}");
            assert!(!under(&[layer(ours)], &alone, Point { x: 500, y: 100 }));
        }
        // Clicks go through the sheet, and what isn't skyarch's stays in the way.
        for other in [
            skyarch_hypr::PASS_THROUGH,
            skyarch_hypr::LEVEL,
            AGENT_POINTER,
            "notifications",
        ] {
            assert!(!under(&[layer(other)], &alone, at), "{other}");
        }
        assert!(!under(&[], &alone, at));
        for (class, ours) in [("ai.skyarch.Shell", true), ("firefox", false)] {
            let mut front = window("0x20", class, 8, 0);
            front.floating = true;
            front.workspace = form.workspace.clone();
            assert_eq!(under(&[], &[form.clone(), front], at), ours, "{class}");
        }
    }

    #[test]
    fn a_window_the_agent_opened_counts_though_it_never_had_the_focus() {
        let here = [monitor(0, 1, true)];
        // skyarch's card has the keyboard, and Hyprland never gave the window the focus.
        let kitty = window("0x10", "kitty", 7, -1);
        let about = |windows: &[Window], left| asked_about(windows, &here, left).map(|w| w.class);
        let found = about(std::slice::from_ref(&kitty), None);
        assert_eq!(found.as_deref(), Some("kitty"));
        // One the user has focused comes first; of the others, the one opened last.
        let editor = window("0x20", "featherpad", 8, 3);
        let found = about(&[editor, kitty.clone()], None);
        assert_eq!(found.as_deref(), Some("featherpad"));
        let calculator = window("0x30", "galculator", 9, -1);
        let found = about(&[kitty, calculator], None);
        assert_eq!(found.as_deref(), Some("galculator"));
    }

    #[test]
    fn a_follow_up_goes_on_where_the_last_request_left_off() {
        let here = [monitor(0, 1, true)];
        let kitty = window("0x10", "kitty", 7, -1);
        let editor = window("0x20", "featherpad", 8, 0);
        let windows = [kitty.clone(), editor.clone()];
        let left = Some(LeftOff {
            window: kitty.address,
            user: user_focus(&windows),
        });
        let about = |windows: &[Window]| asked_about(windows, &here, left).map(|w| w.class);
        assert_eq!(about(&windows).as_deref(), Some("kitty"));
        // The chat itself taking the focus says nothing about the window meant.
        let mut chat = window("0x30", SHELL_CLASS, 9, 0);
        let behind = window("0x20", "featherpad", 8, 1);
        assert_eq!(
            about(&[kitty.clone(), behind.clone(), chat.clone()]).as_deref(),
            Some("kitty")
        );
        // The user went to another window since: that one.
        chat.focus_history_id = 1;
        let browser = window("0x40", "firefox", 10, 0);
        let mut behind = behind;
        behind.focus_history_id = 2;
        assert_eq!(
            about(&[kitty.clone(), behind, chat, browser]).as_deref(),
            Some("firefox")
        );
        // Closed, or on a workspace the user isn't on, it isn't the one either.
        assert_eq!(
            about(std::slice::from_ref(&editor)).as_deref(),
            Some("featherpad")
        );
        let mut away = kitty;
        away.workspace.id = 2;
        assert_eq!(about(&[away, editor]).as_deref(), Some("featherpad"));
    }

    #[test]
    fn the_pointer_acts_in_the_window_under_it() {
        let monitors = [monitor(0, 1, true)];
        let mut agent = window("0x10", "featherpad", 7, 1);
        agent.at = [1000, 0];
        let windows = [agent.clone(), window("0x20", "kitty", 9, 0)];
        let used = |action: &Action, agent: &Window| -> Vec<String> {
            acted_in(action, Some(agent), &windows, &monitors)
                .into_iter()
                .map(|w| w.class)
                .collect()
        };
        let (here, there) = (Point { x: 1005, y: 5 }, Point { x: 5, y: 5 });
        let button = MouseButton::Left;
        let click = |at| Action::Click {
            at,
            button,
            double: false,
        };
        assert_eq!(used(&click(Some(there)), &agent), ["kitty"]);
        assert_eq!(used(&click(Some(here)), &agent), ["featherpad"]);
        assert_eq!(used(&click(None), &agent), ["featherpad"]);
        let drag = Action::Drag {
            from: here,
            to: there,
            button,
        };
        assert_eq!(used(&drag, &agent), ["featherpad", "kitty"]);
        // Keys go to the agent's window, whatever is under the pointer; a switch acts in none.
        let text = Action::Type { text: "a".into() };
        assert_eq!(used(&text, &agent), ["featherpad"]);
        let switch = Action::Focus {
            window: "0x20".into(),
        };
        assert!(used(&switch, &agent).is_empty());
        // On a workspace nobody is looking at, the agent saw its own window alone.
        agent.workspace.id = 9;
        assert_eq!(used(&click(Some(there)), &agent), ["featherpad"]);
    }

    #[test]
    fn everything_but_the_area_is_around_it() {
        let area = Rect {
            x: 10,
            y: 20,
            width: 30,
            height: 40,
        };
        let is_around = |x: u32, y: u32| {
            let point = Rect {
                x,
                y,
                width: 1,
                height: 1,
            };
            around(area).iter().any(|r| point.within(r))
        };
        for (x, y) in [(10, 20), (39, 59), (25, 30)] {
            assert!(!is_around(x, y), "{x},{y} is in it");
        }
        for (x, y) in [(9, 30), (40, 30), (25, 19), (25, 60), (0, 0), (7000, 4000)] {
            assert!(is_around(x, y), "{x},{y} is outside it");
        }
    }

    #[test]
    fn a_covered_chat_is_not_waited_for_unless_the_agents_window_is_over_it() {
        let monitor = |transform| -> Monitor {
            serde_json::from_value(json!({
                "id": 0, "name": "DP-1", "description": "", "width": 2880, "height": 1620,
                "refreshRate": 60.0, "x": 100, "y": 0, "scale": 1.5, "transform": transform,
                "focused": true, "disabled": false, "activeWorkspace": { "id": 1, "name": "1" },
            }))
            .unwrap()
        };
        let window = |address: &str, class: &str, at: [i32; 2], floating, workspace| -> Window {
            serde_json::from_value(json!({
                "address": address, "mapped": true, "hidden": false, "at": at,
                "size": [400, 600], "workspace": { "id": workspace, "name": "" },
                "floating": floating, "monitor": 0, "class": class, "title": "",
                "initialClass": class, "initialTitle": "", "pid": 1, "xwayland": false,
                "fullscreen": 0, "focusHistoryID": 0,
            }))
            .unwrap()
        };
        let page = window("0x1", "firefox", [100, 40], false, 1);
        let chat = window("0x2", SHELL_CLASS, [300, 100], true, 1);
        let desk = |windows: &[&Window], transform| Desk {
            monitors: vec![monitor(transform)],
            windows: windows.iter().map(|w| (*w).clone()).collect(),
            layers: Vec::new(),
        };
        let own = |w: &Window| w.class == SHELL_CLASS;
        let place = Rect {
            x: 300,
            y: 150,
            width: 600,
            height: 900,
        };
        let both = desk(&[&page, &chat], 0);
        // Over the agent's window, and with no window to look at.
        let none = Trails::default();
        let ignored = beside(&both, "DP-1", Some(&page), own, &none);
        assert!(
            ignored.contains(&place) && ignored.len() == 5,
            "{ignored:?}"
        );
        assert_eq!(beside(&both, "DP-1", None, own, &none), [place]);
        // A picture that shows it waits for it.
        assert_eq!(beside(&both, "DP-1", None, |_| false, &none), []);
        // The agent's window is over it: that is drawn there, and has to be still.
        let floats = Window {
            floating: true,
            ..page.clone()
        };
        let under = desk(&[&chat, &floats], 0);
        assert!(!beside(&under, "DP-1", Some(&floats), own, &none).contains(&place));
        // The chat itself is waited for, one that isn't shown is nowhere, and on a turned monitor
        // its place in the picture isn't known.
        assert!(!beside(&both, "DP-1", Some(&chat), own, &none).contains(&place));
        let away = window("0x3", SHELL_CLASS, [300, 100], true, 2);
        assert_eq!(
            beside(&desk(&[&page, &away], 0), "DP-1", None, own, &none),
            []
        );
        assert_eq!(
            beside(&desk(&[&page, &chat], 1), "DP-1", None, own, &none),
            []
        );
        // Nor is the agent's pointer waited for, wherever it is on its way.
        let mut pointed = desk(&[&page], 0);
        pointed.layers.push(Layer {
            monitor: "DP-1".into(),
            level: 3,
            at: [201, 201],
            size: [64, 64],
            namespace: AGENT_POINTER.into(),
            pid: 1,
        });
        let around = Rect {
            x: 150,
            y: 300,
            width: 99,
            height: 99,
        };
        assert_eq!(beside(&pointed, "DP-1", None, own, &none), [around]);
    }

    #[test]
    fn the_pointer_never_presses_on_skyarchs_own_surfaces() {
        let monitor: Monitor = serde_json::from_value(json!({
            "id": 0, "name": "Virtual-1", "description": "", "width": 1920, "height": 1080,
            "refreshRate": 60.0, "x": 0, "y": 0, "scale": 1.0, "transform": 0, "focused": true,
            "disabled": false, "activeWorkspace": { "id": 1, "name": "1" },
        }))
        .unwrap();
        let monitors = [monitor];
        let layer = |namespace: &str, level| Layer {
            monitor: "Virtual-1".into(),
            level,
            at: [900, 0],
            size: [300, 200],
            namespace: namespace.into(),
            pid: 1,
        };
        let shell = |l: &Layer| l.namespace.starts_with("skyarch");
        let card = Point { x: 950, y: 100 };
        let page = Point { x: 100, y: 100 };
        let covers = |layers: &[Layer], windows: &[Window], at| {
            on_shell(layers, windows, &monitors, &[page, at], shell)
        };
        // An approval's card, over a window; beside it is free.
        assert!(covers(&[layer("skyarch-approval", 3)], &[], card));
        assert!(!covers(&[layer("skyarch-approval", 3)], &[], page));
        // Clicks go through the progress sheet, and a layer under windows isn't in the way; a
        // stranger's layer is the policy's to judge.
        let through = [
            skyarch_hypr::PASS_THROUGH,
            skyarch_hypr::SIGN,
            skyarch_hypr::HEARING,
        ];
        for name in through {
            assert!(!covers(&[layer(name, 3)], &[], card));
        }
        assert!(!covers(&[layer("skyarch-background", 0)], &[], card));
        assert!(!covers(&[layer("waybar", 2)], &[], card));
        // The password's window: no click, and no key in any window while it is there.
        let password = layer(PASSWORD, 3);
        assert!(covers(std::slice::from_ref(&password), &[], card));
        let layers = [layer("waybar", 2), password];
        assert!(asks_password(&layers, |_| true));
        assert!(!asks_password(&layers, |_| false), "a stranger's");
        assert!(!asks_password(&[layer("skyarch-approval", 3)], |_| true));
        // A pinned chat, whose card has the same buttons.
        let mut chat = window("0x1", SHELL_CLASS, 7, 3);
        assert!(covers(&[], std::slice::from_ref(&chat), page));
        // Tiled, it isn't where another program's window floats; floating, it may be on top.
        let mut dialog = window("0x2", "firefox", 8, 0);
        dialog.floating = true;
        assert!(!covers(&[], &[chat.clone(), dialog.clone()], page));
        chat.floating = true;
        assert!(covers(&[], &[chat.clone(), dialog], page));
        // On a workspace nobody sees, it is in nobody's way.
        chat.workspace.id = 9;
        assert!(!covers(&[], &[chat], page));

        // What a click on a control lands in: the control's window only where nothing else is.
        let shop = window("0x5", "firefox", 9, 1);
        let mut over = window("0x6", "mpv", 10, 0);
        (over.floating, over.at, over.size) = (true, [50, 50], [100, 100]);
        let both = [shop.clone(), over];
        let front = |layers: &[Layer], at| in_front(layers, &both, &monitors, shop.address, at);
        let beside = Point { x: 400, y: 400 };
        assert_eq!(front(&[], beside), None);
        assert!(front(&[], page).unwrap().starts_with("mpv"));
        assert!(
            front(&[], Point { x: 1000, y: 100 }).is_some(),
            "outside it"
        );
        let mut notice = layer("notifications", 3);
        notice.at = [350, 350];
        assert!(
            front(&[notice], beside)
                .unwrap()
                .starts_with("notifications")
        );
    }

    #[test]
    fn the_agent_never_presses_the_keys_that_answer_approvals() {
        let answers = |keys: &str| answers_approvals(keys.parse().unwrap());
        assert!(answers("super+y") && answers("super+n") && answers("super+shift+y"));
        assert!(!answers("y") && !answers("ctrl+n") && !answers("super+l"));
    }

    #[test]
    fn controls_and_keys_are_used_in_the_agents_window() {
        let at = Point { x: 5, y: 5 };
        let control = Action::Activate {
            control: "button \"Send\"".into(),
            at,
        };
        assert!(in_agents_window(&control));
        assert!(in_agents_window(&Action::Type { text: "a".into() }));
        assert!(in_agents_window(&Action::Key {
            combos: vec!["enter".into()]
        }));
        let click = Action::Click {
            at: Some(at),
            button: MouseButton::Left,
            double: false,
        };
        assert!(!in_agents_window(&click));
        // Leaving a window another chat holds is how the agent gets on.
        assert!(!in_agents_window(&Action::Focus {
            window: "0x20".into()
        }));
    }

    #[test]
    fn a_window_named_by_its_address_is_gone_to_or_closed() {
        let window = "0x20".to_owned();
        let there = "0x20".parse().ok();
        let close = Action::Close {
            window: window.clone(),
        };
        assert_eq!(addressed(&close), there);
        assert!(!in_agents_window(&close));
        assert_eq!(addressed(&Action::Focus { window }), there);
        assert_eq!(addressed(&Action::Workspace { number: 2 }), None);
        // The keys for it on other desktops, alone.
        let keys = |keys: &[&str]| keys.iter().map(|k| k.to_string()).collect::<Vec<_>>();
        assert!(closes(&keys(&["Alt+F4"])));
        assert!(!closes(&keys(&["ctrl+w"])) && !closes(&keys(&["alt+f4", "enter"])));
    }

    #[test]
    fn the_desktops_own_shortcuts_are_told() {
        let bind = |modmask: u32, key: &str, keycode: u32, submap: &str| -> Bind {
            serde_json::from_value(json!({
                "modmask": modmask, "key": key, "keycode": keycode, "submap": submap,
            }))
            .unwrap()
        };
        let binds = [
            bind(64, "4", 0, ""),
            bind(65, "Q", 0, ""),
            bind(68, "left", 0, ""),
            bind(64, "", 14, ""),
            bind(0, "escape", 0, "resize"),
            bind(64, "mouse:272", 0, ""),
        ];
        let bound = |keys: &str, position| is_bound(&binds, keys.parse().unwrap(), position);
        for keys in ["super+4", "shift+super+q", "ctrl+super+left"] {
            assert!(bound(keys, None), "{keys}");
        }
        for keys in ["super+shift+4", "super+q", "4", "ctrl+left", "escape"] {
            assert!(!bound(keys, None), "{keys}");
        }
        // By its place on the keyboard.
        assert!(bound("super+5", Some(14)) && !bound("super+5", Some(15)));
    }

    #[test]
    fn on_another_workspace_the_agent_leaves_its_windows_behind() {
        let (editor, dialog) = (
            window("0x10", "featherpad", 7, 0),
            window("0x20", "a", 7, 1),
        );
        let mut work = Work {
            focus: Some(AgentFocus::of(&dialog)),
            previous: vec![AgentFocus::of(&editor)],
            before: Some((vec![editor.address], Instant::now())),
            ..Work::default()
        };
        // Nothing there: keys go nowhere, and not back to the window left.
        work.go_elsewhere(None, None);
        assert!(work.focus.is_none() && work.previous.is_empty() && work.before.is_none());
        work.go_elsewhere(Some(&editor), None);
        assert_eq!(work.focus, Some(AgentFocus::of(&editor)));
    }

    #[test]
    fn the_window_after_a_splash_screen_is_the_applications_next() {
        let address = |s: &str| s.parse::<Address>().unwrap();
        let starting = Starting {
            at: Instant::now(),
            window: address("0x30"),
            pid: 7,
            before: vec![address("0x10"), address("0x20")],
        };
        let started_by = |pid, by| (pid, by) == (9, 7);
        let next = |windows: &[Window]| {
            let next = starting.next(windows.iter(), started_by);
            next.map(|w| w.address)
        };
        // The person's other window of it, and one of another program that opened meanwhile.
        let there = [
            window("0x10", "kitty", 5, 0),
            window("0x20", "Gimp", 6, 1),
            window("0x40", "firefox", 8, 2),
        ];
        assert_eq!(next(&there), None);
        // One the person opened of the same application is theirs.
        let mut theirs = there.to_vec();
        theirs.push(window("0x50", "gimp", 10, 0));
        assert_eq!(next(&theirs), None);
        // Of the same process, or of one it started, whatever they are called.
        for (class, pid) in [("other", 7), ("Gimp", 9)] {
            let mut now = there.to_vec();
            now.push(window("0x50", class, pid, 4));
            assert_eq!(next(&now), Some(address("0x50")), "{class}");
        }
        // Of two, the one that had the focus last.
        let two = [
            window("0x50", "gimp", 7, 4),
            window("0x60", "gimp", 7, 3),
            window("0x30", "gimp", 7, 0),
        ];
        assert_eq!(next(&two), Some(address("0x60")));
    }

    #[test]
    fn back_in_the_window_before_the_one_it_launched_the_agent_has_strayed() {
        let (theirs, splash, save) = (
            window("0x10", "kitty", 5, 0),
            window("0x30", "gimp", 7, 1),
            window("0x40", "gimp", 7, 1),
        );
        let mut work = Work::default();
        // Where it began, and without a launch, it goes by what there is.
        work.comes_to(&theirs);
        assert!(!work.strayed(&theirs));
        work.goes_to(&splash);
        assert!(!work.strayed(&splash) && work.strayed(&theirs));
        // A dialog that opened from it, and back.
        work.comes_to(&save);
        assert!(!work.strayed(&save) && !work.strayed(&splash) && work.strayed(&theirs));
        // Another window that got its address.
        let mut other = splash.clone();
        other.stable_id = "2".into();
        assert!(work.strayed(&other));
        // Once it has looked at where it is, it may go on there.
        work.comes_to(&theirs);
        assert!(!work.strayed(&theirs));
        work.goes_to(&splash);
        work.go_elsewhere(Some(&theirs), None);
        assert!(!work.strayed(&theirs));
    }

    #[test]
    fn a_dialog_is_left_until_it_is_closed() {
        let editor = window("0x10", "featherpad", 7, 1);
        let mut save = window("0x20", "featherpad", 7, 0);
        save.floating = true;
        let mut ask = window("0x30", "featherpad", 7, 0);
        ask.floating = true;
        let mut work = Work::default();
        let left = |work: &Work, windows: &[&Window]| {
            let windows: Vec<Window> = windows.iter().map(|w| (*w).clone()).collect();
            work.dialog(&windows).map(|w| w.address)
        };
        // One that was there, or another window of the application, isn't one.
        work.opened(&editor);
        assert_eq!(left(&work, &[&editor, &save]), None);
        work.opened(&save);
        work.opened(&ask);
        assert_eq!(left(&work, &[&editor, &save, &ask]), Some(ask.address));
        assert_eq!(left(&work, &[&editor, &save]), Some(save.address));
        assert_eq!(left(&work, &[&editor]), None);
    }

    #[test]
    fn a_place_is_meant_as_it_was_when_the_agent_looked() {
        let screen = [monitor(0, 1, true)];
        let tile = |address: &str, x: i32, width: i32, history: i64| {
            let mut window = window(address, address, 1, history);
            window.stable_id = address.into();
            (window.at, window.size) = ([x, 40], [width, 1000]);
            window
        };
        let (editor, browser) = (tile("0x10", 10, 900, 0), tile("0x20", 922, 900, 1));
        let looked = looked_at(Some(editor.address), &[editor.clone(), browser.clone()]);
        let moved = |windows: &[Window], x: i32| {
            let agent = windows.iter().find(|w| w.address == editor.address);
            let at = Point { x, y: 500 };
            looked.moved(windows, &screen, agent, at).map(|w| w.class)
        };
        assert_eq!(moved(&[editor.clone(), browser.clone()], 800), None);

        // The person drags the gap between them to the left. What was at the right of the editor is the
        // browser's now, and the rest of both may be laid out anew.
        let narrow = [tile("0x10", 10, 600, 0), tile("0x20", 622, 1200, 1)];
        assert_eq!(moved(&narrow, 800).as_deref(), Some("0x20"));
        assert_eq!(moved(&narrow, 100).as_deref(), Some("0x10"));

        // They change places.
        let swapped = [tile("0x10", 922, 900, 0), tile("0x20", 10, 900, 1)];
        assert_eq!(moved(&swapped, 100).as_deref(), Some("0x20"));

        // One closes, and the click would be for what it lay over.
        let mut dialog = tile("0x30", 200, 300, 2);
        dialog.floating = true;
        let over = looked_at(None, &[editor.clone(), dialog.clone()]);
        let at = Point { x: 300, y: 500 };
        let gone = |windows: &[Window]| over.moved(windows, &screen, None, at).map(|w| w.class);
        assert_eq!(gone(&[editor.clone(), dialog.clone()]), None);
        assert_eq!(gone(std::slice::from_ref(&editor)).as_deref(), Some("0x30"));
        // Or is dragged away, or to another workspace.
        dialog.at[0] = 1400;
        assert_eq!(
            gone(&[editor.clone(), dialog.clone()]).as_deref(),
            Some("0x30")
        );
        dialog.at[0] = 200;
        dialog.workspace.id = 2;
        assert_eq!(
            gone(&[editor.clone(), dialog.clone()]).as_deref(),
            Some("0x30")
        );

        // Another one elsewhere on the screen changes nothing.
        let mut beside = browser.clone();
        beside.size[1] = 500;
        assert_eq!(moved(&[editor.clone(), beside], 100), None);

        // While the agent's window isn't shown, places are its own, whatever is on the screen there.
        let away = |size| {
            let mut window = tile("0x10", 10, size, 0);
            window.workspace.id = 2;
            window
        };
        let looked = looked_at(Some(editor.address), &[away(900)]);
        let hidden = |window: Window| {
            let windows = [window.clone(), tile("0x20", 10, 1800, 1)];
            let moved = looked.moved(&windows, &screen, Some(&window), at);
            moved.map(|w| w.class)
        };
        assert_eq!(hidden(away(900)), None);
        assert_eq!(hidden(away(600)).as_deref(), Some("0x10"));
    }

    /// The map moves a window without the person, whatever is on the screen meanwhile. Behind it the agent sees
    /// its window alone, so what lies over that one says nothing of a place in it.
    #[test]
    fn a_place_is_another_once_its_window_was_moved_on_the_map() {
        let screen = || vec![monitor(0, 1, true)];
        let map = Layer {
            monitor: screen()[0].name.clone(),
            level: 3,
            at: [0, 0],
            size: [1920, 1080],
            namespace: OVERVIEW.into(),
            pid: -1,
        };
        let covered = beneath_overview(screen(), std::slice::from_ref(&map), |_| true);
        let place = |address: &str, workspace: i64, x: i32, history: i64| {
            let mut window = window(address, address, 1, history);
            window.stable_id = address.into();
            window.workspace.id = workspace;
            (window.at, window.size) = ([x, 40], [900, 1000]);
            window
        };
        let form = place("0x10", 1, 10, 0);
        let mut over = place("0x20", 1, 10, 1);
        over.floating = true;
        let looked = looked_at(Some(form.address), &[form.clone(), over.clone()]);
        let at = Point { x: 300, y: 500 };
        let moved = |form: &Window, monitors: &[Monitor]| {
            let windows = [form.clone(), over.clone()];
            let moved = looked.moved(&windows, monitors, Some(form), at);
            moved.map(|w| w.address)
        };
        // Opened and closed again, the map changes nothing.
        assert_eq!(moved(&form, &covered), None);
        assert_eq!(moved(&form, &screen()), None);
        // Taken to another workspace, at the same place there.
        let away = place("0x10", 2, 10, 0);
        for monitors in [&covered, &screen()] {
            assert_eq!(moved(&away, monitors), Some(form.address));
        }
        // On its own workspace the others made room for one that came.
        assert_eq!(
            moved(&place("0x10", 1, 922, 0), &covered),
            Some(form.address)
        );
    }

    #[test]
    fn a_window_that_changed_while_the_person_was_waited_for_isnt_pressed_in() {
        let editor = window("0x10", "editor", 1, 0);
        let there = |window: &Window| vec![Some(window.clone())];
        let other = |before: &[Option<Window>], now: &[Option<Window>]| {
            other_place(before, now).map(|w| w.class.clone())
        };
        let mut focused = editor.clone();
        focused.focus_history_id = 3;
        assert_eq!(other(&there(&editor), &there(&focused)), None);
        let mut wider = editor.clone();
        wider.size[0] += 40;
        assert!(other(&there(&editor), &there(&wider)).is_some());
        let mut moved = editor.clone();
        moved.at[1] += 40;
        assert!(other(&there(&editor), &there(&moved)).is_some());
        // Another is there, or none, or one where none was.
        let browser = window("0x20", "browser", 1, 0);
        assert!(other(&there(&editor), &there(&browser)).is_some());
        assert_eq!(other(&there(&editor), &[None]).as_deref(), Some("editor"));
        assert_eq!(other(&[None], &there(&browser)).as_deref(), Some("browser"));
        assert_eq!(other(&[None], &[None]), None);
        // The end of a drag counts as well as where it begins.
        let ends = |end: &Window| vec![Some(editor.clone()), Some(end.clone())];
        let mut small = browser.clone();
        small.size[1] -= 100;
        assert!(other(&ends(&browser), &ends(&small)).is_some());
    }

    #[test]
    fn only_a_window_that_was_looked_at_is_closed() {
        let seen = |address: &str, id: &str| {
            let mut window = window(address, "featherpad", 7, 0);
            window.stable_id = id.into();
            window
        };
        let (editor, firefox) = (seen("0x10", "1"), seen("0x20", "2"));
        let mut work = Work {
            focus: Some(AgentFocus::of(&editor)),
            looked: looked_at(Some(editor.address), &[editor.clone(), firefox.clone()]),
            ..Work::default()
        };
        assert!(work.looked.at(editor.address) && work.looked.has(&editor));
        // The other in the list may be closed by its number, but isn't what alt+f4 is for: the agent is
        // in it only because its own is gone.
        assert!(work.looked.has(&firefox) && !work.looked.at(firefox.address));
        // The address given to a new window.
        assert!(!work.looked.has(&seen("0x20", "3")));
        // ctrl+s opened a dialog, and that another: alt+f4 is for the one it is in now.
        let mut save = seen("0x30", "4");
        let mut replace = seen("0x40", "5");
        (save.floating, replace.floating) = (true, true);
        for dialog in [&save, &replace] {
            work.opened(dialog);
            work.focus = Some(AgentFocus::of(dialog));
            assert!(work.looked.at(dialog.address) && work.looked.has(dialog));
        }
        // One it looked at, which closed: the editor before it wasn't looked at since.
        work.looked = looked_at(Some(save.address), &[editor.clone(), save.clone()]);
        assert!(!work.looked.at(editor.address));
        // Told to go to the editor, it means that one, and no dialog of before.
        work.looked.dialogs.push(replace.address);
        assert!(!work.looked.mistakes(&editor));
        work.looked.chose(&editor);
        assert!(work.looked.at(editor.address) && work.looked.has(&editor));
        assert!(!work.looked.at(save.address) && !work.looked.at(replace.address));
        // The same for one the user named, which it wasn't told of; not for another that has the address
        // of one it was.
        let named = seen("0x60", "7");
        assert!(!work.looked.mistakes(&named) && work.looked.mistakes(&seen("0x10", "8")));
        work.looked.chose(&named);
        assert!(work.looked.at(named.address) && work.looked.has(&named));
        work.looked = looked_at(Some(save.address), &[editor.clone(), save.clone()]);
        // What opens in a window it isn't known to be in isn't one either, nor is a window of its own.
        work.focus = Some(AgentFocus::of(&firefox));
        work.opened(&replace);
        assert!(!work.looked.at(replace.address));
        work.focus = Some(AgentFocus::of(&save));
        work.opened(&seen("0x50", "6"));
        assert!(!work.looked.at("0x50".parse().unwrap()));
    }

    #[test]
    fn the_first_close_is_for_the_window_it_was_asked_in() {
        let seen = |address: &str, id: &str| {
            let mut window = window(address, "featherpad", 7, 0);
            window.stable_id = id.into();
            window
        };
        let (editor, other) = (seen("0x10", "1"), seen("0x20", "2"));
        // It began in the other, as the user had gone there while it waited.
        let work = || Work {
            focus: Some(AgentFocus::of(&other)),
            asked_in: Some((editor.address, editor.stable_id.clone())),
            ..Work::default()
        };
        let mut asked = work();
        let both = [other.clone(), editor.clone()];
        assert_eq!(asked.meant_first(&both), Some(editor.address));
        assert!(asked.looked.has(&editor) && !asked.looked.has(&other));
        // Gone, or its address another's: none, and not the one the agent is in.
        for left in [vec![other.clone()], vec![other.clone(), seen("0x10", "3")]] {
            let mut asked = work();
            assert_eq!(asked.meant_first(&left), None);
            assert!(!asked.looked.at(other.address));
        }
        // Asked on an empty workspace.
        assert_eq!(Work::default().meant_first(&both), None);
    }

    #[test]
    fn a_window_that_opened_apart_is_told_once() {
        let address = |s: &str| s.parse::<Address>().unwrap();
        let files = window("0x10", "org.gnome.Nautilus", 7, 0);
        let mut work = Work {
            focus: Some(AgentFocus::of(&files)),
            ..Work::default()
        };
        work.opened_apart(&[address("0x20")]);
        assert_eq!(std::mem::take(&mut work.apart), [address("0x20")]);
        // Still there after the next action, with another.
        work.opened_apart(&[address("0x20"), address("0x30")]);
        assert_eq!(std::mem::take(&mut work.apart), [address("0x30")]);
        // One the agent went to, there now or before.
        work.focus = Some(AgentFocus::of(&window("0x40", "imv", 8, 0)));
        work.previous.push(AgentFocus::of(&files));
        work.opened_apart(&[address("0x40"), files.address]);
        assert!(work.apart.is_empty());
    }

    #[test]
    fn a_window_is_found_among_the_capturable_by_its_stable_id() {
        let toplevel = |identifier: &str| Toplevel {
            identifier: identifier.into(),
            app_id: "firefox".into(),
            title: "Sign in".into(),
        };
        // Two that look the same to everybody else.
        let listed = [toplevel("18000009"), toplevel("1800000a")];
        let mut page = window("0x55e39a628d20", "firefox", 7, 0);
        page.stable_id = "1800000a".into();
        assert_eq!(identifier_for(&page, &listed).as_deref(), Some("1800000a"));
        page.stable_id = "1800000b".into();
        assert_eq!(identifier_for(&page, &listed), None);
        // Not told by this compositor: no guess.
        page.stable_id = String::new();
        assert_eq!(identifier_for(&page, &listed), None);
    }

    #[test]
    fn a_window_is_shown_on_its_monitors_workspace() {
        let monitor: Monitor = serde_json::from_value(json!({
            "id": 0, "name": "Virtual-1", "description": "", "width": 1920, "height": 1080,
            "refreshRate": 60.0, "x": 0, "y": 0, "scale": 1.0, "transform": 0, "focused": true,
            "disabled": false, "activeWorkspace": { "id": 1, "name": "1" },
            "specialWorkspace": { "id": 0, "name": "" },
        }))
        .unwrap();
        let mut editor = window("0x10", "featherpad", 7, 0);
        assert!(shown(&editor, std::slice::from_ref(&monitor)));
        editor.workspace.id = 9;
        assert!(!shown(&editor, std::slice::from_ref(&monitor)));
        // Hyprland gives special ones no number: a hidden window isn't on another that shows.
        let named = |name: &str| WorkspaceRef {
            id: 0,
            name: name.into(),
        };
        editor.workspace = named("special:hidden-1-18000004");
        let mut magic = monitor;
        magic.special_workspace = named("special:magic");
        assert!(!shown(&editor, std::slice::from_ref(&magic)));
        editor.workspace = named("special:magic");
        assert!(shown(&editor, std::slice::from_ref(&magic)));
    }

    /// So the agent sees its window alone meanwhile, and no click of its lands on the map.
    #[test]
    fn no_window_is_shown_beneath_the_map_of_all_workspaces() {
        let monitor = |name: &str, workspace: i64| -> Monitor {
            serde_json::from_value(json!({
                "id": workspace, "name": name, "description": "", "width": 1920, "height": 1080,
                "refreshRate": 60.0, "x": 0, "y": 0, "scale": 1.0, "transform": 0, "focused": true,
                "disabled": false, "activeWorkspace": { "id": workspace, "name": "" },
                "specialWorkspace": { "id": 0, "name": "" },
            }))
            .unwrap()
        };
        let layer = |namespace: &str| Layer {
            monitor: "DP-1".into(),
            level: 3,
            at: [0, 0],
            size: [1920, 1080],
            namespace: namespace.into(),
            pid: -1,
        };
        let here = window("0x10", "featherpad", 7, 0);
        let mut other = window("0x20", "kitty", 9, 1);
        other.workspace.id = 2;
        // Hyprland leaves out the number of a named one.
        let mut named = window("0x30", "imv", 11, 2);
        named.workspace.id = 0;
        let screens = || vec![monitor("DP-1", here.workspace.id), monitor("DP-2", 2)];
        let map = [layer("skyarch-bar"), layer(OVERVIEW)];
        let under = beneath_overview(screens(), &map, |_| true);
        assert!(!shown(&here, &under) && !shown(&named, &under));
        assert!(shown(&other, &under), "the other screen has no map");
        assert!(shown(
            &here,
            &beneath_overview(screens(), &map[..1], |_| true)
        ));
        // Another program can't hide the agent's window from it.
        assert!(shown(&here, &beneath_overview(screens(), &map, |_| false)));
        // The frozen screen is as the map is, but not the preview of what was taken.
        let frozen = [layer(skyarch_hypr::SCREENSHOT)];
        assert!(!shown(
            &here,
            &beneath_overview(screens(), &frozen, |_| true)
        ));
        let preview = [layer("skyarch-screenshot-preview")];
        assert!(shown(
            &here,
            &beneath_overview(screens(), &preview, |_| true)
        ));
    }

    #[test]
    fn a_request_is_told_to_be_in_a_window_once_it_did_something_there() {
        let editor = window("0x10", "featherpad", 7, 0);
        let mut work = Work {
            focus: Some(AgentFocus::of(&editor)),
            ..Work::default()
        };
        let on = Some(editor.workspace.id);
        assert_eq!(work.whereabouts(), (None, on));
        work.claimed.push((editor.address, "featherpad".into()));
        assert_eq!(work.whereabouts(), (Some(editor.address), on));
        work.go_elsewhere(None, Some(4));
        assert_eq!(work.whereabouts(), (None, Some(4)));
    }

    #[test]
    fn the_window_an_action_opened() {
        let address = |s: &str| s.parse::<Address>().unwrap();
        let editor = window("0x10", "featherpad", 7, 1);
        let terminal = window("0x20", "kitty", 9, 2);
        let before = [address("0x10"), address("0x20")];
        let (started, portal) = (|pid| pid == 13, |pid| pid == 11);
        // Nothing new: the agent stays where it is.
        assert_eq!(
            opened(
                &before,
                &[editor.clone(), terminal.clone()],
                Some(&editor),
                started,
                portal
            ),
            None
        );
        // ctrl+s opened the editor's save dialog, which has the focus.
        let dialog = window("0x30", "featherpad", 7, 0);
        let now = [editor.clone(), terminal.clone(), dialog];
        assert_eq!(
            opened(&before, &now, Some(&editor), started, portal),
            Some(address("0x30"))
        );
        // The user is elsewhere: the dialog didn't get the focus, but it is the editor's.
        let unfocused = window("0x30", "featherpad", 7, 3);
        let now = [editor.clone(), terminal.clone(), unfocused];
        assert_eq!(
            opened(&before, &now, Some(&editor), started, portal),
            Some(address("0x30"))
        );
        // A portal's file chooser is another program's, and has the focus.
        let chooser = window("0x40", "xdg-desktop-portal-gtk", 11, 0);
        let now = [editor.clone(), terminal.clone(), chooser];
        assert_eq!(
            opened(&before, &now, Some(&editor), started, portal),
            Some(address("0x40"))
        );
        // Another program's window the user opened elsewhere, without the focus: not the agent's.
        let other = window("0x50", "firefox", 12, 4);
        let now = [editor.clone(), terminal.clone(), other];
        assert_eq!(opened(&before, &now, Some(&editor), started, portal), None);
        // What the application started to open a file with, focused or not.
        let viewer = window("0x60", "imv", 13, 5);
        let now = [editor.clone(), terminal.clone(), viewer];
        assert_eq!(
            opened(&before, &now, Some(&editor), started, portal),
            Some(address("0x60"))
        );
        // Nor with the focus, as the user just opened it.
        let other = window("0x50", "firefox", 12, 0);
        let now = [editor.clone(), terminal, other];
        assert_eq!(opened(&before, &now, Some(&editor), started, portal), None);
        // In no window, the agent opened none.
        assert_eq!(opened(&before, &now, None, started, portal), None);
    }

    #[test]
    fn the_window_an_action_opened_behind() {
        let address = |s: &str| s.parse::<Address>().unwrap();
        let behind = |at: &str, pid, of: &str| {
            let mut window = window(at, "dialog", pid, -1);
            window.opened_behind = Some(address(of));
            window
        };
        let editor = window("0x10", "featherpad", 7, 1);
        let before = [address("0x10")];
        let (started, portal) = (|_| false, |_| false);
        // A portal's file chooser, without the focus.
        let chooser = behind("0x40", 11, "0x10");
        let now = [editor.clone(), chooser];
        let found = opened(&before, &now, Some(&editor), started, portal);
        assert_eq!(found, Some(address("0x40")));
        // One that the user opened in the application at the same time has the focus.
        let theirs = window("0x60", "featherpad", 7, 0);
        let now = [editor.clone(), theirs, behind("0x50", 7, "0x10")];
        let found = opened(&before, &now, Some(&editor), started, portal);
        assert_eq!(found, Some(address("0x50")));
        // The question that a dialog asks is over that, and the agent stays there.
        let (dialog, asks) = (behind("0x50", 7, "0x10"), behind("0x70", 7, "0x50"));
        let now = [editor.clone(), dialog.clone(), asks.clone()];
        for agent in [&dialog, &asks] {
            let found = opened(&before, &now, Some(agent), started, portal);
            assert_eq!(found, Some(address("0x70")));
        }
        // One of another window that is worked in isn't the agent's of this request.
        let now = [editor.clone(), behind("0x40", 11, "0x90")];
        assert_eq!(opened(&before, &now, Some(&editor), started, portal), None);
    }

    #[test]
    fn the_windows_of_other_workspaces_are_listed_after_those_here() {
        let on = |address: &str, id: i64, name: &str, focus: i64| {
            let mut window = window(address, "kitty", 7, focus);
            window.workspace = WorkspaceRef {
                id,
                name: name.into(),
            };
            window
        };
        let here = WorkspaceRef {
            id: 1,
            name: "1".into(),
        };
        let mut unmapped = on("0x80", 1, "1", 9);
        unmapped.mapped = false;
        let windows = vec![
            on("0x10", -99, "special:magic", 3),
            on("0x70", 0, "special:hidden-1-9", 6),
            on("0x20", 5, "5", 1),
            on("0x30", 1, "1", 0),
            on("0x40", 2, "mail", 2),
            on("0x50", 2, "2", 4),
            on("0x60", 1, "1", 5),
            unmapped,
        ];
        let own = |w: &Window| w.address == Address(0x50);
        let addresses =
            |windows: &[Window]| -> Vec<u64> { windows.iter().map(|w| w.address.0).collect() };
        let (seen, elsewhere) = listed(windows, &here, own);
        assert_eq!(addresses(&seen), [0x30, 0x60]);
        assert_eq!(addresses(&elsewhere), [0x40, 0x20, 0x70, 0x10]);
        let said: Vec<String> = elsewhere
            .iter()
            .map(|w| workspace_said(&w.workspace))
            .collect();
        assert_eq!(
            said,
            [
                "workspace 2 \"mail\"",
                "workspace 5",
                "workspace 1 (hidden)",
                "special workspace \"magic\""
            ]
        );
        // Of many, those the user was in last.
        let many: Vec<Window> = (0..30)
            .map(|i: i64| on(&format!("{:#x}", 0x100 + i), 2 + i, "", 29 - i))
            .collect();
        let (_, elsewhere) = listed(many, &here, |_| false);
        assert_eq!(elsewhere.len(), MAX_ELSEWHERE);
        assert_eq!(elsewhere[0].address, Address(0x10a));
    }

    #[test]
    fn a_window_elsewhere_can_be_gone_to_but_not_closed_unseen() {
        let identified = |address: &str, id: &str| {
            let mut window = window(address, "kitty", 7, 1);
            window.stable_id = id.into();
            window
        };
        let (here, there) = (identified("0x10", "1"), identified("0x20", "2"));
        let mut looked = looked_at(Some(here.address), std::slice::from_ref(&here));
        looked.elsewhere.push(identity(&there));
        assert_eq!(looked.keeps(&here), None);
        assert_eq!(looked.keeps(&there), Some(NOT_SEEN));
        assert!(!looked.mistakes(&here) && !looked.mistakes(&there));
        // Hyprland gave the address to another one since.
        let another = identified("0x20", "3");
        assert!(looked.mistakes(&another));
        assert_eq!(looked.keeps(&another), Some(ANOTHER));
        // Once gone to by a switch it is as good as looked at.
        looked.chose(&there);
        assert_eq!(looked.keeps(&there), None);
    }

    #[test]
    fn hyprland_is_told_which_window_is_worked_in() {
        let worked = |address: &str, request| WorkedIn {
            window: window(address, "featherpad", 7, 1).address,
            request,
            time: WORKED_IN,
            process_time: PROCESS_WORKED_IN,
        };
        let pid = std::process::id();
        assert_eq!(
            worked("0x10", 3).told(),
            format!(
                "hl.dsp.open_behind({{ seconds = 600, process_seconds = 30, window = \"address:0x10\", by = 3, \
                 pid = {pid} }})"
            )
        );
        assert_eq!(
            opens_in_front(3),
            "hl.dsp.open_behind({ seconds = 0, by = 3 })"
        );

        // The one this request worked in last comes last, wherever another did, and whatever Hyprland's order.
        let mut windows = ["0x10", "0x20", "0x30", "0x40"].map(|a| window(a, "featherpad", 7, 1));
        let worked_in = [worked("0x30", 3), worked("0x10", 3), worked("0x20", 4)];
        last_worked_in_last(&mut windows, &worked_in, Some(3));
        let order = windows.map(|w| w.address.to_string());
        assert_eq!(order, ["0x20", "0x40", "0x30", "0x10"]);
    }

    #[test]
    fn a_window_takes_the_focus_only_outside_a_request() {
        let mut editor = window("0x10", "featherpad", 7, 0);
        editor.workspace = WorkspaceRef {
            id: 9,
            name: "9".into(),
        };
        // `skyarch launch`, as a person would: the window takes the focus.
        assert_eq!(
            Placement::new(false, Some(&editor), None),
            Placement::Focused
        );
        // During a request: beside the agent's window, without the focus.
        assert_eq!(
            Placement::new(true, Some(&editor), None),
            Placement::Unfocused {
                workspace: Some("9".into())
            }
        );
        // No window yet: where Hyprland opens new windows, the user's workspace.
        assert_eq!(
            Placement::new(true, None, None),
            Placement::Unfocused { workspace: None }
        );
        // On an empty workspace it went to alone, there, until it has a window.
        let at = |agent, place| Placement::new(true, agent, Some(place)).rules();
        assert_eq!(
            at(None, 4).as_deref(),
            Some(r#"{ no_initial_focus = true, workspace = "4 silent" }"#)
        );
        assert_eq!(
            at(Some(&editor), 4).as_deref(),
            Some(r#"{ no_initial_focus = true, workspace = "9 silent" }"#)
        );
    }

    #[test]
    fn the_view_moves_to_a_workspace_only_for_a_request_that_asks_to_go_there() {
        let form = "In the window Tester form on workspace 7, put Lake trip into Title";
        let shows = |goal, number| shows_workspace(goal, number, 5);
        assert_eq!(shows(Some(form), 7), None);
        let there = Some("hl.dsp.focus({ workspace = 7 })".to_owned());
        assert_eq!(shows(Some("switch to workspace 7"), 7), there);
        assert_eq!(shows(Some("show me the form on workspace 7"), 7), there);
        // Confirmed by the person, or done by them.
        assert_eq!(shows(Some("go to the next workspace"), 7), there);
        assert_eq!(shows(None, 7), there);
        // They are there.
        assert_eq!(shows(Some("switch to workspace 5"), 5), None);

        // Alone the agent goes to the window there that had the focus last.
        let on = |address, id: i64, last| {
            let mut window = window(address, "featherpad", 7, last);
            window.workspace.id = id;
            window
        };
        let mut windows = [on("0x10", 5, 0), on("0x20", 7, 2), on("0x30", 7, 1)];
        let last = |windows: &[Window]| last_on(windows, 7).map(|w| w.address.to_string());
        assert_eq!(last(&windows).as_deref(), Some("0x30"));
        windows[2].hidden = true;
        assert_eq!(last(&windows).as_deref(), Some("0x20"));
        assert_eq!(last(&windows[..1]), None);
    }

    #[test]
    fn what_the_user_wrote_last_is_what_they_asked_for() {
        let mut work = Work {
            goal: "go to workspace 4 and open the notes".into(),
            ..Work::default()
        };
        let shows = |work: &Work| shows_workspace(Some(work.about_workspace(4)), 4, 5).is_some();
        assert!(shows(&work));
        // It says nothing of workspaces: the request does.
        work.heard.push("in dark, please".into());
        assert!(shows(&work));
        assert_eq!(work.last_said(), "in dark, please");
        // Where it does, it goes before the request, both ways.
        work.heard.push("the notes on workspace 4 are fine".into());
        assert!(!shows(&work));
        work.heard.push("switch to workspace 4".into());
        assert!(shows(&work));
    }

    #[test]
    fn workspaces_as_the_rule_names_them() {
        let rule = |id: i64, name: &str| {
            workspace_rule(&WorkspaceRef {
                id,
                name: name.into(),
            })
        };
        assert_eq!(rule(3, "3").as_deref(), Some("3"));
        // A numbered workspace a rule gave a name is still found by its number.
        assert_eq!(rule(3, "web").as_deref(), Some("3"));
        // Hyprland 0.57 gives no ID for special and named workspaces; older ones a negative one.
        assert_eq!(rule(0, "special:magic").as_deref(), Some("special:magic"));
        assert_eq!(rule(-98, "special:magic").as_deref(), Some("special:magic"));
        assert_eq!(rule(0, "special:hidden-3-1a").as_deref(), Some("3"));
        assert_eq!(rule(0, "mail").as_deref(), Some("name:mail"));
        assert_eq!(
            rule(-1337, "specialist").as_deref(),
            Some("name:specialist")
        );
        assert_eq!(rule(0, ""), None);
    }

    #[test]
    fn the_command_runs_with_the_rules_of_its_placement() {
        assert_eq!(
            exec_expression("firefox https://example.com", &Placement::Focused),
            r#"hl.dsp.exec_cmd("firefox https://example.com")"#
        );
        assert_eq!(
            exec_expression("kitty", &Placement::Unfocused { workspace: None }),
            r#"hl.dsp.exec_cmd("kitty", { no_initial_focus = true })"#
        );
        assert_eq!(
            exec_expression(
                "kitty",
                &Placement::Unfocused {
                    workspace: Some("9".into())
                }
            ),
            r#"hl.dsp.exec_cmd("kitty", { no_initial_focus = true, workspace = "9 silent" })"#
        );
        // A workspace's name can't end the string and run Lua.
        let named = Placement::Unfocused {
            workspace: Some("name:a\") }; hl.dsp.exit(); --".into()),
        };
        assert_eq!(
            exec_expression("kitty", &named),
            r#"hl.dsp.exec_cmd("kitty", { no_initial_focus = true, workspace = "name:a\") }; hl.dsp.exit(); -- silent" })"#
        );
    }

    /// A Hyprland with the `windows`, that tells the `events` once it was told to start something: each after so many
    /// milliseconds.
    fn starting(windows: &[Window], events: &[(u64, &str)]) -> (tempfile::TempDir, Instance) {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;
        let dir = tempfile::tempdir().unwrap();
        let hyprland = Instance::at(dir.path().to_owned());
        let asked = UnixListener::bind(hyprland.request_socket()).unwrap();
        let follows = UnixListener::bind(hyprland.event_socket()).unwrap();
        // As Hyprland tells of them: what one doesn't have is left out.
        let mut windows = json!(windows);
        for window in windows.as_array_mut().unwrap() {
            window.as_object_mut().unwrap().retain(|_, v| !v.is_null());
        }
        let windows = windows.to_string();
        let events: Vec<(u64, String)> = events
            .iter()
            .map(|(after, event)| (*after, format!("{event}\n")))
            .collect();
        std::thread::spawn(move || {
            let (mut follower, _) = follows.accept().unwrap();
            for stream in asked.incoming() {
                let mut stream = stream.unwrap();
                let mut request = [0; 4096];
                let length = stream.read(&mut request).unwrap();
                let request = String::from_utf8_lossy(&request[..length]).into_owned();
                let reply = if request.contains("clients") {
                    windows.as_str()
                } else {
                    "ok"
                };
                stream.write_all(reply.as_bytes()).unwrap();
                drop(stream);
                if request.contains("exec_cmd") {
                    for (after, event) in &events {
                        std::thread::sleep(Duration::from_millis(*after));
                        // Nobody may listen any more.
                        let _ = follower.write_all(event.as_bytes());
                    }
                }
            }
        });
        (dir, hyprland)
    }

    fn settings_app() -> App {
        let entry = include_str!("../../../config/applications/ai.skyarch.Settings.desktop");
        let path = Path::new("ai.skyarch.Settings.desktop");
        skyarch_apps::parse("ai.skyarch.Settings.desktop", path, entry).unwrap()
    }

    fn started(
        app: &App,
        hyprland: &Instance,
        had: &[&str],
        timeout: Duration,
    ) -> Result<Arrived, Error> {
        let there = There {
            windows: had.iter().map(|a| a.parse().unwrap()).collect(),
            one: app.one_window,
        };
        let placement = Placement::Unfocused { workspace: None };
        start(hyprland, app, &app.exec, &there, &placement, timeout)
    }

    #[test]
    fn an_app_that_runs_already_is_not_waited_for() {
        let settings = settings_app();
        assert!(settings.one_window);
        let many = App {
            one_window: false,
            ..settings.clone()
        };
        let had = [window("0x10", own::SETTINGS_CLASS, 5, 0)];
        let long = Duration::from_secs(30);
        let answered = |app: &App, events: &[(u64, &str)]| {
            let (_dir, hyprland) = starting(&had, events);
            let began = Instant::now();
            let arrived = started(app, &hyprland, &["0x10"], long).unwrap();
            let Arrived::Answered(by) = arrived else {
                panic!("a new window: {arrived:?}")
            };
            (by.map(|a| a.to_string()), began.elapsed())
        };
        // It says that it has one window: that comes up, shows another page, or says nothing as it is in front.
        let its = Some("0x10".to_owned());
        for event in ["urgent>>10", "windowtitlev2>>10,Settings: Agents"] {
            let (by, took) = answered(&settings, &[(30, event)]);
            assert!(by == its && took < COMES_UP, "{event}: {took:?}");
        }
        let (by, took) = answered(&settings, &[(30, "urgent>>20")]);
        assert!(by.is_none() && took < 2 * COMES_UP, "{took:?}");
        // It doesn't, and asks for the focus. A title alone may change at any time.
        let (by, took) = answered(&many, &[(30, "windowtitlev2>>10,x"), (30, "urgent>>10")]);
        assert!(by == its && took < 2 * ANSWERED, "{took:?}");

        // Another window comes all the same.
        let two = [had[0].clone(), window("0x20", own::SETTINGS_CLASS, 5, 1)];
        let opens = "openwindow>>20,1,ai.skyarch.Settings,Settings";
        let (_dir, hyprland) = starting(&two, &[(30, "urgent>>10"), (100, opens)]);
        let arrived = started(&many, &hyprland, &["0x10"], long).unwrap();
        assert!(matches!(arrived, Arrived::Opened(w) if w.address == Address(0x20)));
    }

    /// The person stops the request, whichever way: all of them set the same mark. Or the developer agent whose call it is
    /// gives it up.
    #[test]
    fn a_stop_ends_the_wait_for_a_window_that_never_comes() {
        let settings = settings_app();
        for (had, by_harness) in [(&[][..], false), (&["0x10"][..], false), (&[][..], true)] {
            let chats = Arc::new(Chats::default());
            chats.begin(7, None, (1, "1"), "open the settings");
            let gave_up = Arc::new(AtomicBool::new(false));
            let (_dir, hyprland) = starting(&[], &[]);
            stops::serves(Some((chats.clone(), 7)));
            stops::carries_out(&gave_up);
            let (failed, after) = std::thread::scope(|scope| {
                let stopping = scope.spawn(|| {
                    std::thread::sleep(Duration::from_millis(200));
                    let at = Instant::now();
                    match by_harness {
                        true => gave_up.store(true, Ordering::SeqCst),
                        // Four times, as one does who sees nothing happen.
                        false => (0..4).for_each(|_| assert!(chats.stop(7))),
                    }
                    at
                });
                let failed = started(&settings, &hyprland, had, LAUNCH_TIMEOUT).unwrap_err();
                let ended = Instant::now();
                (Stopped::from(failed), ended - stopping.join().unwrap())
            });
            stops::serves(None);
            assert!(after < Duration::from_millis(300), "{after:?}");
            assert_eq!(
                failed.state == crate::chats::State::Stopped,
                !by_harness,
                "{failed:?}"
            );
            assert!(!failed.changed, "the model isn't to go on: {failed:?}");
        }
    }

    #[test]
    fn the_settings_at_a_page_of_the_persons_are_told_of() {
        let mut settings = window("0x10", own::SETTINGS_CLASS, 5, 0);
        settings.title = "Settings".into();
        let here = settings.workspace.clone();
        let told = |w: &Window| settings_told(std::slice::from_ref(w), Some(&here));
        assert_eq!(told(&settings), None);
        settings.title = "Settings: Agents".into();
        let said = told(&settings).unwrap();
        assert!(
            said.contains("open already, on this workspace, at its page Agents"),
            "{said}"
        );
        // What a dialog of it is called isn't told.
        settings.title = "Settings: A key for somebody".into();
        settings.workspace.id = 4;
        settings.workspace.name = "4".into();
        let said = told(&settings).unwrap();
        assert!(
            said.contains("on workspace 4, at a page") && !said.contains("somebody"),
            "{said}"
        );
    }

    #[test]
    fn a_started_app_arrives_in_a_new_window_or_one_it_had() {
        let address = |s: &str| s.parse::<Address>().unwrap();
        let classes = vec!["firefox".to_owned(), "org.mozilla.firefox".to_owned()];
        let had = [address("0x10")];
        let opened = |at: &str, class: &str| Event::WindowOpened {
            address: address(at),
            workspace: "1".into(),
            class: class.into(),
            title: String::new(),
        };
        assert_eq!(
            arrival(&opened("0x20", "Firefox"), &classes, &had),
            Some(address("0x20"))
        );
        assert_eq!(arrival(&opened("0x30", "kitty"), &classes, &had), None);
        let titled = |at: &str| Event::WindowTitle {
            address: address(at),
            title: "Example Domain — Mozilla Firefox".into(),
        };
        // The browser showed the link in a window it had.
        assert_eq!(
            arrival(&titled("0x10"), &classes, &had),
            Some(address("0x10"))
        );
        assert_eq!(arrival(&titled("0x40"), &classes, &had), None);
        // Focus is no sign of arrival: a window opened without it.
        let focused = Event::WindowFocused {
            address: Some(address("0x20")),
        };
        assert_eq!(arrival(&focused, &classes, &had), None);
    }

    #[test]
    fn a_launch_that_timed_out_says_how_far_it_got() {
        let timeout = Duration::from_secs(30);
        assert_eq!(
            not_started("kitty", false, false, timeout),
            "not done: kitty was started, but its window didn't open within 30s"
        );
        assert_eq!(
            not_started("firefox", false, true, timeout),
            "not done: firefox was started, but no window of it opened or changed its title within 30s"
        );
        assert_eq!(
            not_started("kitty", true, false, timeout),
            "not done: kitty was started, but its window opened but didn't get focus within 30s"
        );
    }
}
