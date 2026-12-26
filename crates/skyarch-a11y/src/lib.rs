//! The accessibility tree, through AT-SPI over D-Bus.
//!
//! Applications publish their controls (role, name, state, position) on the accessibility bus,
//! which the session bus names (`org.a11y.Bus`). This crate talks to it directly with `zbus`: it
//! turns accessibility on (`org.a11y.Status.IsEnabled`, as every assistive technology does), lists
//! the applications, and walks a tree. It can also act on a control the way a screen reader does:
//! carry out one of its actions (`org.a11y.atspi.Action`: a button's "click", a check box's
//! "toggle") or give it keyboard focus, without the pointer.
//!
//! Positions: on Wayland an application doesn't know where its window is, so screen coordinates
//! from AT-SPI are meaningless. [`Node::extents`] asks for window coordinates, which the caller
//! offsets by the window's position from the compositor.
//!
//! Focus: [`A11y::watch_focus`] follows keyboard focus from the applications' own events, so the
//! focused control is known without walking a tree, in each application and in each of its
//! windows.

use std::collections::HashMap;
use std::fmt;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use zbus::blocking::{Connection, MessageIterator};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Structure, Value};

const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const ACTION: &str = "org.a11y.atspi.Action";
const COMPONENT: &str = "org.a11y.atspi.Component";
const APPLICATION: &str = "org.a11y.atspi.Application";
const COLLECTION: &str = "org.a11y.atspi.Collection";
const DOCUMENT: &str = "org.a11y.atspi.Document";
const TEXT: &str = "org.a11y.atspi.Text";
const EDITABLE_TEXT: &str = "org.a11y.atspi.EditableText";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const OBJECT_EVENTS: &str = "org.a11y.atspi.Event.Object";

/// Where every toolkit publishes its application's root object, whose children are its windows.
const ROOT_PATH: &str = "/org/a11y/atspi/accessible/root";

/// The registry, whose desktop (at [`ROOT_PATH`] too) has the applications' roots as children.
const REGISTRY: &str = "org.a11y.atspi.Registry";

/// The most steps up from a control to its window. A field deep in a web page is a few dozen
/// levels down; more than this is a loop or a tree that isn't worth following.
const FRAME_DEPTH: usize = 100;

/// The longest the focus watch spends finding one control's window. Each step is a call to the
/// application, and one that has stopped answering must not hold up the events of the others.
const FRAME_TIME: Duration = Duration::from_secs(1);

/// The most windows whose focus is remembered; past it, the one focused longest ago is forgotten.
const MAX_FRAMES: usize = 256;

/// `ATSPI_COORD_TYPE_WINDOW`: positions relative to the window, the only ones an application on
/// Wayland knows (it isn't told where its window is on screen).
const COORD_WINDOW: u32 = 1;

/// The path AT-SPI gives for no object (`ATSPI_DBUS_PATH_NULL`): what is at a point where there is
/// nothing, or the parent of a root.
const NULL_PATH: &str = "/org/a11y/atspi/null";

/// How far [`A11y::deepest_at_point`] descends: deeper than any tree seen (Firefox pages reach
/// about 30), and a bound for one that answers in a cycle.
const MAX_POINT_DEPTH: usize = 64;

/// The role of a password field, by name and by number (`ATSPI_ROLE_PASSWORD_TEXT`).
pub const PASSWORD: &str = "password text";
const ROLE_PASSWORD_TEXT: u32 = 40;

/// Toolkits that search all of a window for a role themselves (`Collection.GetMatches`), web pages
/// of other processes included. GTK 3 answers too, but not for a page embedded from another
/// process; GTK 4 and Qt don't.
const SEARCHING: [&str; 2] = ["Gecko", "Chromium"];

/// `ATSPI_Collection_MATCH_ALL`, `ATSPI_Collection_MATCH_ANY` and
/// `ATSPI_Collection_SORT_ORDER_CANONICAL`.
const MATCH_ALL: i32 = 1;
const MATCH_ANY: i32 = 2;
const SORT_CANONICAL: u32 = 1;

/// The most nodes a search gives. A window with more that aren't shown isn't looked through.
const MOST_FOUND: usize = 64;

/// The most containers a node may be in.
const MAX_ABOVE: usize = 100;

/// The longest any call waits for its answer. Every call here goes to an application, and one that
/// hangs (or waits on a compositor that hangs) must not take the caller with it. The slowest answer
/// seen from a working application was 49 ms (a menu item that opens a dialog).
pub const CALL_TIMEOUT: Duration = Duration::from_millis(500);

/// How long an action's answer is simply waited for: longer than a working application takes.
const ANSWERS_WITHIN: Duration = Duration::from_millis(60);
/// How often it is asked then whether something came of the action, and for how long in all.
const LOOK_EVERY: Duration = Duration::from_millis(20);
const LOOK_FOR: Duration = Duration::from_millis(1500);

/// What can go wrong reading the accessibility tree.
#[derive(Debug)]
pub enum Error {
    /// A D-Bus call failed.
    DBus(zbus::Error),
    /// The thread that follows events could not start.
    Thread(std::io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::DBus(e) => write!(f, "accessibility bus: {e}"),
            Error::Thread(e) => write!(f, "accessibility events: {e}"),
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    /// Whether no answer came in time, so that it isn't known what became of the call.
    pub fn timed_out(&self) -> bool {
        matches!(self, Error::DBus(zbus::Error::InputOutput(e))
            if e.kind() == std::io::ErrorKind::TimedOut)
    }
}

impl From<zbus::Error> for Error {
    fn from(e: zbus::Error) -> Error {
        Error::DBus(e)
    }
}

impl From<zbus::zvariant::Error> for Error {
    fn from(e: zbus::zvariant::Error) -> Error {
        Error::DBus(e.into())
    }
}

/// Result type of this crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// An object on the accessibility bus: the application's bus name and the object's path.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Node {
    /// The application's unique bus name.
    pub bus: String,
    /// The object's path.
    pub path: OwnedObjectPath,
}

impl Node {
    /// A node from an application's bus name and an object path.
    pub fn new(bus: &str, path: &str) -> Result<Node> {
        Ok(Node {
            bus: bus.to_owned(),
            path: OwnedObjectPath::try_from(path)?,
        })
    }

    /// The root of the application on `bus`, whose children are its windows. Every toolkit
    /// publishes it at the same path, so it is known without asking the registry.
    pub fn app_root(bus: &str) -> Node {
        Node {
            bus: bus.to_owned(),
            path: OwnedObjectPath::try_from(ROOT_PATH).expect("the root path is an object path"),
        }
    }

    pub fn is_app_root(&self) -> bool {
        self.path.as_str() == ROOT_PATH
    }
}

/// AT-SPI states, as bits (`AtspiStateType` in `atspi-constants.h`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct States(pub u64);

impl States {
    /// The window or control is active.
    pub const ACTIVE: u32 = 1;
    /// A check box, toggle or menu item is checked (on).
    pub const CHECKED: u32 = 4;
    /// It can be expanded, whether it is or not.
    pub const EXPANDABLE: u32 = 9;
    /// A tree item, combo box or menu is expanded (open).
    pub const EXPANDED: u32 = 10;
    /// A toggle button is pressed (on).
    pub const PRESSED: u32 = 20;
    /// A tab, list item or cell is selected.
    pub const SELECTED: u32 = 23;
    /// The text can be edited.
    pub const EDITABLE: u32 = 7;
    /// It can be used. GTK 4 never says so: see [`States::disabled`].
    pub const ENABLED: u32 = 8;
    /// It takes input.
    pub const SENSITIVE: u32 = 24;
    /// Using it opens a menu or another popup.
    pub const HAS_POPUP: u32 = 42;
    /// Its value can be read but not changed.
    pub const READ_ONLY: u32 = 43;
    /// It can take keyboard focus.
    pub const FOCUSABLE: u32 = 11;
    /// It has keyboard focus.
    pub const FOCUSED: u32 = 12;
    /// A text field holds one line.
    pub const SINGLE_LINE: u32 = 26;
    /// A text field holds several lines.
    pub const MULTI_LINE: u32 = 17;
    /// It is on screen (it and its ancestors are visible).
    pub const SHOWING: u32 = 25;
    /// It is set visible (its ancestors may not be).
    pub const VISIBLE: u32 = 30;
    /// It no longer exists.
    pub const DEFUNCT: u32 = 6;

    /// Whether the state `bit` is set.
    pub fn has(self, bit: u32) -> bool {
        self.0 & (1 << bit) != 0
    }

    /// Whether the control can't be used: it says neither that it is enabled nor that it takes
    /// input. GTK 3, Qt, Gecko and Chromium set both or neither; GTK 4 only the second.
    pub fn disabled(self) -> bool {
        !self.has(Self::ENABLED) && !self.has(Self::SENSITIVE)
    }

    fn from_words(words: &[u32]) -> States {
        let low = u64::from(words.first().copied().unwrap_or(0));
        let high = u64::from(words.get(1).copied().unwrap_or(0));
        States(low | high << 32)
    }

    /// The set states that matter to the agent, by name.
    pub fn names(self) -> Vec<&'static str> {
        [
            (Self::ACTIVE, "active"),
            (Self::CHECKED, "checked"),
            (Self::EDITABLE, "editable"),
            (Self::EXPANDED, "expanded"),
            (Self::FOCUSABLE, "focusable"),
            (Self::FOCUSED, "focused"),
            (Self::MULTI_LINE, "multi line"),
            (Self::PRESSED, "pressed"),
            (Self::SELECTED, "selected"),
            (Self::SHOWING, "showing"),
            (Self::SINGLE_LINE, "single line"),
            (Self::VISIBLE, "visible"),
        ]
        .into_iter()
        .filter(|(bit, _)| self.has(*bit))
        .map(|(_, name)| name)
        .collect()
    }
}

/// A rectangle in window coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extents {
    /// Left edge.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width.
    pub width: i32,
    /// Height.
    pub height: i32,
}

impl Extents {
    /// Whether the two share any area. An empty rectangle (a node without a place) overlaps
    /// everything, so that it is never skipped for where it isn't.
    pub fn overlaps(&self, other: &Extents) -> bool {
        if self.width <= 0 || self.height <= 0 {
            return true;
        }
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }
}

/// An application on the accessibility bus.
#[derive(Debug, Clone)]
pub struct App {
    /// Its root object.
    pub root: Node,
    /// Its name, as it gives it.
    pub name: String,
    /// The toolkit that publishes its tree (`GTK`, `Gecko`, `Qt`, `Chromium`, ...).
    pub toolkit: String,
    /// Its process, from the bus.
    pub pid: Option<u32>,
}

/// The application among `apps` that draws the windows of process `pid`.
///
/// Usually that process is on the bus itself. A sandboxed application (Flatpak) reaches the bus
/// through a proxy, so the bus gives the proxy's process instead. Both run in the sandbox's own
/// systemd unit, an `app-*.scope` that holds one application instance, so the application that
/// shares that unit is taken, if exactly one does. Processes in any other cgroup are not matched
/// this way: a session scope holds everything the compositor started.
pub fn owner(apps: &[App], pid: u32) -> Option<&App> {
    if let Some(app) = apps.iter().find(|a| a.pid == Some(pid)) {
        return Some(app);
    }
    let unit = app_scope(&cgroup(pid)?)?.to_owned();
    let mut sharing = apps.iter().filter(|a| {
        a.pid
            .and_then(cgroup)
            .is_some_and(|c| app_scope(&c) == Some(&unit))
    });
    match (sharing.next(), sharing.next()) {
        (Some(app), None) => Some(app),
        _ => None,
    }
}

/// The cgroup of process `pid`, from the unified hierarchy.
fn cgroup(pid: u32) -> Option<String> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    text.lines()
        .find_map(|line| line.strip_prefix("0::"))
        .map(str::to_owned)
}

/// The cgroup itself, if it is an application instance's own scope.
fn app_scope(cgroup: &str) -> Option<&str> {
    let leaf = cgroup.rsplit('/').next()?;
    (leaf.starts_with("app-") && leaf.ends_with(".scope")).then_some(cgroup)
}

/// One control, as read.
#[derive(Debug, Clone)]
pub struct Info {
    /// The node.
    pub node: Node,
    /// Its role (`push button`, `entry`, `frame`, ...).
    pub role: String,
    /// Its name.
    pub name: String,
    /// Its states.
    pub states: States,
    /// Where it is in its window, if it has a place.
    pub extents: Option<Extents>,
    /// Its depth below the root of the walk.
    pub depth: usize,
}

/// Something a control can do, from `org.a11y.atspi.Action`: GTK names a button's `click`, a
/// check box's `toggle`; Gecko names a link's `jump`, a button's `press`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeAction {
    /// Its index, for [`A11y::do_action`].
    pub index: i32,
    /// Its name, which does not change with the language.
    pub name: String,
    /// Its name in the application's language (GTK: `Click`; Gecko: empty).
    pub label: String,
    /// What it does, in the application's language; often empty.
    pub description: String,
    /// The keys that do the same, if the application says.
    pub keys: String,
}

/// A control that took keyboard focus.
#[derive(Debug, Clone)]
pub struct Focus {
    /// The control.
    pub node: Node,
    /// The window it is in: the child of its application's root that it lies under, when that
    /// could be told.
    pub frame: Option<Node>,
    /// When its application reported it; `None` for one found by its state, not by an event.
    pub at: Option<Instant>,
}

/// Keyboard focus across applications, as they report it.
#[derive(Debug, Clone, Default)]
pub struct FocusWatch {
    seen: Arc<Mutex<Focused>>,
}

impl FocusWatch {
    /// The control that took focus last, in any application. It may have lost focus since (to
    /// an application without an accessibility tree): read its states to know.
    pub fn latest(&self) -> Option<Focus> {
        self.seen().latest.clone()
    }

    /// The control that took focus last in the application of process `pid`: where its keys go
    /// when one of its windows gets them, though another application may have the keyboard now.
    /// With several windows, it may be in another of them than the one keys are sent to: see
    /// [`FocusWatch::latest_in`].
    pub fn latest_for(&self, bus: &A11y, pid: u32) -> Option<Focus> {
        // Copied out first: asking for each application's process is a call on the bus, and
        // the watch thread must not wait for it.
        let by_app: Vec<Focus> = self.seen().by_app.values().cloned().collect();
        by_app
            .into_iter()
            .filter(|focus| bus.pid(&focus.node.bus) == Some(pid))
            .max_by_key(|focus| focus.at)
    }

    /// The control that took focus last in the window `frame` (a child of its application's
    /// root): where keys sent to that window go, though the user is in another window of the same
    /// application. `None` when nothing in it took focus, or when that can't be told: a later
    /// focus in its application whose window couldn't be found may have been in it. One that is
    /// known to be elsewhere, in another window or another tree, may not.
    pub fn latest_in(&self, frame: &Node) -> Option<Focus> {
        self.seen().in_frame(frame)
    }

    /// How many times the application of the window `frame` itself said that a control in it took focus, and
    /// which did last. What another application says is in that window doesn't count: a page it embeds, or
    /// one that only claims to be there. The control is `None` as for [`FocusWatch::latest_in`].
    pub fn told_by(&self, frame: &Node) -> (u64, Option<Focus>) {
        self.seen().by_its_own(frame)
    }

    /// How many controls were seen to take focus: when it is the same, none did since.
    pub fn count(&self) -> u64 {
        self.seen().count
    }

    /// Notes that `node` in the window `frame` took focus now, as an application's event does. For tests.
    #[doc(hidden)]
    pub fn took(&self, node: Node, frame: Node) {
        self.seen().record(node, Place::In(frame), Instant::now());
    }

    fn seen(&self) -> std::sync::MutexGuard<'_, Focused> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The most applications whose shown nodes are remembered, and the most of each: the latest.
const MAX_SHOWING: usize = 64;
const MAX_SHOWN: usize = 64;

/// What applications say they have come to show ([`A11y::watch_shown`]).
#[derive(Debug, Clone, Default)]
pub struct ShownWatch {
    seen: Arc<Mutex<Shown>>,
}

impl ShownWatch {
    /// The nodes the application on `bus` showed last and when, the latest first, but for those it said it
    /// hid since. One may be gone without a word: read its states to know.
    pub fn latest(&self, bus: &str) -> Vec<(Node, Instant)> {
        self.seen().latest(bus)
    }

    /// Changes whenever the application on `bus` shows or hides one: when it is the same, none did since.
    pub fn count(&self, bus: &str) -> u64 {
        let seen = self.seen();
        let app = seen.by_app.iter().find(|app| app.bus == bus);
        app.map_or(0, |app| app.changed)
    }

    fn seen(&self) -> std::sync::MutexGuard<'_, Shown> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What the watch for shown nodes has seen.
#[derive(Debug, Default)]
struct Shown {
    /// Of all applications, so that none has the same one twice.
    count: u64,
    /// The one that showed or hid something last is last.
    by_app: Vec<ShownBy>,
}

/// What one application shows.
#[derive(Debug)]
struct ShownBy {
    bus: String,
    /// The count when it last showed or hid something.
    changed: u64,
    /// The latest last.
    nodes: Vec<ShownNode>,
}

#[derive(Debug)]
struct ShownNode {
    node: Node,
    at: Instant,
    /// Its application said that it has the role looked for; else it was too busy to answer.
    sure: bool,
}

impl Shown {
    /// `node` showed at `at`.
    fn showed(&mut self, node: Node, sure: bool, at: Instant) {
        let known = self.by_app.iter().position(|app| app.bus == node.bus);
        let mut nodes = known.map_or_else(Vec::new, |i| self.by_app.remove(i).nodes);
        let bus = node.bus.clone();
        nodes.retain(|shown| shown.node != node);
        nodes.push(ShownNode { node, at, sure });
        if nodes.len() > MAX_SHOWN {
            let unsure = nodes.iter().position(|shown| !shown.sure);
            nodes.remove(unsure.unwrap_or(0));
        }
        self.count += 1;
        self.by_app.push(ShownBy {
            bus,
            changed: self.count,
            nodes,
        });
        if self.by_app.len() > MAX_SHOWING {
            self.by_app.remove(0);
        }
    }

    /// `node` was hidden: of most that are, nothing is known, as they have another role.
    fn hid(&mut self, node: &Node) {
        let Some(i) = self.by_app.iter().position(|app| app.bus == node.bus) else {
            return;
        };
        let app = &mut self.by_app[i];
        let before = app.nodes.len();
        app.nodes.retain(|shown| shown.node != *node);
        if app.nodes.len() < before {
            self.count += 1;
            app.changed = self.count;
        }
        if app.nodes.is_empty() {
            self.by_app.remove(i);
        }
    }

    fn latest(&self, bus: &str) -> Vec<(Node, Instant)> {
        let app = self.by_app.iter().find(|app| app.bus == bus);
        let nodes = app.map_or(&[][..], |app| &app.nodes);
        let latest = nodes.iter().rev();
        latest.map(|shown| (shown.node.clone(), shown.at)).collect()
    }
}

/// How long an application is waited for when it is asked what it has come to show, and then left alone
/// for if it didn't answer. Meanwhile the events of all others wait.
const ROLE_WITHIN: Duration = Duration::from_millis(100);
const LEFT_ALONE: Duration = Duration::from_secs(1);
/// How many applications' toolkits are remembered.
const MAX_TOOLKITS: usize = 256;

/// Tells the nodes of one role, in the applications of one toolkit, from all others.
struct Sieve {
    toolkit: String,
    role: String,
    /// Whether an application is of that toolkit, by bus name.
    of_it: HashMap<String, bool>,
    /// When one last didn't answer.
    busy: HashMap<String, Instant>,
}

impl Sieve {
    fn new(toolkit: &str, role: &str) -> Sieve {
        Sieve {
            toolkit: toolkit.into(),
            role: role.into(),
            of_it: HashMap::new(),
            busy: HashMap::new(),
        }
    }

    /// Whether `node` is one of them, or `None` if its application is too busy to say. `toolkit` and
    /// `role` ask that for the node's.
    fn keeps(
        &mut self,
        node: &Node,
        toolkit: impl FnOnce() -> Result<String>,
        role: impl FnOnce() -> Result<String>,
    ) -> Option<bool> {
        if self.of_it.get(&node.bus) == Some(&false) {
            return Some(false);
        }
        self.busy.retain(|_, since| since.elapsed() < LEFT_ALONE);
        if self.busy.contains_key(&node.bus) {
            return None;
        }
        match self.asked(node, toolkit, role) {
            Ok(keeps) => Some(keeps),
            Err(e) if e.timed_out() => {
                self.busy.insert(node.bus.clone(), Instant::now());
                None
            }
            // It is gone already.
            Err(_) => Some(false),
        }
    }

    fn asked(
        &mut self,
        node: &Node,
        toolkit: impl FnOnce() -> Result<String>,
        role: impl FnOnce() -> Result<String>,
    ) -> Result<bool> {
        let of_it = match self.of_it.get(&node.bus) {
            Some(of_it) => *of_it,
            None => {
                let of_it = toolkit()?.eq_ignore_ascii_case(&self.toolkit);
                if self.of_it.len() >= MAX_TOOLKITS {
                    self.of_it.clear();
                }
                self.of_it.insert(node.bus.clone(), of_it);
                of_it
            }
        };
        Ok(of_it && role()? == self.role)
    }
}

/// What the focus watch has seen.
#[derive(Debug, Default)]
struct Focused {
    latest: Option<Focus>,
    count: u64,
    /// The control that took focus last in each application, by bus name.
    by_app: HashMap<String, Focus>,
    /// The control that took focus last in each window.
    by_frame: HashMap<Node, Focus>,
    /// The same, of what the window's own application said, and how often it did.
    by_owner: HashMap<Node, (u64, Focus)>,
    /// When focus last moved to a control whose window couldn't be found, by application.
    unplaced: HashMap<String, Instant>,
}

impl Focused {
    /// `node` took focus at `at`, in the window `place` says.
    fn record(&mut self, node: Node, place: Place, at: Instant) {
        let frame = match place {
            // Not part of what its application publishes, so in none of its windows, and no
            // control of theirs.
            Place::OtherTree => return,
            Place::In(frame) => {
                if self.by_frame.len() >= MAX_FRAMES && !self.by_frame.contains_key(&frame) {
                    let oldest = self
                        .by_frame
                        .iter()
                        .min_by_key(|(_, f)| f.at)
                        .map(|(node, _)| node.clone());
                    if let Some(oldest) = oldest {
                        self.by_frame.remove(&oldest);
                        self.by_owner.remove(&oldest);
                    }
                }
                Some(frame)
            }
            Place::Unknown { reached } => {
                self.unplaced.insert(reached, at);
                self.unplaced.insert(node.bus.clone(), at);
                None
            }
        };
        let focus = Focus {
            node,
            frame,
            at: Some(at),
        };
        self.count += 1;
        if let Some(frame) = &focus.frame {
            self.by_frame.insert(frame.clone(), focus.clone());
            if frame.bus == focus.node.bus {
                let count = self.by_owner.get(frame).map_or(0, |(count, _)| *count);
                self.by_owner
                    .insert(frame.clone(), (count + 1, focus.clone()));
            }
        }
        self.by_app.insert(focus.node.bus.clone(), focus.clone());
        self.latest = Some(focus);
    }

    fn in_frame(&self, frame: &Node) -> Option<Focus> {
        self.unless_unplaced(frame, self.by_frame.get(frame)?)
    }

    fn by_its_own(&self, frame: &Node) -> (u64, Option<Focus>) {
        let own = self.by_owner.get(frame);
        own.map_or((0, None), |(count, found)| {
            (*count, self.unless_unplaced(frame, found))
        })
    }

    /// `found` in `frame`, unless something whose window couldn't be found took focus since.
    fn unless_unplaced(&self, frame: &Node, found: &Focus) -> Option<Focus> {
        let unplaced_since = self
            .unplaced
            .get(&frame.bus)
            .is_some_and(|at| Some(*at) > found.at);
        (!unplaced_since).then(|| found.clone())
    }
}

/// Where a node is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    /// In this window: its ancestor (or itself) whose parent is its application's root. An
    /// application's root's children are its windows (frames, dialogs).
    In(Node),
    /// In a tree of its application's that isn't the one it publishes. Firefox has GTK's own
    /// beside its own, on the same connection: when one of its windows becomes active, a panel of
    /// GTK's reports focus as well as the page's field.
    OtherTree,
    /// It can't be told: a parent that can't be read, or a chain that ends before a root or is
    /// longer than [`FRAME_DEPTH`]. `reached` is the last application on the way up.
    Unknown { reached: String },
}

/// Where `node` is, given each node's parent and which node is the registry's desktop, the parent
/// of every application's root.
///
/// The published root is at [`ROOT_PATH`]; a chain that comes to the desktop without passing one
/// is another tree's. A chain may go on into another application, which then has the window: a
/// WebKit page lies in the one that embeds it.
fn place_of(
    node: &Node,
    mut parent: impl FnMut(&Node) -> Option<Node>,
    desktop: impl Fn(&Node) -> bool,
) -> Place {
    let mut here = node.clone();
    for _ in 0..FRAME_DEPTH {
        if here.is_app_root() {
            break;
        }
        let Some(up) = parent(&here) else {
            break;
        };
        if up.is_app_root() {
            if desktop(&up) {
                return Place::OtherTree;
            }
            return if up.bus == here.bus {
                Place::In(here)
            } else {
                Place::Unknown { reached: up.bus }
            };
        }
        here = up;
    }
    Place::Unknown { reached: here.bus }
}

/// Limits for a walk of the tree.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// The deepest level read.
    pub depth: usize,
    /// The most nodes read.
    pub nodes: usize,
    /// The longest the walk may take.
    pub time: Duration,
    /// Read only what is showing (skip hidden subtrees).
    pub showing_only: bool,
    /// Skip what lies entirely outside this rectangle, in window coordinates: the window's own
    /// size keeps a long page's content below the fold out of the walk (Gecko marks it visible).
    pub clip: Option<Extents>,
    /// Roles of what is read without what it holds.
    pub closed: &'static [&'static str],
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            depth: 40,
            nodes: 5000,
            time: Duration::from_secs(5),
            showing_only: true,
            clip: None,
            closed: &[],
        }
    }
}

/// The result of a walk.
#[derive(Debug, Clone)]
pub struct Walk {
    /// The nodes read, in depth-first order.
    pub nodes: Vec<Info>,
    /// D-Bus calls made.
    pub calls: usize,
    /// How long it took.
    pub took: Duration,
    /// Whether a limit stopped it early.
    pub truncated: bool,
    /// Nodes that couldn't be read, or whose children couldn't: what is there isn't known.
    pub unread: usize,
}

/// Walks the tree below `root`, depth first, within `limits`: `read` reads a node, at its depth, and `children`
/// what it holds.
pub fn walk(
    root: &Node,
    limits: Limits,
    read: impl Fn(&Node, usize) -> Result<Info>,
    children: impl Fn(&Node) -> Result<Vec<Node>>,
) -> Walk {
    let started = Instant::now();
    let mut walk = Walk {
        nodes: Vec::new(),
        calls: 0,
        took: Duration::ZERO,
        truncated: false,
        unread: 0,
    };
    let mut stack = vec![(root.clone(), 0, Within::Window)];
    while let Some((node, depth, within)) = stack.pop() {
        if walk.nodes.len() >= limits.nodes || started.elapsed() >= limits.time {
            walk.truncated = true;
            break;
        }
        walk.calls += 4;
        let Ok(info) = read(&node, depth) else {
            walk.unread += 1;
            continue;
        };
        let hidden = limits.showing_only && depth > 0 && !shows(&info.role, info.states, within);
        let outside = depth > 0
            && limits
                .clip
                .zip(info.extents)
                .is_some_and(|(clip, e)| !e.overlaps(&clip));
        if hidden || outside || info.states.has(States::DEFUNCT) {
            continue;
        }
        let held = within.held(&info.role, info.states);
        if limits.closed.contains(&info.role.as_str()) {
            // What it holds isn't asked for.
        } else if depth < limits.depth {
            walk.calls += 1;
            match children(&node) {
                Ok(children) => stack.extend(children.into_iter().rev().map(|c| {
                    let within = held.at(&node, &c);
                    (c, depth + 1, within)
                })),
                Err(_) => walk.unread += 1,
            }
        } else {
            walk.truncated = true;
        }
        walk.nodes.push(info);
    }
    walk.took = started.elapsed();
    walk
}

/// A connection to the accessibility bus.
#[derive(Debug)]
pub struct A11y {
    bus: Connection,
    /// The bus's address, for the focus watch's own connection.
    address: String,
    toolkits: Toolkits,
}

/// What each application said it is made with, by its own name on the bus, which no other gets after it: one
/// too busy to say so again is still what it was.
#[derive(Debug, Default)]
struct Toolkits(Mutex<HashMap<(String, &'static str), String>>);

impl Toolkits {
    /// The most answers kept. The applications that have closed aren't told apart, so all go then.
    const MOST: usize = 512;

    /// The property `name` of the application at `bus`, which `ask` asks for if it hasn't said yet.
    fn told(
        &self,
        bus: &str,
        name: &'static str,
        ask: impl FnOnce() -> Result<String>,
    ) -> Result<String> {
        let lock = || self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // Another application may take over a name that isn't a connection's own.
        let own = bus.starts_with(':');
        let key = (bus.to_owned(), name);
        if let Some(told) = lock().get(&key).filter(|_| own) {
            return Ok(told.clone());
        }
        let told = ask()?;
        if own && !told.is_empty() {
            let mut all = lock();
            if all.len() >= Self::MOST {
                all.clear();
            }
            all.insert(key, told.clone());
        }
        Ok(told)
    }
}

impl A11y {
    /// Connects to the accessibility bus, turning accessibility on for applications that start
    /// from now on (and those that watch the setting).
    ///
    /// `AT_SPI_BUS_ADDRESS`, when set, names the bus instead, as for every AT-SPI client; the
    /// one who set it (a sandbox, which hides `org.a11y.Bus`) also decides whether it is on.
    pub fn connect() -> Result<A11y> {
        A11y::connect_within(CALL_TIMEOUT)
    }

    /// The same, for calls to applications that wait `timeout` at most for their answer.
    pub fn connect_within(timeout: Duration) -> Result<A11y> {
        if let Some(address) = std::env::var("AT_SPI_BUS_ADDRESS")
            .ok()
            .filter(|a| !a.is_empty())
        {
            return A11y::open_with(address, timeout);
        }
        let session = zbus::blocking::connection::Builder::session()?
            .method_timeout(CALL_TIMEOUT)
            .build()?;
        let reply = session.call_method(
            Some("org.a11y.Bus"),
            "/org/a11y/bus",
            Some("org.a11y.Bus"),
            "GetAddress",
            &(),
        )?;
        let address: String = reply.body().deserialize()?;
        let enabled: OwnedValue = session
            .call_method(
                Some("org.a11y.Bus"),
                "/org/a11y/bus",
                Some(PROPERTIES),
                "Get",
                &("org.a11y.Status", "IsEnabled"),
            )?
            .body()
            .deserialize()?;
        if !bool::try_from(enabled).unwrap_or(false) {
            session.call_method(
                Some("org.a11y.Bus"),
                "/org/a11y/bus",
                Some(PROPERTIES),
                "Set",
                &("org.a11y.Status", "IsEnabled", Value::from(true)),
            )?;
        }
        A11y::open_with(address, timeout)
    }

    /// A connection of its own to the accessibility bus at `address`.
    fn open(address: String) -> Result<A11y> {
        A11y::open_with(address, CALL_TIMEOUT)
    }

    /// The same, for calls that take `timeout` at most.
    fn open_with(address: String, timeout: Duration) -> Result<A11y> {
        let bus = zbus::blocking::connection::Builder::address(address.as_str())?
            .method_timeout(timeout)
            .build()?;
        Ok(A11y {
            bus,
            address,
            toolkits: Toolkits::default(),
        })
    }

    /// Registers for `events` (`object:state-changed:focused`, `window:activate`, ...) from every
    /// application, for as long as this connection lasts. This is how an assistive technology
    /// says it is listening; some toolkits (Chromium) build their tree only once one is.
    pub fn listen(&self, events: &[&str]) -> Result<()> {
        for event in events {
            self.bus.call_method(
                Some(REGISTRY),
                "/org/a11y/atspi/registry",
                Some(REGISTRY),
                "RegisterEvent",
                &(*event, Vec::<&str>::new(), ""),
            )?;
        }
        Ok(())
    }

    /// Follows keyboard focus: registers for focus events and reads them on a thread of its own
    /// for as long as the process runs. For each control that takes focus the thread also finds
    /// the window it is in, so that a caller asking about one window pays nothing for it.
    ///
    /// The thread has a connection of its own. Finding a window means calls to the application,
    /// and while one waits, events queue; a full queue holds up everything else that arrives on
    /// its connection, replies included. On a connection of its own that costs only the watch
    /// (a call that times out, a window not found), never a caller of this one.
    pub fn watch_focus(&self) -> Result<FocusWatch> {
        let watcher = A11y::open(self.address.clone())?;
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(OBJECT_EVENTS)?
            .member("StateChanged")?
            .arg(0, "focused")?
            .build();
        let events = MessageIterator::for_match_rule(rule, &watcher.bus, Some(64))?;
        watcher.listen(&["object:state-changed:focused"])?;
        let watch = FocusWatch::default();
        let seen = Arc::clone(&watch.seen);
        std::thread::Builder::new()
            .name("a11y-focus".into())
            .spawn(move || {
                for message in events.flatten() {
                    if let Some((node, true)) = state_changed(&message, "focused") {
                        let at = Instant::now();
                        let place = watcher.place(&node);
                        seen.lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .record(node, place, at);
                    }
                }
            })
            .map_err(Error::Thread)?;
        Ok(watch)
    }

    /// Follows which nodes of the role `role` applications of `toolkit` come to show, for as long as the
    /// process runs. It is for the menus of Qt's: they tell of every widget, and a context menu is in no
    /// other way to be found, as it isn't among their windows (`QAccessibleApplication` leaves popups out).
    /// They do so once anything listens to changes of state, as [`A11y::watch_focus`] does; it isn't asked
    /// of others.
    ///
    /// A node whose application is too busy to say its role is kept: it may be one.
    pub fn watch_shown(&self, toolkit: &str, role: &str) -> Result<ShownWatch> {
        let watcher = A11y::open(self.address.clone())?;
        // Its answers don't wait behind the events.
        let asks = A11y::open_with(self.address.clone(), ROLE_WITHIN)?;
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(OBJECT_EVENTS)?
            .member("StateChanged")?
            .arg(0, "showing")?
            .build();
        let events = MessageIterator::for_match_rule(rule, &watcher.bus, Some(64))?;
        let watch = ShownWatch::default();
        let seen = Arc::clone(&watch.seen);
        let mut sieve = Sieve::new(toolkit, role);
        std::thread::Builder::new()
            .name("a11y-shown".into())
            .spawn(move || {
                // The connection lives as long as its events are read.
                let _watcher = watcher;
                for message in events.flatten() {
                    let Some((node, shown)) = state_changed(&message, "showing") else {
                        continue;
                    };
                    let at = Instant::now();
                    let keeps = match shown {
                        true => sieve.keeps(
                            &node,
                            || asks.toolkit_name(&node),
                            || asks.role_name(&node),
                        ),
                        false => None,
                    };
                    let mut seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
                    match (shown, keeps) {
                        (false, _) => seen.hid(&node),
                        (true, Some(false)) => {}
                        (true, keeps) => seen.showed(node, keeps.is_some(), at),
                    }
                }
            })
            .map_err(Error::Thread)?;
        Ok(watch)
    }

    /// The window `node` is in, a child of its application's root, if that can be told.
    pub fn window_of(&self, node: &Node) -> Option<Node> {
        match self.place(node) {
            Place::In(frame) => Some(frame),
            Place::OtherTree | Place::Unknown { .. } => None,
        }
    }

    /// Where `node` is, as far as that can be told within [`FRAME_TIME`].
    fn place(&self, node: &Node) -> Place {
        let started = Instant::now();
        let parent = |here: &Node| {
            if started.elapsed() >= FRAME_TIME {
                return None;
            }
            self.parent(here).ok().flatten()
        };
        place_of(node, parent, |up| self.is_desktop(up))
    }

    /// Whether `node` is the registry's desktop, which applications name by the registry's
    /// connection, not by its well-known name.
    fn is_desktop(&self, node: &Node) -> bool {
        node.is_app_root()
            && (node.bus == REGISTRY
                || self
                    .bus
                    .call_method(
                        Some("org.freedesktop.DBus"),
                        "/org/freedesktop/DBus",
                        Some("org.freedesktop.DBus"),
                        "GetNameOwner",
                        &(REGISTRY,),
                    )
                    .ok()
                    .and_then(|reply| reply.body().deserialize::<String>().ok())
                    .is_some_and(|owner| owner == node.bus))
    }

    /// The process behind an application's bus name.
    pub fn pid(&self, bus: &str) -> Option<u32> {
        self.bus
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "GetConnectionUnixProcessID",
                &(bus,),
            )
            .ok()
            .and_then(|reply| reply.body().deserialize::<u32>().ok())
    }

    /// The applications on the bus.
    pub fn applications(&self) -> Result<Vec<App>> {
        let registry = Node::app_root(REGISTRY);
        let mut apps = Vec::new();
        for root in self.children(&registry)? {
            let name = self.name(&root).unwrap_or_default();
            let toolkit = self
                .property(&root, APPLICATION, "ToolkitName")
                .ok()
                .and_then(|v| String::try_from(v).ok())
                .unwrap_or_default();
            let pid = self.pid(&root.bus);
            apps.push(App {
                root,
                name,
                toolkit,
                pid,
            });
        }
        Ok(apps)
    }

    /// The children of `node`.
    pub fn children(&self, node: &Node) -> Result<Vec<Node>> {
        let reply = self.call(node, ACCESSIBLE, "GetChildren", &())?;
        let children: Vec<(String, OwnedObjectPath)> = reply.body().deserialize()?;
        Ok(children
            .into_iter()
            .filter_map(|(bus, path)| referenced(bus, path, node))
            .collect())
    }

    /// Reads one node.
    pub fn info(&self, node: &Node, depth: usize) -> Result<Info> {
        let (role, states) = self.role_and_states(node)?;
        let extents = self.extents(node).ok();
        Ok(Info {
            node: node.clone(),
            role,
            name: self.name(node).unwrap_or_default(),
            states,
            extents,
            depth,
        })
    }

    /// Where `node` is in its window.
    pub fn extents(&self, node: &Node) -> Result<Extents> {
        let (x, y, width, height): (i32, i32, i32, i32) = self
            .call(node, COMPONENT, "GetExtents", &(COORD_WINDOW,))?
            .body()
            .deserialize()?;
        Ok(Extents {
            x,
            y,
            width,
            height,
        })
    }

    /// The child of `node` at a point of its window (`Component.GetAccessibleAtPoint`, in window
    /// coordinates), or `None` where it has none. Toolkits differ in how deep they answer: GTK 4
    /// and Qt give the deepest object there, ATK applications (Gecko, Chromium) the direct child.
    pub fn accessible_at_point(&self, node: &Node, x: i32, y: i32) -> Result<Option<Node>> {
        let reply = self.call(
            node,
            COMPONENT,
            "GetAccessibleAtPoint",
            &(x, y, COORD_WINDOW),
        )?;
        let body = reply.body();
        let (bus, path) = match body.deserialize::<(String, OwnedObjectPath)>() {
            Ok(pair) => pair,
            // Some Qt versions answer with the reference inside a variant.
            Err(_) => {
                let value: OwnedValue = body.deserialize()?;
                reference(&value).ok_or_else(|| {
                    zbus::Error::Failure("GetAccessibleAtPoint answered no reference".into())
                })?
            }
        };
        Ok(referenced(bus, path, node))
    }

    /// The deepest object below `root` at a point of its window: asked of each object found there
    /// in turn, whatever depth its toolkit answers with, until there is nothing deeper. `None`
    /// when `root` has nothing at the point.
    pub fn deepest_at_point(&self, root: &Node, x: i32, y: i32) -> Result<Option<Node>> {
        let Some(mut deepest) = self.accessible_at_point(root, x, y)? else {
            return Ok(None);
        };
        for _ in 0..MAX_POINT_DEPTH {
            // An object that can't answer (no Component interface) is as deep as it goes.
            match self.accessible_at_point(&deepest, x, y) {
                Ok(Some(child)) if child != deepest && child != *root => deepest = child,
                _ => break,
            }
        }
        Ok(Some(deepest))
    }

    /// The parent of `node`, or `None` for a root.
    pub fn parent(&self, node: &Node) -> Result<Option<Node>> {
        let value = self.property(node, ACCESSIBLE, "Parent")?;
        let (bus, path) = reference(&value)
            .ok_or_else(|| zbus::Error::Failure("Parent is not a reference".into()))?;
        Ok(referenced(bus, path, node))
    }

    /// The character of a text control at a point of its window (`Text.GetOffsetAtPoint`), or
    /// `None` where there is none.
    pub fn offset_at_point(&self, node: &Node, x: i32, y: i32) -> Result<Option<i32>> {
        let offset: i32 = self
            .call(node, TEXT, "GetOffsetAtPoint", &(x, y, COORD_WINDOW))?
            .body()
            .deserialize()?;
        Ok((offset >= 0).then_some(offset))
    }

    /// Puts the caret of a text control before character `offset`, as a click there would.
    /// Whether the control took it.
    pub fn set_caret_offset(&self, node: &Node, offset: i32) -> Result<bool> {
        Ok(self
            .call(node, TEXT, "SetCaretOffset", &(offset,))?
            .body()
            .deserialize()?)
    }

    /// Whether the window `frame` shows a password field, in the page or tab it is on, frames
    /// included; `None` when that can't be told within `limits` (its depth, nodes and time). A
    /// browser searches its pages itself, in one call; elsewhere only what is needed is read of each
    /// node, so this is quicker than a [`A11y::walk`].
    pub fn has_password(&self, frame: &Node, limits: Limits) -> Option<bool> {
        let started = Instant::now();
        let toolkit = self.toolkit(frame);
        if toolkit.is_some_and(|t| SEARCHING.contains(&t.as_str()))
            && let Ok(found) = self.search_role(frame, ROLE_PASSWORD_TEXT)
        {
            for node in &found {
                if started.elapsed() >= limits.time {
                    return None;
                }
                // One that can't be read may well be shown.
                if self.on_screen(node) != Some(false) {
                    return Some(true);
                }
            }
            return (found.len() < MOST_FOUND).then_some(false);
        }
        let mut left = limits.nodes;
        let mut stack = vec![(frame.clone(), 0, Within::Window)];
        while let Some((node, depth, within)) = stack.pop() {
            if left == 0 || depth > limits.depth || started.elapsed() >= limits.time {
                return None;
            }
            left -= 1;
            let (role, states) = self.role_and_states(&node).ok()?;
            if depth > 0 && !shows(&role, states, within) {
                continue;
            }
            if role == PASSWORD {
                return Some(true);
            }
            let held = within.held(&role, states);
            let children = self.children(&node).ok()?;
            stack.extend(children.into_iter().rev().map(|c| {
                let within = held.at(&node, &c);
                (c, depth + 1, within)
            }));
        }
        Some(false)
    }

    /// Whether `node` is on what its window shows: the tab or page it is in is the one there.
    /// `None` when that can't be read.
    pub fn on_screen(&self, node: &Node) -> Option<bool> {
        let above = std::iter::successors(Some(Ok(node.clone())), |here| {
            let above = self.parent(here.as_ref().ok()?).transpose()?;
            // The application holds its windows, and says nothing of the screen.
            (!above.as_ref().is_ok_and(Node::is_app_root)).then_some(above)
        });
        page_shows(
            above
                .map(|node| self.role_and_states(&node.ok()?).ok())
                .take(MAX_ABOVE),
        )
    }

    /// What `node` is and how it is, without its name or place.
    pub fn role_and_states(&self, node: &Node) -> Result<(String, States)> {
        let role = self.role_name(node)?;
        let words: Vec<u32> = self
            .call(node, ACCESSIBLE, "GetState", &())?
            .body()
            .deserialize()?;
        let states = States::from_words(&words);
        let role = role_in(role, states, || {
            Ok(self
                .call(node, ACCESSIBLE, "GetRole", &())?
                .body()
                .deserialize()?)
        })?;
        Ok((role, states))
    }

    /// The nodes of the role `role` that the application finds below `node`, [`MOST_FOUND`] at most.
    fn search_role(&self, node: &Node, role: u32) -> Result<Vec<Node>> {
        // Any state, attribute and interface, and one of the roles whose bit is set.
        let mut roles = [0i32; 4];
        roles[role as usize / 32] = 1 << (role % 32);
        let rule = (
            Vec::<i32>::new(),
            MATCH_ALL,
            HashMap::<&str, &str>::new(),
            MATCH_ALL,
            roles.to_vec(),
            MATCH_ANY,
            Vec::<&str>::new(),
            MATCH_ALL,
            false,
        );
        let most = MOST_FOUND as i32;
        let found: Vec<(String, OwnedObjectPath)> = self
            .call(
                node,
                COLLECTION,
                "GetMatches",
                &(rule, SORT_CANONICAL, most, true),
            )?
            .body()
            .deserialize()?;
        Ok(found
            .into_iter()
            .filter_map(|(bus, path)| referenced(bus, path, node))
            .collect())
    }

    /// Walks the tree below `root`, depth first, within `limits`.
    pub fn walk(&self, root: &Node, limits: Limits) -> Walk {
        walk(
            root,
            limits,
            |node, depth| self.info(node, depth),
            |node| self.children(node),
        )
    }

    /// The AT-SPI interfaces `node` implements (`org.a11y.atspi.Action`, `...Text`, ...).
    pub fn interfaces(&self, node: &Node) -> Result<Vec<String>> {
        Ok(self
            .call(node, ACCESSIBLE, "GetInterfaces", &())?
            .body()
            .deserialize()?)
    }

    /// What `node` can do, if it implements `org.a11y.atspi.Action`.
    pub fn actions(&self, node: &Node) -> Result<Vec<NodeAction>> {
        // GetActions gives each action's localized name, description and keys, but not the
        // name itself: that comes one call per action (Gecko leaves the localized name empty).
        let actions: Vec<(String, String, String)> = self
            .call(node, ACTION, "GetActions", &())?
            .body()
            .deserialize()?;
        let mut list = Vec::with_capacity(actions.len());
        for ((label, description, keys), index) in actions.into_iter().zip(0..) {
            let name: String = self
                .call(node, ACTION, "GetName", &(index,))?
                .body()
                .deserialize()?;
            list.push(NodeAction {
                index,
                name,
                label,
                description,
                keys,
            });
        }
        Ok(list)
    }

    /// Carries out action `index` of `node`. The application answers whether it took the action;
    /// what the action does then happens on the application's own time (a menu opens after the
    /// reply), so the caller waits for its effect as it would after a click.
    pub fn do_action(&self, node: &Node, index: i32) -> Result<bool> {
        Ok(self
            .call(node, ACTION, "DoAction", &(index,))?
            .body()
            .deserialize()?)
    }

    /// [`A11y::do_action`], for an action that may run on inside its application until something is
    /// closed again: Qt answers a press that opens a dialog only when the dialog is gone. While no
    /// answer comes, `happened` is asked whether something came of the action, such as a new window;
    /// `None` when that ended the wait.
    pub fn do_action_unless(
        &self,
        node: &Node,
        index: i32,
        happened: &mut dyn FnMut() -> bool,
    ) -> Result<Option<bool>> {
        let (tell, answer) = mpsc::channel();
        let (bus, node) = (self.bus.clone(), node.clone());
        // It ends with the call, by its timeout at the latest.
        thread::Builder::new()
            .name("a11y-action".into())
            .spawn(move || {
                let answer = bus
                    .call_method(
                        Some(node.bus.as_str()),
                        node.path.as_str(),
                        Some(ACTION),
                        "DoAction",
                        &(index,),
                    )
                    .and_then(|reply| reply.body().deserialize());
                let _ = tell.send(answer.map_err(Error::from));
            })
            .map_err(Error::Thread)?;
        answer_unless(&answer, [ANSWERS_WITHIN, LOOK_EVERY, LOOK_FOR], happened)
    }

    /// Gives `node` keyboard focus, as a click into a text field would. The application answers
    /// whether it could.
    pub fn grab_focus(&self, node: &Node) -> Result<bool> {
        Ok(self
            .call(node, COMPONENT, "GrabFocus", &())?
            .body()
            .deserialize()?)
    }

    /// The toolkit of the application `node` is in (`GTK`, `Gecko`, `Qt`, ...), if it says.
    pub fn toolkit(&self, node: &Node) -> Option<String> {
        self.toolkit_name(node).ok()
    }

    fn toolkit_name(&self, node: &Node) -> Result<String> {
        self.told_once(node, "ToolkitName")
    }

    /// What the application `node` is in says of itself, asked until it answers once.
    fn told_once(&self, node: &Node, name: &'static str) -> Result<String> {
        self.toolkits.told(&node.bus, name, || {
            let told = self.property(&Node::app_root(&node.bus), APPLICATION, name)?;
            Ok(String::try_from(told)?)
        })
    }

    fn role_name(&self, node: &Node) -> Result<String> {
        Ok(self
            .call(node, ACCESSIBLE, "GetRoleName", &())?
            .body()
            .deserialize()?)
    }

    /// Whether an application answers at all: not while it is busy.
    pub fn answers(&self, application: &Node) -> bool {
        !self.role_name(application).is_err_and(|e| e.timed_out())
    }

    /// The version of that toolkit, if it says.
    pub fn toolkit_version(&self, node: &Node) -> Option<String> {
        self.told_once(node, "Version").ok()
    }

    /// Where the caret of a text field is, in characters.
    pub fn caret_offset(&self, node: &Node) -> Result<i32> {
        Ok(i32::try_from(self.property(node, TEXT, "CaretOffset")?)?)
    }

    /// What is selected of a text field's text: from which character to before which, if any is.
    pub fn selection(&self, node: &Node) -> Result<Option<(i32, i32)>> {
        let count: i32 = self
            .call(node, TEXT, "GetNSelections", &())?
            .body()
            .deserialize()?;
        if count <= 0 {
            return Ok(None);
        }
        let (start, end): (i32, i32) = self
            .call(node, TEXT, "GetSelection", &(0i32,))?
            .body()
            .deserialize()?;
        Ok((start != end).then(|| (start.min(end), start.max(end))))
    }

    /// The text of a control that has some (`org.a11y.atspi.Text`): what is in a text field.
    pub fn text(&self, node: &Node) -> Result<String> {
        let count = i32::try_from(self.property(node, TEXT, "CharacterCount")?)?;
        // -1 is the end of the text: for a toolkit whose count is 0 though there is text.
        let end = if count > 0 { count } else { -1 };
        Ok(self
            .call(node, TEXT, "GetText", &(0i32, end))?
            .body()
            .deserialize()?)
    }

    /// Selects all the text of a text field, as moving into it with Tab does, so that what is
    /// typed next replaces it. Only its length is read, not its text. Whether the field took it.
    pub fn select_all(&self, node: &Node) -> Result<bool> {
        let count = i32::try_from(self.property(node, TEXT, "CharacterCount")?)?;
        if count <= 0 {
            return Ok(true);
        }
        self.select(node, 0, count)
    }

    /// Selects a text field's text between two places, with the caret at `to`, where the toolkit
    /// has it so. Whether the field took it.
    pub fn select(&self, node: &Node, from: i32, to: i32) -> Result<bool> {
        // The field's selection, or a new one where it has none.
        let set: bool = self
            .call(node, TEXT, "SetSelection", &(0i32, from, to))?
            .body()
            .deserialize()?;
        if set {
            return Ok(true);
        }
        Ok(self
            .call(node, TEXT, "AddSelection", &(from, to))?
            .body()
            .deserialize()?)
    }

    /// How many characters a text field holds.
    pub fn text_length(&self, node: &Node) -> Result<i32> {
        Ok(i32::try_from(self.property(
            node,
            TEXT,
            "CharacterCount",
        )?)?)
    }

    /// Inserts `text` into a text field at the place `at` (`org.a11y.atspi.EditableText`), though its
    /// window may not have the keyboard. `counts` is how the field's toolkit counts. The answer
    /// says little: GTK 3 and Qt say yes whatever came of it, so the caller looks what arrived.
    pub fn insert_text(&self, node: &Node, at: i32, text: &str, counts: Counts) -> Result<bool> {
        let length = i32::try_from(counts.passed(text)).unwrap_or(i32::MAX);
        Ok(self
            .call(node, EDITABLE_TEXT, "InsertText", &(at, text, length))?
            .body()
            .deserialize()?)
    }

    /// Deletes a text field's text between two places. As for [`A11y::insert_text`], the answer
    /// says little.
    pub fn delete_text(&self, node: &Node, from: i32, to: i32) -> Result<bool> {
        Ok(self
            .call(node, EDITABLE_TEXT, "DeleteText", &(from, to))?
            .body()
            .deserialize()?)
    }

    /// Puts `text` in place of all a text field holds, in one step. As for
    /// [`A11y::insert_text`], the answer says little.
    pub fn set_text(&self, node: &Node, text: &str) -> Result<bool> {
        Ok(self
            .call(node, EDITABLE_TEXT, "SetTextContents", &(text,))?
            .body()
            .deserialize()?)
    }

    /// A document's attributes (`org.a11y.atspi.Document`): browsers give the page's address as
    /// `DocURL`, among others.
    pub fn document_attributes(
        &self,
        node: &Node,
    ) -> Result<std::collections::HashMap<String, String>> {
        Ok(self
            .call(node, DOCUMENT, "GetAttributes", &())?
            .body()
            .deserialize()?)
    }

    /// What the application says of `node` besides: WebKit the `toolkit` that made it, among others.
    pub fn attributes(&self, node: &Node) -> Result<std::collections::HashMap<String, String>> {
        Ok(self
            .call(node, ACCESSIBLE, "GetAttributes", &())?
            .body()
            .deserialize()?)
    }

    fn name(&self, node: &Node) -> Result<String> {
        Ok(String::try_from(self.property(node, ACCESSIBLE, "Name")?)?)
    }

    fn property(&self, node: &Node, interface: &str, name: &str) -> Result<OwnedValue> {
        Ok(self
            .call(node, PROPERTIES, "Get", &(interface, name))?
            .body()
            .deserialize()?)
    }

    fn call<B>(
        &self,
        node: &Node,
        interface: &str,
        method: &str,
        body: &B,
    ) -> Result<zbus::message::Message>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        Ok(self.bus.call_method(
            Some(node.bus.as_str()),
            node.path.as_str(),
            Some(interface),
            method,
            body,
        )?)
    }
}

/// What comes first of an `answer` and of something that `happened` (`None`). That is asked once no
/// answer came for a while (`soon`), then `every` so often, until `all` this has taken: also after
/// the call gave up, as whoever was called goes on.
fn answer_unless<T>(
    answer: &Receiver<Result<T>>,
    [soon, every, all]: [Duration; 3],
    happened: &mut dyn FnMut() -> bool,
) -> Result<Option<T>> {
    let started = Instant::now();
    let mut wait = soon;
    let mut late = None;
    loop {
        if late.is_some() {
            thread::sleep(wait);
        } else {
            match answer.recv_timeout(wait) {
                Ok(Err(e)) if e.timed_out() => late = Some(e),
                Ok(answer) => return answer.map(Some),
                Err(RecvTimeoutError::Timeout) => {}
                // Its thread died, which it doesn't.
                Err(RecvTimeoutError::Disconnected) => {
                    late = Some(zbus::Error::Failure("the call died".into()).into());
                }
            }
        }
        if happened() {
            return Ok(None);
        }
        if started.elapsed() >= all
            && let Some(late) = late.take()
        {
            return Err(late);
        }
        wait = every;
    }
}

/// How a toolkit counts in a text field: places in it, its length, and the length `InsertText` is
/// given with a text, which AT-SPI doesn't say the unit of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Counts {
    /// Qt counts UTF-16 units everywhere, and cuts or pads the text to the length it is given.
    Qt,
    /// Firefox counts UTF-16 units, and puts a U+FEFF after each character that has two, so that
    /// the text read has as many characters. It ignores the length.
    Gecko,
    /// GTK counts characters, but takes the length as bytes, as does LibreOffice (GTK 4's entries
    /// ignore it).
    Characters,
}

impl Counts {
    /// By what the application says its toolkit is ([`A11y::toolkit`]).
    pub fn of(toolkit: Option<&str>) -> Counts {
        match toolkit {
            Some(name) if name.eq_ignore_ascii_case("qt") => Counts::Qt,
            Some(name) if name.eq_ignore_ascii_case("gecko") => Counts::Gecko,
            _ => Counts::Characters,
        }
    }

    /// How long `text` is in a field.
    pub fn length(self, text: &str) -> usize {
        match self {
            Counts::Qt | Counts::Gecko => text.encode_utf16().count(),
            Counts::Characters => text.chars().count(),
        }
    }

    /// `text`, read from a field, before and after the place `at`; `None` when it has no such place.
    pub fn split(self, text: &str, at: usize) -> Option<(&str, &str)> {
        let mut place = 0;
        for (i, c) in text.char_indices() {
            if place >= at {
                return (place == at).then(|| text.split_at(i));
            }
            place += if self == Counts::Qt { c.len_utf16() } else { 1 };
        }
        (place == at).then_some((text, ""))
    }

    fn passed(self, text: &str) -> usize {
        match self {
            Counts::Qt => text.encode_utf16().count(),
            Counts::Gecko | Counts::Characters => text.len(),
        }
    }
}

/// An object reference, `(so)`, from a value: as a property holds it, or as a reply wraps it in a
/// variant.
fn reference(value: &Value<'_>) -> Option<(String, OwnedObjectPath)> {
    match value {
        Value::Value(inner) => reference(inner),
        Value::Structure(fields) => match fields.fields() {
            [Value::Str(bus), Value::ObjectPath(path)] => {
                Some((bus.to_string(), path.to_owned().into()))
            }
            _ => None,
        },
        _ => None,
    }
}

/// The node a reference names, `None` for the null object. An empty bus name, which some
/// toolkits give for an object of their own, is the bus of the object asked (`asked`).
fn referenced(bus: String, path: OwnedObjectPath, asked: &Node) -> Option<Node> {
    if path.as_str() == NULL_PATH || path.as_str() == "/" {
        return None;
    }
    let bus = if bus.is_empty() {
        asked.bus.clone()
    } else {
        bus
    };
    Some(Node { bus, path })
}

/// The role of a node that calls it `name`. GTK 4 and Qt name a password field as any other text
/// field (`text box`, `text`): only the role's `number` tells them apart, asked where it may be
/// one. A node that doesn't answer isn't read at all, rather than read as an ordinary field.
fn role_in(name: String, states: States, number: impl FnOnce() -> Result<u32>) -> Result<String> {
    let field = states.has(States::EDITABLE) || name.contains("text");
    if name != PASSWORD && field && number()? == ROLE_PASSWORD_TEXT {
        return Ok(PASSWORD.to_owned());
    }
    Ok(name)
}

/// The node a `StateChanged` event is about, and whether it has `state` now: `("focused", 1, ...)` from
/// its object. The event's later fields differ between AT-SPI versions, so only the first two are read.
fn state_changed(message: &zbus::message::Message, state: &str) -> Option<(Node, bool)> {
    let header = message.header();
    let body = message.body();
    let fields: Structure<'_> = body.deserialize().ok()?;
    match fields.fields() {
        [Value::Str(kind), Value::I32(on), ..] if kind.as_str() == state => {
            let node = Node {
                bus: header.sender()?.to_string(),
                path: header.path()?.to_owned().into(),
            };
            Some((node, *on != 0))
        }
        _ => None,
    }
}

/// What a node of a window lies in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Within {
    /// The window's own controls.
    Window,
    /// What another process draws in the window, as a web view's does, above its page.
    Embedded,
    /// A page that is shown.
    Page,
}

impl Within {
    /// What a node in this holds, by its role and states.
    fn held(self, role: &str, states: States) -> Within {
        match is_shown_page(role, states) {
            true => Within::Page,
            false => self,
        }
    }

    /// The same for its child `child`, which may be another process's than `parent`.
    fn at(self, parent: &Node, child: &Node) -> Within {
        match self {
            Within::Window if child.bus != parent.bus => Within::Embedded,
            _ => self,
        }
    }
}

/// Whether a node of this role and with these states is shown. Web content in Gecko is VISIBLE but never
/// SHOWING; the document itself is SHOWING when its tab is the one on screen. So below a showing document
/// VISIBLE counts. What WebKitGTK has above its page never says that it shows (2.50, on the screen too): the page
/// does.
fn shows(role: &str, states: States, within: Within) -> bool {
    states.has(States::SHOWING)
        || match within {
            Within::Window => false,
            Within::Embedded => !role.starts_with("document"),
            Within::Page => states.has(States::VISIBLE),
        }
}

/// Whether a node is a page that is on the screen.
fn is_shown_page(role: &str, states: States) -> bool {
    role.starts_with("document") && states.has(States::SHOWING)
}

/// Whether a control is on the screen, from the role and states of itself and of all that holds it,
/// innermost first. A page's controls never say so themselves in Gecko, nor does a page in a page:
/// the outermost says it, while its tab is the one shown. `None` when some of it couldn't be read.
fn page_shows(above: impl Iterator<Item = Option<(String, States)>>) -> Option<bool> {
    let mut says = None;
    for read in above {
        let (role, states) = read?;
        if says.is_none() || role.starts_with("document") {
            says = Some(states.has(States::SHOWING));
        }
    }
    says
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_application_says_once_what_it_is_made_with() {
        let toolkits = Toolkits::default();
        let busy = || Err(Error::Thread(std::io::Error::other("no answer")));
        let told =
            |bus: &str, answer: Result<String>| toolkits.told(bus, "ToolkitName", || answer).ok();
        // Nothing is kept of one that didn't say.
        assert_eq!(told(":1.5", busy()), None);
        assert_eq!(told(":1.5", Ok(String::new())).as_deref(), Some(""));
        assert_eq!(told(":1.5", Ok("Gecko".into())).as_deref(), Some("Gecko"));
        assert_eq!(told(":1.5", busy()).as_deref(), Some("Gecko"));
        // Another application, or something else it says, is asked for.
        assert_eq!(told(":1.6", busy()), None);
        assert!(toolkits.told(":1.5", "Version", busy).is_err());
        // Nor is it kept of a name that may change hands.
        assert!(told("org.example.App", Ok("GTK".into())).is_some());
        assert_eq!(told("org.example.App", busy()), None);
    }

    #[test]
    fn what_an_application_shows_is_kept_until_it_hides_it() {
        let node = |bus: &str, n: usize| Node::new(bus, &format!("/{n}")).unwrap();
        let began = Instant::now();
        let at = |s: u64| began + Duration::from_secs(s);
        let mut seen = Shown::default();
        for (s, n) in [(1, 1), (2, 2), (3, 3), (4, 1)] {
            seen.showed(node(":1.7", n), true, at(s));
        }
        seen.showed(node(":1.8", 2), true, at(5));
        seen.hid(&node(":1.7", 2));
        let latest = [(node(":1.7", 1), at(4)), (node(":1.7", 3), at(3))];
        assert_eq!(seen.latest(":1.7"), latest);
        assert_eq!(seen.latest(":1.8"), [(node(":1.8", 2), at(5))]);
        assert_eq!(seen.latest(":1.9"), []);
        // One that shows more and more without a word of hiding it doesn't fill the memory. What may be
        // none goes first.
        seen.showed(node(":1.7", 99), false, at(6));
        for n in 100..200 {
            seen.showed(node(":1.7", n), n < 110, at(7));
        }
        let latest = seen.latest(":1.7");
        assert_eq!(latest.len(), MAX_SHOWN);
        assert_eq!(latest[0].0, node(":1.7", 199));
        assert!(latest.iter().any(|(n, _)| *n == node(":1.7", 1)));
        assert!(latest.iter().all(|(n, _)| *n != node(":1.7", 99)));
        for app in 0..100 {
            seen.showed(node(&format!(":2.{app}"), 1), true, at(8));
        }
        assert_eq!(seen.by_app.len(), MAX_SHOWING);
        assert_eq!(seen.latest(":1.7"), []);
    }

    #[test]
    fn the_count_of_an_application_is_its_own() {
        let node = |bus: &str, n: usize| Node::new(bus, &format!("/{n}")).unwrap();
        let watch = ShownWatch::default();
        let count = || watch.count(":1.7");
        let at = Instant::now();
        assert_eq!(count(), 0);
        watch.seen().showed(node(":1.7", 1), true, at);
        let one = count();
        assert_ne!(one, 0);
        // Another's menu, and something else that this one hid.
        watch.seen().showed(node(":1.8", 1), true, at);
        watch.seen().hid(&node(":1.7", 5));
        assert_eq!(count(), one);
        watch.seen().showed(node(":1.7", 2), true, at);
        let two = count();
        watch.seen().hid(&node(":1.7", 2));
        let three = count();
        assert!(one < two && two < three);
        // One closed and one opened is no count from before.
        watch.seen().hid(&node(":1.7", 1));
        assert_eq!(count(), 0);
        watch.seen().showed(node(":1.7", 1), true, at);
        assert!(count() > three);
    }

    #[test]
    fn only_the_menus_of_one_toolkit_are_kept() {
        let node = |bus: &str| Node::new(bus, "/1").unwrap();
        let mut sieve = Sieve::new("Qt", "popup menu");
        let says = |what: &'static str| move || Ok(what.to_owned());
        let busy = || {
            let timed_out = std::io::Error::from(std::io::ErrorKind::TimedOut);
            Err(Error::DBus(zbus::Error::InputOutput(timed_out.into())))
        };
        let gone = || Err(Error::DBus(zbus::Error::InvalidReply));
        let unasked = || -> Result<String> { panic!("asked") };
        assert_eq!(
            sieve.keeps(&node(":1.7"), says("qt"), says("popup menu")),
            Some(true)
        );
        // Its toolkit is asked once, and another's roles never.
        assert_eq!(
            sieve.keeps(&node(":1.7"), unasked, says("push button")),
            Some(false)
        );
        assert_eq!(
            sieve.keeps(&node(":1.8"), says("GTK"), unasked),
            Some(false)
        );
        assert_eq!(sieve.keeps(&node(":1.8"), unasked, unasked), Some(false));
        assert_eq!(sieve.keeps(&node(":1.7"), unasked, gone), Some(false));
        // One that is busy isn't asked again at once, and holds up no other.
        assert_eq!(sieve.keeps(&node(":1.7"), unasked, busy), None);
        assert_eq!(sieve.keeps(&node(":1.7"), unasked, unasked), None);
        assert_eq!(
            sieve.keeps(&node(":1.9"), says("Qt"), says("popup menu")),
            Some(true)
        );
    }

    #[test]
    fn what_an_action_does_ends_the_wait_for_its_answer() {
        let ms = Duration::from_millis;
        let timed_out = || {
            let timeout = std::io::Error::from(std::io::ErrorKind::TimedOut);
            Error::from(zbus::Error::from(timeout))
        };
        // How the wait ends, and how often it was asked whether something happened: with `answer`
        // after so many milliseconds, and something happening the `nth` time it is asked.
        let ends = |answer: Option<(u64, Result<bool>)>, nth: usize| {
            let (tell, answers) = mpsc::channel();
            let after = thread::spawn(move || match answer {
                Some((after, answer)) => {
                    thread::sleep(ms(after));
                    let _ = tell.send(answer);
                }
                // It is held until the wait is over.
                None => thread::sleep(ms(400)),
            });
            let mut asked = 0;
            let end = answer_unless(&answers, [ms(100), ms(5), ms(300)], &mut || {
                asked += 1;
                asked == nth
            });
            drop(answers);
            after.join().unwrap();
            (end, asked)
        };
        // An answer in time is all there is to it.
        assert!(matches!(ends(Some((0, Ok(true))), 1), (Ok(Some(true)), 0)));
        assert!(matches!(
            ends(Some((0, Ok(false))), 1),
            (Ok(Some(false)), 0)
        ));
        // None comes, as the dialog it opened is there.
        assert!(matches!(ends(None, 2), (Ok(None), 2)));
        // The call gave up before the dialog came.
        assert!(matches!(
            ends(Some((110, Err(timed_out()))), 9),
            (Ok(None), 9)
        ));
        // Nothing came of it: it isn't known what became of it.
        let (end, asked) = ends(Some((110, Err(timed_out()))), 0);
        assert!(end.unwrap_err().timed_out() && asked > 9);
        // A late answer still is one.
        assert!(matches!(ends(Some((150, Ok(true))), 0).0, Ok(Some(true))));
        // Another error isn't waited on.
        let gone = Error::from(zbus::Error::Failure("no such object".into()));
        assert!(matches!(ends(Some((0, Err(gone))), 1), (Err(_), 0)));
    }

    #[test]
    fn extents_overlap_or_not() {
        let window = Extents {
            x: 0,
            y: 0,
            width: 1000,
            height: 800,
        };
        let at = |x, y, width, height| Extents {
            x,
            y,
            width,
            height,
        };
        assert!(at(10, 10, 50, 20).overlaps(&window));
        assert!(at(-20, 790, 50, 20).overlaps(&window));
        assert!(!at(10, 800, 50, 20).overlaps(&window));
        assert!(!at(10, 5000, 50, 20).overlaps(&window));
        assert!(!at(1000, 10, 50, 20).overlaps(&window));
        // No place: never skipped.
        assert!(at(0, 9000, 0, 0).overlaps(&window));
    }

    #[test]
    fn a_reference_is_read_bare_or_in_a_variant() {
        let pair = Value::from(Structure::from((
            ":1.42",
            zbus::zvariant::ObjectPath::try_from("/org/a11y/atspi/accessible/7").unwrap(),
        )));
        let expected = Some((
            ":1.42".to_owned(),
            OwnedObjectPath::try_from("/org/a11y/atspi/accessible/7").unwrap(),
        ));
        assert_eq!(reference(&pair), expected);
        assert_eq!(reference(&Value::Value(Box::new(pair))), expected);
        assert_eq!(reference(&Value::from(7i32)), None);
    }

    #[test]
    fn the_null_reference_is_no_node() {
        let asked = Node::new(":1.42", "/org/a11y/atspi/accessible/root").unwrap();
        let path = |p: &str| OwnedObjectPath::try_from(p).unwrap();
        assert_eq!(
            referenced(":1.42".into(), path("/org/a11y/atspi/null"), &asked),
            None
        );
        assert_eq!(
            referenced(String::new(), path("/org/a11y/atspi/accessible/3"), &asked),
            Some(Node::new(":1.42", "/org/a11y/atspi/accessible/3").unwrap())
        );
        assert_eq!(
            referenced(":1.9".into(), path("/org/a11y/atspi/accessible/3"), &asked),
            Some(Node::new(":1.9", "/org/a11y/atspi/accessible/3").unwrap())
        );
    }

    #[test]
    fn only_application_scopes_link_processes() {
        let flatpak = "/user.slice/user-1000.slice/user@1000.service/app.slice/\
                       app-flatpak-org.gnome.Calculator-3005856150.scope";
        assert_eq!(app_scope(flatpak), Some(flatpak));
        assert!(app_scope("/user.slice/user-1000.slice/session-1.scope").is_none());
        assert!(app_scope("/user.slice/user-1000.slice/user@1000.service/app.slice").is_none());
        assert!(
            app_scope("/user.slice/user-1000.slice/user@1000.service/app.slice/skyarchd.service")
                .is_none()
        );
    }

    #[test]
    fn this_process_has_a_cgroup() {
        assert!(cgroup(std::process::id()).is_some_and(|c| c.starts_with('/')));
    }

    fn node(bus: &str, path: &str) -> Node {
        Node::new(bus, path).unwrap()
    }

    /// Parents as an application gives them: Firefox's root, two windows, a field in a page.
    fn firefox(here: &Node) -> Option<Node> {
        let parent = match here.path.as_str() {
            ROOT_PATH => return Some(node(REGISTRY, ROOT_PATH)),
            "/org/a11y/atspi/accessible/1" | "/org/a11y/atspi/accessible/2" => ROOT_PATH,
            "/org/a11y/atspi/accessible/10" => "/org/a11y/atspi/accessible/2",
            "/org/a11y/atspi/accessible/11" => "/org/a11y/atspi/accessible/10",
            "/org/a11y/atspi/accessible/12" => "/org/a11y/atspi/accessible/11",
            _ => return None,
        };
        Some(node(&here.bus, parent))
    }

    fn is_desktop(node: &Node) -> bool {
        node.bus == REGISTRY && node.is_app_root()
    }

    fn unknown(reached: &str) -> Place {
        Place::Unknown {
            reached: reached.into(),
        }
    }

    #[test]
    fn a_control_is_in_the_window_below_its_applications_root() {
        let place = |node: &Node| place_of(node, firefox, is_desktop);
        let field = node(":1.40", "/org/a11y/atspi/accessible/12");
        let window = node(":1.40", "/org/a11y/atspi/accessible/2");
        assert_eq!(place(&field), Place::In(window.clone()));
        // A window that takes focus itself is its own.
        assert_eq!(place(&window), Place::In(window));
        // The root is in no window.
        assert_eq!(place(&Node::app_root(":1.40")), unknown(":1.40"));
        // A parent that can't be read: unknown, not the last one read.
        let orphan = node(":1.40", "/org/a11y/atspi/accessible/99");
        assert_eq!(place(&orphan), unknown(":1.40"));
        // A chain that ends before the root (a node taken out of the tree).
        let detached = |here: &Node| {
            (here.path.as_str() == "/org/a11y/atspi/accessible/12")
                .then(|| node(":1.40", "/org/a11y/atspi/null"))
        };
        assert_eq!(place_of(&field, detached, is_desktop), unknown(":1.40"));
        // A loop.
        let looped = |here: &Node| Some(here.clone());
        assert_eq!(place_of(&field, looped, is_desktop), unknown(":1.40"));
    }

    #[test]
    fn a_node_of_another_tree_is_in_none_of_the_windows() {
        // GTK's own tree in Firefox: a panel, its frame, an application, the desktop.
        let gtk = |here: &Node| {
            Some(match here.path.as_str() {
                "/org/a11y/atspi/accessible/50" => node(&here.bus, "/org/a11y/atspi/accessible/51"),
                "/org/a11y/atspi/accessible/51" => node(&here.bus, "/org/a11y/atspi/accessible/52"),
                "/org/a11y/atspi/accessible/52" => Node::app_root(REGISTRY),
                _ => return None,
            })
        };
        let panel = node(":1.40", "/org/a11y/atspi/accessible/50");
        assert_eq!(place_of(&panel, gtk, is_desktop), Place::OtherTree);
        // Another application's root that isn't the desktop says nothing for sure.
        assert_eq!(place_of(&panel, gtk, |_| false), unknown(REGISTRY));
        // A WebKit page is in the window of the application that embeds it.
        let embedded = |here: &Node| {
            Some(match (here.bus.as_str(), here.path.as_str()) {
                (":1.60", "/web/1") => node(":1.60", "/web/root"),
                (":1.60", "/web/root") => node(":1.61", "/view"),
                (":1.61", "/view") => node(":1.61", "/window"),
                (":1.61", "/window") => Node::app_root(":1.61"),
                _ => return None,
            })
        };
        assert_eq!(
            place_of(&node(":1.60", "/web/1"), embedded, is_desktop),
            Place::In(node(":1.61", "/window"))
        );
        // Lost on the way, in the embedding application.
        let lost = |here: &Node| embedded(here).filter(|up| up.path.as_str() != "/window");
        assert_eq!(
            place_of(&node(":1.60", "/web/1"), lost, is_desktop),
            unknown(":1.61")
        );
    }

    #[test]
    fn focus_is_remembered_per_window() {
        let firefox = ":1.40";
        let user_window = node(firefox, "/org/a11y/atspi/accessible/1");
        let agent_window = node(firefox, "/org/a11y/atspi/accessible/2");
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let record = |seen: &mut Focused, path: &str, place, ms| {
            seen.record(node(firefox, path), place, at(ms));
        };
        let path = |f: Option<Focus>| f.map(|f| f.node.path.to_string());
        let mut seen = Focused::default();
        // The agent's window has a password field focused; the user goes into the other window.
        // Firefox then reports the field there, and a panel of GTK's own tree.
        record(
            &mut seen,
            "/org/a11y/atspi/accessible/20",
            Place::In(agent_window.clone()),
            0,
        );
        record(
            &mut seen,
            "/org/a11y/atspi/accessible/10",
            Place::In(user_window.clone()),
            5,
        );
        record(
            &mut seen,
            "/org/a11y/atspi/accessible/50",
            Place::OtherTree,
            6,
        );
        // The agent's window keeps its own, and the panel isn't taken for a control of either.
        assert_eq!(
            path(seen.in_frame(&agent_window)),
            Some("/org/a11y/atspi/accessible/20".into())
        );
        assert_eq!(
            path(seen.in_frame(&user_window)),
            Some("/org/a11y/atspi/accessible/10".into())
        );
        assert_eq!(
            path(seen.latest.clone()),
            Some("/org/a11y/atspi/accessible/10".into())
        );
        assert_eq!(
            path(seen.by_app.get(firefox).cloned()),
            Some("/org/a11y/atspi/accessible/10".into())
        );
        // Focus moves somewhere whose window can't be found: it may have been either.
        record(
            &mut seen,
            "/org/a11y/atspi/accessible/30",
            unknown(firefox),
            10,
        );
        assert!(seen.in_frame(&agent_window).is_none());
        assert!(seen.in_frame(&user_window).is_none());
        // Until focus is seen in the window again.
        record(
            &mut seen,
            "/org/a11y/atspi/accessible/21",
            Place::In(agent_window.clone()),
            15,
        );
        assert!(seen.in_frame(&agent_window).is_some());
        assert!(seen.in_frame(&user_window).is_none());
        // Another application's unknowns don't count, unless they were lost in this one.
        let other = node(":1.50", "/org/a11y/atspi/accessible/5");
        seen.record(other.clone(), unknown(":1.50"), at(20));
        assert!(seen.in_frame(&agent_window).is_some());
        seen.record(other, unknown(firefox), at(25));
        assert!(seen.in_frame(&agent_window).is_none());
    }

    #[test]
    fn what_another_application_says_of_a_window_isnt_its_own_word() {
        let window = node(":1.40", "/window");
        let start = Instant::now();
        let mut seen = Focused::default();
        assert_eq!(seen.by_its_own(&window).0, 0);
        let own = node(":1.40", "/name");
        seen.record(own.clone(), Place::In(window.clone()), start);
        // It names a node of the window's as its parent.
        let claims = node(":1.66", "/name");
        let later = start + Duration::from_millis(5);
        seen.record(claims.clone(), Place::In(window.clone()), later);
        assert_eq!(seen.in_frame(&window).unwrap().node, claims);
        let (count, focus) = seen.by_its_own(&window);
        assert_eq!((count, focus.unwrap().node), (1, own));
    }

    #[test]
    fn a_password_field_is_told_by_its_roles_number() {
        let editable = States(1 << States::EDITABLE);
        let role =
            |name: &str, states, number| role_in(name.into(), states, || Ok(number)).unwrap();
        // GTK 4's password entry, and Qt's, by name an ordinary field.
        assert_eq!(role("text box", editable, 40), PASSWORD);
        assert_eq!(role("text", editable, 40), PASSWORD);
        // Read only: still one.
        assert_eq!(role("text box", States(0), 40), PASSWORD);
        assert_eq!(role("text", editable, 61), "text");
        // Firefox names it, and a button isn't asked.
        let unasked = || -> Result<u32> { panic!("asked") };
        assert_eq!(
            role_in(PASSWORD.into(), editable, unasked).unwrap(),
            PASSWORD
        );
        assert_eq!(
            role_in("push button".into(), States(0), unasked).unwrap(),
            "push button"
        );
        // No answer: not read as an ordinary field.
        let silent = || Err(zbus::Error::Failure("no answer".into()).into());
        assert!(role_in("text box".into(), editable, silent).is_err());
    }

    #[test]
    fn disabled_is_told_for_every_toolkit() {
        let states = |bits: &[u32]| States(bits.iter().map(|bit| 1u64 << bit).sum());
        // GTK 4: a button of GNOME Calculator as read, and the same one disabled.
        assert!(!states(&[11, 24, 25, 30]).disabled());
        assert!(states(&[11, 25, 30]).disabled());
        // The others give both states or neither.
        assert!(!states(&[8, 11, 24, 25, 30]).disabled());
        assert!(states(&[25, 30]).disabled());
    }

    #[test]
    fn states_come_in_two_words() {
        let states = States::from_words(&[(1 << 12) | (1 << 25), 1 << (43 - 32)]);
        assert!(states.has(States::FOCUSED));
        assert!(states.has(States::SHOWING));
        assert!(states.has(43));
        assert!(!states.has(States::EDITABLE));
        assert_eq!(states.names(), ["focused", "showing"]);
        assert_eq!(States(1 << 30).names(), ["visible"]);
    }

    #[test]
    fn a_web_view_is_read_into_though_only_its_page_says_that_it_shows() {
        // As WebKitGTK has it, in a window on the screen and in a hidden one.
        let read = |view: bool, page: bool| {
            let nodes = [
                (":1.1", "frame", "/frame", true),
                (":1.1", "panel", "/panel", view),
                (":1.2", "filler", "/filler", false),
                (":1.2", "scroll pane", "/pane", false),
                (":1.2", "document web", "/page", page),
                (":1.2", "password text", "/field", true),
                (":1.2", "entry", "/hidden", false),
            ];
            let at = |node: &Node| {
                nodes
                    .iter()
                    .position(|n| n.2 == node.path.as_str())
                    .unwrap()
            };
            let info = |here: &Node, depth: usize| {
                let (_, role, _, shows) = nodes[at(here)];
                Ok(Info {
                    node: here.clone(),
                    depth,
                    role: role.into(),
                    name: String::new(),
                    states: States(u64::from(shows) << States::SHOWING),
                    extents: None,
                })
            };
            let children = |here: &Node| {
                let below = match at(here) {
                    4 => 5..7,
                    i @ 0..4 => i + 1..i + 2,
                    _ => 0..0,
                };
                Ok(nodes[below].iter().map(|n| node(n.0, n.2)).collect())
            };
            let walk = walk(&node(":1.1", "/frame"), Limits::default(), info, children);
            let roles = walk.nodes.into_iter().map(|n| n.role);
            roles.collect::<Vec<_>>()
        };
        let all = [
            "frame",
            "panel",
            "filler",
            "scroll pane",
            "document web",
            "password text",
        ];
        assert_eq!(read(true, true), all);
        // Another tab's page, and a view in a part of the window that isn't shown.
        assert_eq!(read(true, false), all[..4]);
        assert_eq!(read(false, true), all[..1]);
    }

    #[test]
    fn a_control_shows_while_its_outermost_page_does() {
        let on = |role: &str, showing: bool| {
            let states = if showing { 1 << States::SHOWING } else { 0 };
            Some((role.to_owned(), States(states)))
        };
        let shows = |above: &[Option<(String, States)>]| page_shows(above.iter().cloned());
        // As Firefox has it: only the page says so, and only while its tab is the one shown.
        let page = |showing| {
            [
                on("entry", false),
                on("section", false),
                on("document web", showing),
                on("internal frame", true),
                on("frame", true),
            ]
        };
        assert_eq!(shows(&page(true)), Some(true));
        assert_eq!(shows(&page(false)), Some(false));
        // A field for a card's number in a page of its own inside.
        let inside = |showing| {
            [
                &[on("entry", false), on("document web", false)],
                &page(showing)[1..],
            ]
            .concat()
        };
        assert_eq!(shows(&inside(true)), Some(true));
        assert_eq!(shows(&inside(false)), Some(false));
        // No page: it says so itself.
        assert_eq!(shows(&[on("text", true), on("frame", true)]), Some(true));
        assert_eq!(shows(&[on("text", false), on("frame", true)]), Some(false));
        // What can't be read may be a page that isn't shown.
        assert_eq!(shows(&[on("entry", true), None]), None);
        assert_eq!(shows(&[]), None);
    }

    #[test]
    fn each_toolkit_is_given_the_length_it_expects() {
        let text = "łódź → ";
        assert_eq!(Counts::of(Some("GTK")).passed(text), 12);
        assert_eq!(Counts::of(Some("gtk")).passed("łódź"), 7);
        assert_eq!(Counts::of(None).passed(text), 12);
        assert_eq!(Counts::of(Some("Qt")).passed(text), 7);
        assert_eq!(Counts::of(Some("Qt")).passed("a🦀"), 3);
    }

    #[test]
    fn places_are_as_the_toolkit_counts_them() {
        assert_eq!(Counts::Characters.length("a🦀b"), 3);
        assert_eq!(Counts::Characters.split("a🦀b", 2), Some(("a🦀", "b")));
        assert_eq!(Counts::Qt.length("a🦀b"), 4);
        assert_eq!(Counts::Qt.split("a🦀b", 3), Some(("a🦀", "b")));
        assert_eq!(Counts::Qt.split("a🦀b", 2), None);
        assert_eq!(Counts::Gecko.length("a🦀b"), 4);
        assert_eq!(
            Counts::Gecko.split("a🦀\u{feff}b", 3),
            Some(("a🦀\u{feff}", "b"))
        );
        assert_eq!(Counts::Qt.split("ab", 2), Some(("ab", "")));
        assert_eq!(Counts::Qt.split("ab", 3), None);
    }
}
