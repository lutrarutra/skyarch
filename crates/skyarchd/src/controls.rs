//! The focused window's controls, from the accessibility tree, numbered for the model.
//!
//! The model picks what to click from this list by number when there is one: in the M0 timing
//! spike (docs/reports/model-timing.md) that was right 21 times in 21, against 15 for a position
//! on the screenshot, and much faster. Windows without a tree (terminals, games) have no list,
//! and the model gives a position instead.
//!
//! Next to the controls, the text the window shows ([`Controls::text`]): labels, headings, page
//! paragraphs, a calculator's result, so the model can read what its actions did. Never what is in
//! an editable field, which may be what the user typed.
//!
//! A picked control is used the way a screen reader uses it ([`activate`]): its own action, or
//! keyboard focus for a text field, with no pointer and no coordinates (docs/reports/
//! at-spi-actions.md). Where that can't be done, the agent clicks its middle instead.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use skyarch_a11y::{A11y, Extents, Focus, FocusWatch, Info, Limits, Node, PASSWORD, States, Walk};
use skyarch_hypr::{Address, Instance, Window};
use skyarch_tools::{Action, Point};
use skyarch_wayland::KeyCombo;

use crate::compared::{amounts, title, without_times};
use crate::menus;

/// Roles that take a click even when they can't take keyboard focus (Firefox's toolbar buttons).
const CLICKABLE: [&str; 11] = [
    "button",
    "push button",
    "toggle button",
    "check box",
    "radio button",
    "combo box",
    "link",
    "menu item",
    "page tab",
    // GTK 4's name for it. Of a row of tabs only the one shown takes the focus, as the arrows go on from there.
    "tab",
    "entry",
];

/// Whether a text field holds one line, where what is typed takes the place of its text. Gecko
/// says so (SINGLE_LINE); Qt and GTK 4 only mark the other kind (MULTI_LINE), so a field of theirs
/// counts when it says neither and is a field by its role (not a page's editable section).
pub fn one_line(info: &Info) -> bool {
    if !info.states.has(States::EDITABLE) {
        return false;
    }
    info.states.has(States::SINGLE_LINE)
        || (!info.states.has(States::MULTI_LINE) && FIELD_ROLES.contains(&info.role.as_str()))
}

/// Roles of a text field (Qt's line edit is `text`, GTK 4's entry `text box`).
pub const FIELD_ROLES: [&str; 7] = [
    "text",
    "text box",
    "search box",
    "entry",
    PASSWORD,
    "combo box",
    "spin button",
];

/// Whether a control can't be used now. Chromium says of a text field that is only to be read what
/// others say of a disabled one, but its text can be selected and copied: it isn't one.
pub fn disabled(info: &Info) -> bool {
    let role = info.role.as_str();
    let to_read = info.states.has(States::READ_ONLY)
        && (FIELD_ROLES.contains(&role) || role.contains("text"));
    info.states.disabled() && !to_read
}

/// Roles that hold the window's or a page's controls, and take keyboard focus, but do nothing
/// when used themselves: a click on the page is no step toward anything.
pub const CONTAINERS: [&str; 5] = [
    "frame",
    "internal frame",
    "document web",
    "document frame",
    "scroll pane",
];

/// Action names that mean "use this control", in every toolkit tested: GTK (`click`), Gecko
/// (`press`, `jump`, `switch`, `activate`, `clickAncestor`), Qt (`Press`, `Toggle`, `Show Menu`)
/// and Chromium (`press`, `open`, `select`, `check`, `uncheck`, `doDefault`). Compared ignoring
/// case. A control's first action is carried out only if it is one of these: GTK 4 gives a text
/// box `buffer.delete-line` first, and a label `clipboard.copy`.
const ACTIVATING: [&str; 13] = [
    "click",
    "press",
    "activate",
    "jump",
    "switch",
    "open",
    "select",
    "toggle",
    "check",
    "uncheck",
    "show menu",
    "dodefault",
    "clickancestor",
];

/// Roles whose name or text is something the window shows to be read.
const TEXT_ROLES: [&str; 12] = [
    "label",
    "static",
    "heading",
    "paragraph",
    "text",
    "caption",
    "status bar",
    "block quote",
    "list item",
    "table cell",
    "cell",
    "description value",
];

/// The most text read from a window, in characters (a few hundred tokens), and from one node.
const TEXT_BUDGET: usize = 2000;
const LINE_BUDGET: usize = 300;

/// How long a text field may take to report the focus it was given.
const FOCUS_WAIT: Duration = Duration::from_millis(300);

/// A walk stops here; a window with more is read in part (what comes first in the tree).
const MAX_NODES: usize = 2000;
const MAX_TIME: Duration = Duration::from_millis(1500);

/// The limits of reading all a window shows, to rule out a password field.
const WHOLE: Limits = Limits {
    depth: 100,
    nodes: 5000,
    time: Duration::from_secs(2),
    showing_only: true,
    clip: None,
    closed: &[],
};

/// A control the model can pick.
#[derive(Debug, Clone)]
pub struct Control {
    /// Where it is on the accessibility bus, to act on it.
    pub node: Node,
    pub role: String,
    pub name: String,
    pub focused: bool,
    pub editable: bool,
    /// Whether it can't be used now (greyed out).
    pub disabled: bool,
    /// On or open: checked, pressed, selected or expanded, in words, for the model.
    pub on: Vec<&'static str>,
    /// Where it is on screen, in layout coordinates: x, y, width, height. Of an item of a shut menu,
    /// where the entry is that the menu opens at.
    pub rect: [i32; 4],
    /// The menus it is in, where they matter to use it.
    pub menu: Option<menus::Place>,
    /// It is in a popup that its application gives no true place of ([`menus::astray`]): `rect` is then what
    /// that hangs at.
    pub astray: bool,
    /// Its application tells only roughly where it is ([`menus::exact_places`]): another control may be
    /// drawn at `rect`.
    pub rough: bool,
}

/// How far from the place that is told of it a control may be drawn, in layout pixels, where that is only
/// rough. No bound: it is as much as the padding and the borders of all that holds the control, which the tree
/// doesn't tell. The most measured is 33.
pub const ROUGHLY: i32 = 48;
/// The same the other way: what holds a control starts further right and down than told by its padding, and
/// left and up only where GTK counts the place of a stack's page twice, by less.
const BACK: i32 = 16;

impl Control {
    /// The control `info` reads, at `rect` in layout coordinates.
    pub fn of(info: &Info, rect: [i32; 4]) -> Control {
        Control {
            node: info.node.clone(),
            role: info.role.clone(),
            name: info.name.clone(),
            focused: info.states.has(States::FOCUSED),
            editable: info.states.has(States::EDITABLE),
            disabled: disabled(info),
            on: on(info.states),
            rect,
            menu: None,
            astray: false,
            rough: false,
        }
    }

    /// The action that uses it.
    pub fn activate(&self) -> Action {
        Action::Activate {
            control: self.describe(),
            at: self.center(),
        }
    }

    /// Whether it is an item of a menu that isn't open.
    pub fn in_shut_menu(&self) -> bool {
        self.menu
            .as_ref()
            .is_some_and(|place| place.used != menus::Used::Open)
    }

    /// Whether [`Control::rect`] is where it is itself.
    pub fn has_place(&self) -> bool {
        !self.rough && self.has_rough_place()
    }

    /// Whether [`Control::rect`] is at least about where it is itself.
    pub fn has_rough_place(&self) -> bool {
        !self.astray && !self.in_shut_menu()
    }

    /// The middle of it, where a click goes.
    pub fn center(&self) -> Point {
        let [x, y, w, h] = self.rect;
        Point {
            x: x + w / 2,
            y: y + h / 2,
        }
    }

    /// The control in a few words: `button "Reload"`, `menu item "Save" in the menu "File"`.
    pub fn describe(&self) -> String {
        let place = self.menu.as_ref().map(menus::Place::told);
        let place = place.unwrap_or_default();
        if self.name.is_empty() {
            format!("{}{place}", self.role)
        } else {
            format!("{} {:?}{place}", self.role, self.name)
        }
    }

    /// Its line in the model's list, numbered from 1.
    pub fn line(&self, number: usize) -> String {
        let mut line = format!("[{number}] {}", self.describe());
        if self.focused {
            line += " (focused)";
        }
        if self.editable {
            line += " (editable)";
        }
        if self.disabled {
            line += " (disabled)";
        }
        for state in &self.on {
            line += &format!(" ({state})");
        }
        line
    }
}

/// The controls of a window, as read.
#[derive(Debug, Clone)]
pub struct Controls {
    pub list: Vec<Control>,
    /// The text the window shows, in tree order (roughly reading order), one line per node.
    pub text: Vec<String>,
    /// Whether the window shows more text than was read.
    pub more_text: bool,
    /// Nodes read, and how long it took.
    pub nodes: usize,
    pub took: Duration,
    /// What to tell whoever types here first, if its text wouldn't get into a field as it is
    /// ([`Controls::where_to_type`]).
    pub to_type: Option<String>,
    /// Whether a limit cut the walk short.
    pub truncated: bool,
    /// Every node read, in tree order: what stands around a control ([`around`]).
    pub walked: Vec<Info>,
}

/// The most fields [`Controls::where_to_type`] names.
const FIELDS_NAMED: usize = 6;

impl Controls {
    /// What to do before typing in a window whose keyboard focus isn't known: which of the first
    /// `shown` controls take text, by their numbers; none is named when a field lies beyond those.
    /// `masked` says whether a field shows a mask in place of its text. `None` when none of the shown
    /// ones takes text.
    pub fn where_to_type(&self, shown: usize, masked: impl Fn(&Node) -> bool) -> Option<String> {
        let mut secret = self.has_password();
        let mut fields = self.text_fields();
        if fields.len() <= FIELDS_NAMED {
            fields.retain(|(_, control, _)| {
                let hides = masked(&control.node);
                secret |= hides;
                !hides
            });
        }
        let beyond = fields.iter().any(|(number, ..)| *number > shown);
        let named: Vec<String> = fields
            .iter()
            .filter(|(number, ..)| *number <= shown)
            .map(|(number, _, at)| {
                let lines = at.is_some_and(|i| self.walked[i].states.has(States::MULTI_LINE));
                let lines = if lines { " (several lines)" } else { "" };
                format!("[{number}]{lines}")
            })
            .collect();
        let which = match &named[..] {
            [] => return None,
            // There may be more of them than were read, or there are more than are shown.
            _ if self.truncated || beyond => String::new(),
            [one] if secret => format!(": {one} is the only one that isn't for a password"),
            [one] => format!(": {one} is the only one"),
            [first @ .., last] if named.len() <= FIELDS_NAMED => {
                format!(": {} or {last}", first.join(", "))
            }
            _ => String::new(),
        };
        Some(format!(
            "It isn't known which control has the keyboard focus here, as this window isn't the \
             active one. To type, first click the text field it is for, then type{which}."
        ))
    }

    fn has_password(&self) -> bool {
        self.walked.iter().any(|info| info.role == PASSWORD)
    }

    /// Whether the window surely has a single text field, and none for a password: text for the window can only
    /// be meant for that one.
    pub fn has_one_field(&self, masked: impl Fn(&Node) -> bool) -> bool {
        let fields = self.text_fields();
        let one = matches!(&fields[..], [(_, field, _)] if !masked(&field.node));
        one && !self.truncated && !self.has_password()
    }

    /// Where the text fields are, those for a password too: where a click for each goes.
    pub fn field_places(&self) -> Vec<Point> {
        let fields = self
            .list
            .iter()
            .filter(|c| (c.editable || c.role == PASSWORD) && !c.disabled && c.has_rough_place());
        fields.map(Control::center).collect()
    }

    /// Whether the window surely has nothing to type in.
    pub fn has_no_field(&self) -> bool {
        !self.truncated && !self.has_password() && self.text_fields().is_empty()
    }

    /// The controls that take text, but for password fields: with their numbers, and where they are among what
    /// was read.
    fn text_fields(&self) -> Vec<(usize, &Control, Option<usize>)> {
        let place = |control: &Control| self.walked.iter().position(|i| i.node == control.node);
        let list = self.list.iter().enumerate();
        let fields: Vec<(usize, &Control, Option<usize>)> = list
            .filter(|(_, c)| c.editable && !c.disabled && c.role != PASSWORD)
            .map(|(i, c)| (i + 1, c, place(c)))
            .collect();
        // Of a field within another there is one: the entry of a combo box, and the whole of a text
        // whose parts can be edited too.
        let holds = |outer: Option<usize>, inner: Option<usize>| {
            let inside = |(o, i)| i > o && i < end(&self.walked, o);
            outer.zip(inner).is_some_and(inside)
        };
        let combo = |c: &Control| c.role == "combo box";
        let outermost = |(_, control, at): &&(usize, &Control, Option<usize>)| {
            !fields.iter().any(|(_, other, there)| match combo(control) {
                true => holds(*at, *there),
                false => holds(*there, *at) && !combo(other),
            })
        };
        fields.iter().filter(outermost).copied().collect()
    }
}

/// Why the control that keys sent to a window reach isn't known, the worst first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unsure {
    /// It may be a password field: the window shows one, or couldn't be read completely.
    MaybePassword,
    /// The window was read completely, and shows no password field.
    Untold,
    /// Its application has no accessibility tree.
    NoTree,
}

/// The control keys reach, or what is known of it when it isn't known.
type Reached = Result<(Focus, Info), Unsure>;

/// How long the focus a click gives may take to be reported.
pub const CLICK_WAIT: Duration = Duration::from_millis(300);
/// How long a key may take to move the focus, before what gets the next one is read. skyarch's own
/// agent waits for the screen after a key; a harness may have its next call waiting already.
const KEY_LANDS: Duration = Duration::from_millis(300);
/// How long after a click what has the focus may still be what had it before.
const CLICK_LANDS: Duration = Duration::from_secs(2);
/// How long a reading of the focus counts while nothing is known to have changed: the steps of one
/// action (whether it can be typed, the policy, what is replaced) go by the same one.
const READING_LASTS: Duration = Duration::from_secs(1);

/// The last click that may have been in a window.
#[derive(Debug, Clone)]
struct Clicked {
    /// Before it was sent.
    at: Instant,
    /// The request it was made for: to another one the window is new.
    by: Option<u32>,
    /// Where, in the window's coordinates.
    on: Option<(i32, i32)>,
    /// The application tells only roughly where its controls are, so that `on` doesn't tell which it was.
    rough: bool,
    /// The control it was to give the focus to through the accessibility tree.
    given: Option<Node>,
    /// The text field it was for, picked by its number and clicked with the pointer, as it was then: whether
    /// that got the focus only the application can tell.
    picked: Option<Info>,
    /// Whether the application showed then that the control took it: it hadn't the focus before, and
    /// had it after.
    confirmed: bool,
    /// Keys or text were sent there since, which a page may answer by moving the focus on.
    typed: bool,
    /// The person was asked since, which was a while ago, or the window was asked what has the focus and
    /// didn't say.
    asked: bool,
    /// The active window showed that a control got its focus from the click, before anything was
    /// sent: what it says of the focus from then on isn't from before the click.
    landed: bool,
    /// The text of the field it gave the focus to, then: typing replaces it.
    held: Option<Held>,
}

/// A text as it was, to tell whether it changed: its length, and a hash that says nothing outside
/// this process. Never written anywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Held {
    chars: usize,
    hash: u64,
}

impl Clicked {
    /// Whether the click gave `focus` its focus: it was reported since, or the click was on it.
    fn gave(&self, focus: &Focus, info: &Info) -> bool {
        let on_it = !self.rough
            && self.on.is_some_and(|(x, y)| {
                info.extents
                    .is_some_and(|e| e.width > 0 && e.height > 0 && covers(Some(e), x, y))
            });
        focus.at.is_some_and(|at| at >= self.at) || on_it
    }

    /// Whether that is enough beside a password field: only for a moment, as the page may move the
    /// focus on by itself, and tells nothing of it while its window isn't the active one.
    /// There only the application's own report says that the click gave it.
    fn proves(&self, focus: &Focus, info: &Info, has_keyboard: bool) -> bool {
        let reported = focus.at.is_some_and(|at| at >= self.at);
        self.fresh() && !self.typed && (reported || (has_keyboard && self.gave(focus, info)))
    }

    fn fresh(&self) -> bool {
        !self.asked && self.at.elapsed() < CLICK_LANDS
    }

    /// Whether what has the focus may still be what had it before.
    fn landing(&self) -> bool {
        self.given.is_none() && !self.landed && self.fresh()
    }

    /// Whether the agent gave `node` the focus through the tree, the application showed that it took
    /// it, and nothing was sent since. `node` is given it again right before it gets its input
    /// ([`KeyFocus::refocus`]).
    fn holds(&self, node: &Node) -> bool {
        self.confirmed && !self.typed && self.given.as_ref() == Some(node)
    }

    /// Whether `node` is the control the agent picked, and still what its keys and text are meant
    /// for: the active window tells itself where they go once something was sent there.
    fn meant(&self, node: &Node, has_keyboard: bool) -> bool {
        self.given.as_ref() == Some(node) && !(has_keyboard && self.typed)
    }
}

/// What an action other than a click may do to the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Touches {
    /// It uses neither a window nor the keyboard.
    Nothing,
    /// Nothing but what has the focus in the window it is done in.
    Here(Sends),
    /// Any window: one may open in place of what a window showed, as a tab does.
    Anything,
}

impl Touches {
    /// `in_text`: whether it goes to a text field. What isn't known here to leave the other windows
    /// alone may touch them all: a new kind of action has to be added to compile.
    fn of(action: &Action, in_text: bool) -> Touches {
        match action {
            Action::Type { text } if text.contains('\n') => Touches::Anything,
            Action::Type { text } if text.contains('\t') => Touches::Here(Sends::Moves),
            Action::Type { .. } => Touches::Here(Sends::Text),
            Action::Key { combos } => {
                let combos: Option<Vec<KeyCombo>> = combos.iter().map(|c| c.parse().ok()).collect();
                let Some(combos) = combos else {
                    return Touches::Anything;
                };
                let goes_on = |c: &KeyCombo| ONLY_MOVE.iter().any(|k| k.parse() == Ok(*c));
                if !combos.iter().any(|c| may_move(*c, in_text)) {
                    let types = combos.iter().any(KeyCombo::types_a_character);
                    Touches::Here(if types { Sends::Text } else { Sends::Stays })
                } else if combos.iter().all(|c| goes_on(c) || !may_move(*c, in_text)) {
                    Touches::Here(Sends::Moves)
                } else {
                    Touches::Anything
                }
            }
            // The window it goes on in, a setting, a file: what has the focus in each stays as it
            // is.
            Action::Move { .. }
            | Action::Focus { .. }
            | Action::Workspace { .. }
            | Action::Arrange(_)
            | Action::Set { .. }
            | Action::Revert
            | Action::SaveSkill { .. }
            | Action::Install { .. }
            | Action::InstallScript { .. }
            | Action::Remove { .. }
            | Action::Upgrade
            | Action::Run { .. }
            | Action::Develop { .. } => Touches::Nothing,
            Action::Click { .. }
            | Action::Drag { .. }
            | Action::Activate { .. }
            | Action::Close { .. }
            | Action::Launch { .. }
            | Action::Open { .. }
            | Action::Tool { .. } => Touches::Anything,
        }
    }
}

/// What is sent to the control with the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sends {
    /// Keys that surely don't move the focus.
    Stays,
    /// Text, and nothing else.
    Text,
    /// A key that may move the focus.
    Moves,
}

/// Whether a key may move the focus, from a text field (`in_text`) or from anything else.
pub fn may_move(combo: KeyCombo, in_text: bool) -> bool {
    let among = |keys: &[&str]| keys.iter().any(|k| k.parse() == Ok(combo));
    let edits = in_text && (combo.types_a_character() || among(&STAYS_IN_TEXT));
    !edits && !among(&STAYS)
}

impl Edited {
    /// Whether a click `on` this place in the window may have been in the field.
    fn clicked_at(&self, on: Option<(i32, i32)>) -> bool {
        let extents = self.field.as_ref().and_then(|(_, extents)| *extents);
        on.is_none_or(|(x, y)| covers(extents, x, y))
    }
}

/// Whether, after `action`, the next text goes in at the caret of the field it was done in: after
/// text, and keys that edit or place the caret. Not after a key that goes to another field, sends
/// what is there or selects all of it. `None` for what changes nothing of that.
fn edited_by(action: &Action) -> Option<bool> {
    match action {
        Action::Type { text } => Some(!text.contains(['\n', '\t'])),
        Action::Key { combos } => combos
            .iter()
            .filter_map(|c| c.parse::<KeyCombo>().ok())
            .filter_map(|combo| {
                let among = |keys: &[&str]| keys.iter().any(|k| k.parse() == Ok(combo));
                if among(&ENTERS) {
                    Some(false)
                } else {
                    let edits = combo.types_a_character()
                        || among(&STAYS_IN_TEXT)
                        || among(&ARROWS)
                        || among(&PLACES_CARET);
                    edits.then_some(true)
                }
            })
            .next_back(),
        _ => None,
    }
}

/// Whether `action` is to choose what gets the text and keys after it: when it wasn't done, they
/// would go to what had the focus before. Text with a tab or Enter in it is for the field that has
/// the focus, and refused as a whole: what is typed instead is for that one too.
pub fn chooses_focus(action: &Action) -> bool {
    match action {
        Action::Key { combos } => combos
            .iter()
            .any(|c| c.parse().map_or(true, |combo| may_move(combo, true))),
        Action::Click { .. }
        | Action::Activate { .. }
        | Action::Focus { .. }
        | Action::Close { .. }
        | Action::Workspace { .. }
        | Action::Launch { .. }
        | Action::Open { .. } => true,
        Action::Type { .. }
        | Action::Move { .. }
        | Action::Drag { .. }
        | Action::Arrange(_)
        | Action::Set { .. }
        | Action::Revert
        | Action::Tool { .. }
        | Action::SaveSkill { .. }
        | Action::Install { .. }
        | Action::InstallScript { .. }
        | Action::Remove { .. }
        | Action::Upgrade
        | Action::Run { .. }
        | Action::Develop { .. } => false,
    }
}

/// Whether `action` presses arrows, and else only keys that stay in a text field.
fn only_arrows(action: &Action) -> bool {
    let Action::Key { combos } = action else {
        return false;
    };
    combos.iter().all(|c| {
        c.parse::<KeyCombo>().is_ok_and(|combo| {
            !may_move(combo, true) || ARROWS.iter().any(|k| k.parse() == Ok(combo))
        })
    })
}

const ARROWS: [&str; 4] = ["up", "down", "left", "right"];
/// Keys after which text takes the place of what a field of one line holds: another field, a new
/// text after the one that was sent, or all of it selected.
const ENTERS: [&str; 4] = ["tab", "shift+tab", "enter", "ctrl+a"];
/// More keys that place the caret, select a part or change the text.
const PLACES_CARET: [&str; 13] = [
    "home",
    "end",
    "ctrl+left",
    "ctrl+right",
    "ctrl+home",
    "ctrl+end",
    "shift+up",
    "shift+down",
    "ctrl+shift+left",
    "ctrl+shift+right",
    "ctrl+z",
    "ctrl+shift+z",
    "ctrl+y",
];

/// Keys that go to another control of the window and do nothing else.
const ONLY_MOVE: [&str; 6] = ["tab", "shift+tab", "up", "down", "left", "right"];
/// Keys that scroll or copy, wherever they go.
const STAYS: [&str; 6] = ["pageup", "pagedown", "home", "end", "ctrl+a", "ctrl+c"];
/// Keys that edit a field's text or move in it, but for the arrows: GTK goes on to the next control
/// at the end of a field.
const STAYS_IN_TEXT: [&str; 10] = [
    "backspace",
    "delete",
    "shift+home",
    "shift+end",
    "shift+left",
    "shift+right",
    "ctrl+x",
    "ctrl+v",
    "ctrl+backspace",
    "ctrl+delete",
];

/// What the focus was read for, and as.
#[derive(Debug, Clone)]
struct Reading {
    window: Address,
    title: String,
    has_keyboard: bool,
    /// How many focus events there had been.
    count: u64,
    at: Instant,
    /// The agent acted since: what it acted on, but not what is there now.
    spent: bool,
    reached: Reached,
    /// The control the agent picked, if its keys and text are still meant for that one: the control
    /// reached, or what they would go to if it has the focus as it should, which isn't sure.
    given: Option<Info>,
    /// The text field the agent clicked by its number ([`Clicked::picked`]), where it isn't known what has the
    /// focus.
    picked: Option<Info>,
    /// A control was reached, but a key that may have moved the focus on was sent there since, and
    /// the window isn't the active one, so nothing would tell.
    moved_on: bool,
    /// It is known only as the window told it when it was asked ([`KeyFocus::ask`]).
    by_answer: bool,
}

impl Reading {
    /// The control the agent picked, whichever way.
    fn meant(&self) -> Option<&Info> {
        self.given.as_ref().or(self.picked.as_ref())
    }

    /// Whether it still tells where keys to `window` go: nothing is known to have changed.
    fn holds(&self, window: &Window, has_keyboard: bool, count: u64) -> bool {
        !self.spent
            && self.at.elapsed() < READING_LASTS
            && (self.window, &self.title, self.has_keyboard, self.count)
                == (window.address, &window.title, has_keyboard, count)
    }
}

/// Where keys go in the agent's window: what applications report ([`FocusWatch`]), with what the
/// agent did itself.
#[derive(Debug)]
pub struct KeyFocus {
    watch: FocusWatch,
    /// What the agent did in each window. One that isn't here was opened since the last action that
    /// may have touched any window, or nothing was done yet.
    done: Mutex<HashMap<Address, Done>>,
    /// As it was before the last click, which touches the other windows only if it does more than
    /// give the focus.
    before_click: Mutex<HashMap<Address, Done>>,
    /// When keys were last sent.
    pressed: Mutex<Option<Instant>>,
    /// The windows a request was told to pick a control in, with the controls that didn't take the
    /// focus: until it has acted there on a control that is known, the person is asked instead.
    turned_back: Mutex<TurnedBack>,
    /// The field in each window that the agent has typed or moved the caret in since it was entered.
    edited: Mutex<HashMap<Address, Edited>>,
    /// The fields a request was told of that their text had changed.
    told_changed: Mutex<TurnedBack>,
    /// What [`Held`] hashes with.
    hasher: RandomState,
    readings: Mutex<HashMap<Address, Reading>>,
    /// The windows that were asked what has the focus ([`KeyFocus::ask`]), as long as nothing was done since.
    asked: Mutex<HashMap<Address, Asked>>,
    /// What the windows that were asked may still have to say of earlier keys.
    heard: Mutex<HashMap<Address, Heard>>,
    /// How often a click of a request's for a field gave the focus to what is beside it.
    beside: Mutex<HashMap<ClickedFor, usize>>,
    /// The last click in each window that was made by its place alone.
    strayed: Mutex<HashMap<Address, Stray>>,
    /// What a request chose to type into in each window.
    chosen: Mutex<HashMap<Address, Chosen>>,
}

/// What request `by` chose to type into in a window. Kept through all that may move the focus: what has it is
/// held against this.
#[derive(Debug, Clone)]
struct Chosen {
    by: Option<u32>,
    choice: Choice,
}

/// How a request chose it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// It picked this field by its number, or typed in it.
    Field(Node),
    /// It clicked at a place, and pressed nothing since that may move the focus: whatever that gave it to.
    Click,
    /// Not at all: it moved the focus on without having seen from where.
    Blind,
}

/// Where text for a window would go, held against what its request chose there.
#[derive(Debug, Clone)]
pub enum Goes {
    /// Where it chose.
    Chosen,
    /// To this control, which it didn't choose. `told`: the window said that it has the focus.
    Beside { control: Info, told: bool },
    /// It isn't known where.
    Unknown,
}

/// Whether `info` is something text is typed in.
pub fn takes_text(info: &Info) -> bool {
    info.states.has(States::EDITABLE) || info.role == PASSWORD
}

/// A click with the pointer by its place alone: whether it picked a field shows in what has the focus after it
/// ([`KeyFocus::unpicked`]). Kept apart from [`Clicked`], as a shortcut after it picks none either.
#[derive(Debug, Clone)]
struct Stray {
    /// Before it was sent.
    at: Instant,
    by: Option<u32>,
    /// Where, in the window's coordinates.
    on: (i32, i32),
    /// The application tells only roughly where its controls are.
    rough: bool,
    /// What had the focus before it, if that is known.
    before: Option<Node>,
    /// The window was the active one.
    active: bool,
    /// When a shortcut or a control that takes no text was last used there since, while it was the active one.
    acted: Option<Instant>,
    /// No field was picked there since.
    last: bool,
    /// The request was told that such a click picked no field, and nothing went into one since: the person is
    /// asked instead.
    told: bool,
}

impl Stray {
    /// Whether what the active window reported `at` came of the click, or of a shortcut or control used after it,
    /// as by coming soon after it: the field that had the focus before may have lost it and got it back. Any
    /// later report may only say that the window got the keyboard back.
    fn brought(&self, at: Instant) -> bool {
        let clicked = self.active.then_some(self.at);
        let since = [clicked, self.acted].into_iter().flatten();
        since
            .filter_map(|since| at.checked_duration_since(since))
            .any(|later| later <= CLICK_WAIT)
    }

    /// Whether the click may have been on `field`: a field that tells no place, or none it can be drawn at,
    /// may be anywhere.
    fn may_be_on(&self, field: &Info) -> bool {
        let Some(e) = field
            .extents
            .filter(|e| e.width >= LEAST && e.height >= LEAST)
        else {
            return true;
        };
        let (back, on) = if self.rough { (BACK, ROUGHLY) } else { (0, 0) };
        let (x, y) = self.on;
        (e.x - back..e.x + e.width + on).contains(&x)
            && (e.y - back..e.y + e.height + on).contains(&y)
    }
}

/// How wide and high a text field that is drawn is at least, in pixels.
const LEAST: i32 = 8;

/// Whether `action` puts text or a key into the control that has the focus: no shortcut of the window's
/// (Ctrl+S, Escape), and nothing after a tab, which goes on to another control.
pub fn goes_into_field(action: &Action) -> bool {
    match action {
        Action::Type { text } => !text.starts_with('\t'),
        Action::Key { combos } => {
            let among =
                |combo: &KeyCombo, keys: &[&str]| keys.iter().any(|k| k.parse() == Ok(*combo));
            combos
                .iter()
                .filter_map(|c| c.parse::<KeyCombo>().ok())
                .take_while(|combo| !among(combo, &TABS))
                .any(|combo| {
                    combo.types_a_character()
                        || among(&combo, &STAYS_IN_TEXT)
                        || among(&combo, &["enter"])
                })
        }
        _ => false,
    }
}

/// Whether `action` goes on to another control by a tab: that picks one.
fn tabs_on(action: &Action) -> bool {
    match action {
        Action::Type { text } => text.contains('\t'),
        Action::Key { combos } => combos.iter().any(|c| {
            c.parse::<KeyCombo>()
                .is_ok_and(|combo| TABS.iter().any(|k| k.parse() == Ok(combo)))
        }),
        _ => false,
    }
}

const TABS: [&str; 2] = ["tab", "shift+tab"];

/// A window was asked what has the focus in it.
#[derive(Debug, Clone)]
struct Asked {
    /// The accessible window.
    frame: Node,
    at: Instant,
    /// Whether it said so since.
    told: bool,
}

/// How much a window had told of its focus when it was asked last. For each key sent there it may tell once,
/// in their order, but late when its application is busy. So an answer is that to the last question only once
/// it has told more than was outstanding before that ([`KeyFocus::question`]).
#[derive(Debug, Clone, Default)]
struct Heard {
    frame: Option<Node>,
    /// How many keys it had been sent.
    sent: u64,
    /// How often it had told.
    told: u64,
    /// How many of those keys it may still tell of.
    late: u64,
}

impl Heard {
    /// How many keys it may still tell of, now that it was `sent` so many and `told` so often.
    fn late(&self, frame: &Node, sent: u64, told: u64) -> u64 {
        let told = match self.frame.as_ref().is_none_or(|before| before == frame) {
            true => told.saturating_sub(self.told),
            false => 0,
        };
        (self.late + sent.saturating_sub(self.sent)).saturating_sub(told)
    }
}

/// How a window is asked what has the focus.
pub struct Questions<'a> {
    /// Puts the keyboard on it for a moment ([`crate::desktop::Desktop::touch_keyboard`]), and says whether it
    /// could.
    pub touch: &'a dyn Fn() -> bool,
    /// How many times the keyboard was put on it so far.
    pub sent: &'a dyn Fn() -> u64,
    /// Whether the request still goes on.
    pub go_on: &'a dyn Fn() -> bool,
}

/// How many questions are asked for one answer at most. With as many outstanding, the application is waited for
/// first, until it is quiet, but not longer than this.
const MOST_ASKED: u64 = 4;
const QUIET_WITHIN: Duration = Duration::from_secs(2);
/// How old an answer may be when keys go by it.
const ANSWER_LASTS: Duration = Duration::from_millis(100);

impl Asked {
    /// Whether that was just now: later its page may have moved the focus on.
    fn lately(&self) -> bool {
        self.at.elapsed() < READING_LASTS
    }
}

/// Where the agent's next text goes in at the caret, instead of in place of what a field holds.
#[derive(Debug, Clone)]
pub struct Edited {
    /// To another request the field is new.
    by: Option<u32>,
    /// The field, and where it was; `None` when it wasn't known.
    field: Option<(Node, Option<Extents>)>,
}

/// The request, the window and the field of a click.
type ClickedFor = (Option<u32>, Address, Node);

/// By request and window: controls there that it was turned back for.
type TurnedBack = HashMap<(Option<u32>, Address), Vec<Node>>;

/// What the agent did in a window since it was known what has the focus there.
#[derive(Debug, Clone, Default)]
struct Done {
    /// Whether anything was sent, and if so whether it may have moved the focus. A window that
    /// isn't the active one doesn't say: Firefox reports nothing when it moves there, and the
    /// control from before still says it is focused.
    sent: Option<bool>,
    /// The last click that may have been there, unless something may have moved the focus since.
    clicked: Option<Clicked>,
}

impl Done {
    /// Something was done that may have changed all of the window.
    fn touched() -> Done {
        Done {
            sent: Some(true),
            clicked: None,
        }
    }
}

impl KeyFocus {
    pub fn new(watch: FocusWatch) -> KeyFocus {
        KeyFocus {
            watch,
            done: Mutex::default(),
            before_click: Mutex::default(),
            pressed: Mutex::default(),
            turned_back: Mutex::default(),
            edited: Mutex::default(),
            told_changed: Mutex::default(),
            hasher: RandomState::new(),
            readings: Mutex::default(),
            asked: Mutex::default(),
            heard: Mutex::default(),
            beside: Mutex::default(),
            strayed: Mutex::default(),
            chosen: Mutex::default(),
        }
    }

    /// The control keys sent to `window` would reach: the one that took focus last in that window,
    /// as its application reports it, else the one in it that says it is focused. `has_keyboard`
    /// says whether `window` has the user's keyboard focus: an application may report its control
    /// unfocused while another window has it, so only then must the control still say it is focused.
    ///
    /// The window matters because one application may have several: the user browsing in one
    /// Firefox window while the agent types in another. The last focus in the application is then
    /// the user's control, and the agent's keys would be judged, and checked, on the wrong one.
    ///
    /// Where the control isn't known the error says what it may be, never nothing: the policy has
    /// to judge that too. In a window with a password field the last one reported isn't enough
    /// ([`reach`]). Read once for an action: what was read counts until something changes. `by` is
    /// the request it is read for: only its own clicks are proof.
    pub fn reach(
        &self,
        bus: &A11y,
        hyprland: &Instance,
        window: &Window,
        has_keyboard: bool,
        by: Option<u32>,
    ) -> Reached {
        // Counted before reading: a focus reported meanwhile makes the reading old.
        let mut count = self.watch.count();
        if let Some(read) = lock(&self.readings).get(&window.address)
            && read.holds(window, has_keyboard, count)
        {
            return read.reached.clone();
        }
        let pressed = *lock(&self.pressed);
        if let Some(left) = pressed.and_then(|at| KEY_LANDS.checked_sub(at.elapsed())) {
            std::thread::sleep(left);
            count = self.watch.count();
        }
        let shown = |node: &Node| {
            let shown = bus.on_screen(node) == Some(true);
            shown.then(|| bus.info(node, 0).ok()).flatten()
        };
        self.read_as(window, has_keyboard, by, count, shown, |clicked, sent| {
            self.read(bus, hyprland, window, has_keyboard, clicked, sent)
        })
    }

    /// Reads the focus with `read`, from the agent's last click if that may be in `window` and
    /// whether anything was sent there since the focus was known, and keeps what came of it. `shown`
    /// reads a control that is on the screen.
    fn read_as(
        &self,
        window: &Window,
        has_keyboard: bool,
        by: Option<u32>,
        count: u64,
        shown: impl FnOnce(&Node) -> Option<Info>,
        read: impl FnOnce(Option<&Clicked>, bool) -> Reached,
    ) -> Reached {
        let done = lock(&self.done).get(&window.address).cloned();
        let Done { sent, clicked } = done.unwrap_or_default();
        let clicked = clicked.filter(|c| c.by == by);
        // The active window says itself what has it.
        let sent = sent.filter(|_| !has_keyboard);
        let mut reached = read(clicked.as_ref(), sent.is_some());
        if has_keyboard
            && reached.is_ok()
            && let Some(done) = lock(&self.done).get_mut(&window.address)
        {
            done.sent = None;
        }
        // What had the focus before the agent picked another field isn't what its text is for.
        if let (Ok((focus, info)), Some(clicked)) = (&reached, &clicked)
            && !has_keyboard
            && clicked.picked.is_some()
            && sent == Some(true)
            && !clicked.proves(focus, info, has_keyboard)
        {
            reached = Err(match info.role == PASSWORD {
                true => Unsure::MaybePassword,
                false => Unsure::Untold,
            });
        }
        let asked = self.asked_lately(window).filter(|asked| asked.told);
        let answers = |focus: &Focus| {
            let asked = asked.as_ref().filter(|_| !has_keyboard);
            asked
                .zip(focus.at)
                .is_some_and(|(asked, at)| at >= asked.at)
        };
        // An answer only confirms what the agent gave the focus through the tree. One that names something else
        // leaves that in doubt, as none would: it is given the focus again before it gets its input.
        if let (Ok((focus, _)), Some(given)) =
            (&reached, clicked.as_ref().and_then(|c| c.given.as_ref()))
            && answers(focus)
            && focus.node != *given
        {
            reached = Err(Unsure::MaybePassword);
        }
        let by_answer = reached.as_ref().is_ok_and(|(focus, _)| answers(focus));
        let mut picked = None;
        let (given, moved_on) = match &reached {
            Ok((focus, info)) => left_to_doubt(focus, info, clicked.as_ref(), has_keyboard, sent),
            // Not known, but meant.
            Err(_) => {
                let clicked = clicked.filter(|_| !has_keyboard);
                let given = clicked.as_ref().and_then(|c| c.given.clone());
                let by_click = clicked.and_then(|c| c.picked).map(|info| info.node);
                match (given, by_click) {
                    (Some(node), _) => (shown(&node), false),
                    (None, node) => {
                        picked = node.and_then(|node| shown(&node));
                        (None, false)
                    }
                }
            }
        };
        let reading = Reading {
            given,
            picked,
            moved_on,
            by_answer,
            window: window.address,
            title: window.title.clone(),
            has_keyboard,
            count,
            at: Instant::now(),
            spent: false,
            reached: reached.clone(),
        };
        lock(&self.readings).insert(window.address, reading);
        reached
    }

    /// The control in `window` the agent's last action was judged on, when it was one for the
    /// keyboard and the control was known.
    pub fn judged(&self, window: &Window) -> Option<(Focus, Info)> {
        self.last(window)
            .filter(|read| !read.moved_on)?
            .reached
            .ok()
    }

    /// Whether the focus in `window`, as last read, may have moved on since: text, and a key that
    /// uses what has the focus, then go to what isn't known.
    pub fn moved_on(&self, window: &Window) -> bool {
        self.last(window).is_some_and(|read| read.moved_on)
    }

    /// The control in `window` the agent picked and hasn't left since, though it can't be told
    /// whether it has the focus.
    pub fn doubted(&self, window: &Window) -> Option<Info> {
        self.last(window)
            .filter(|read| read.reached.is_err())?
            .meant()
            .cloned()
    }

    /// Whether the window has to say what has the focus in it for that to be sure: the agent picked a control and
    /// it can't be told whether that has it, or only the window's answer told, which doesn't last.
    pub fn needs_answer(&self, window: &Window) -> bool {
        self.doubted(window).is_some() || self.last(window).is_some_and(|read| read.by_answer)
    }

    /// Whether only a click with the pointer was to give `node` in `window` the focus, and nothing tells
    /// whether it did.
    pub fn only_clicked(&self, window: &Window, node: &Node) -> bool {
        self.last(window).is_some_and(|read| {
            read.given.is_none() && read.picked.is_some_and(|info| info.node == *node)
        })
    }

    /// The click just made in `window` was for its text field `field`, which the agent picked.
    pub fn picked(&self, window: &Window, field: Option<Info>) {
        let mut done = lock(&self.done);
        let done = done.get_mut(&window.address);
        if let Some(clicked) = done.and_then(|done| done.clicked.as_mut()) {
            clicked.picked = field;
        }
    }

    /// Has `window`, which isn't the active one, tell what has the focus. GTK 4 keeps the focus of such a window to itself until then
    /// (`gtk_window_root_set_focus`), and says it at once when its window becomes the active one. Whether it
    /// did; `None` when it can't be asked. Not done again while nothing was done since, for a moment, but
    /// `anew`.
    pub fn ask(
        &self,
        bus: &A11y,
        hyprland: &Instance,
        window: &Window,
        questions: &Questions<'_>,
        anew: bool,
    ) -> Option<bool> {
        if let Some(asked) = self.asked_lately(window).filter(|_| !anew) {
            return Some(asked.told);
        }
        let frame = frame(bus, hyprland, window)?;
        // What it says before the last key has done its work is of no use.
        let pressed = *lock(&self.pressed);
        if let Some(left) = pressed.and_then(|at| KEY_LANDS.checked_sub(at.elapsed())) {
            std::thread::sleep(left);
        }
        let at = Instant::now();
        let focus = self.question(window, &frame, questions, || bus.info(&frame, 0).is_ok())?;
        // What another process draws there, as a web view does, has a focus of its own.
        let told = focus.is_some_and(|focus| match embedded(bus, &focus.node) {
            Some(Some(page)) => says_always(bus, &page),
            Some(None) => true,
            None => false,
        });
        // It isn't asked again right after it was waited for in vain.
        let at = if told { at } else { Instant::now() };
        self.answers(window, Asked { frame, at, told });
        Some(told)
    }

    /// What `window`, `frame` in the tree, says has the focus now; `None` when it couldn't be asked, and in it
    /// when it didn't say. What it still had to say of earlier keys may come first: it is asked until it has
    /// told more than that, and what it told last is then the answer to one of these questions. With too much
    /// outstanding, as an application doesn't tell anything while nothing in it has the focus, one that
    /// `responds`, and then says nothing more for a moment, has said it all; it is asked twice even so. One
    /// that doesn't come to that soon hasn't answered, nor has one when the request is stopped meanwhile.
    fn question(
        &self,
        window: &Window,
        frame: &Node,
        questions: &Questions<'_>,
        responds: impl FnOnce() -> bool,
    ) -> Option<Option<Focus>> {
        let told = || self.watch.told_by(frame).0;
        let heard = lock(&self.heard).get(&window.address).cloned();
        let heard = heard.unwrap_or_default();
        let mut late = heard.late(frame, (questions.sent)(), told());
        // How much it has to tell before the last of it is the answer.
        let mut earlier = late;
        if late >= MOST_ASKED {
            if !responds() || !self.quiet(frame, questions) {
                return Some(None);
            }
            (late, earlier) = (0, 1);
        }
        let before = told();
        let mut asked = 0;
        let answer = loop {
            if asked >= MOST_ASKED || !(questions.go_on)() {
                break None;
            }
            let had = told();
            let at = Instant::now();
            if !(questions.touch)() {
                break None;
            }
            asked += 1;
            while told() == had && at.elapsed() < CLICK_WAIT {
                std::thread::sleep(Duration::from_millis(5));
            }
            let (now, focus) = self.watch.told_by(frame);
            if now == had {
                break None;
            }
            if now.saturating_sub(before) > earlier {
                break focus;
            }
        };
        let now = told();
        let heard = Heard {
            frame: Some(frame.clone()),
            sent: (questions.sent)(),
            told: now,
            late: (late + asked).saturating_sub(now.saturating_sub(before)),
        };
        lock(&self.heard).insert(window.address, heard);
        (asked > 0).then_some(answer)
    }

    /// Waits until the application of the window `frame` has said nothing of its focus for a moment: whether it
    /// came to that soon, with the request going on.
    fn quiet(&self, frame: &Node, questions: &Questions<'_>) -> bool {
        let began = Instant::now();
        let mut last = (self.watch.told_by(frame).0, began);
        while last.1.elapsed() < CLICK_WAIT {
            if began.elapsed() >= QUIET_WITHIN || !(questions.go_on)() {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
            let now = self.watch.told_by(frame).0;
            if now != last.0 {
                last = (now, Instant::now());
            }
        }
        true
    }

    /// Notes what came of asking `window`: what was done there before counts no more once it has told, and
    /// proves nothing if it hasn't.
    fn answers(&self, window: &Window, asked: Asked) {
        self.read_again();
        if let Some(done) = lock(&self.done).get_mut(&window.address) {
            done.sent = (!asked.told).then_some(true);
            if let Some(clicked) = done.clicked.as_mut().filter(|_| !asked.told) {
                clicked.asked = true;
            }
        }
        lock(&self.asked).insert(window.address, asked);
    }

    /// What came of asking `window` just now, if nothing was done since.
    fn asked_lately(&self, window: &Window) -> Option<Asked> {
        self.asked(window).filter(Asked::lately)
    }

    fn asked(&self, window: &Window) -> Option<Asked> {
        lock(&self.asked).get(&window.address).cloned()
    }

    /// Whether keys may go to `window` by what was read of its focus: it didn't say anything when it was
    /// asked, and that was judged so, or it has just said that this has it, and nothing else since.
    pub fn answer_stands(&self, window: &Window) -> bool {
        let Some(asked) = self.asked(window) else {
            return false;
        };
        let same = || {
            let judged = self.judged(window).map(|(focus, _)| focus.node);
            let last = self.watch.latest_in(&asked.frame).map(|focus| focus.node);
            judged.is_some() && judged == last
        };
        !asked.told || (asked.at.elapsed() < ANSWER_LASTS && same())
    }

    /// Notes that request `by`'s click for `field` in `window` gave the focus to what is beside it, and says
    /// how often it has.
    pub fn went_beside(&self, window: &Window, by: Option<u32>, field: &Node) -> usize {
        let mut beside = lock(&self.beside);
        let times = beside
            .entry((by, window.address, field.clone()))
            .or_default();
        *times += 1;
        *times
    }

    /// How often request `by`'s clicks for `field` in `window` gave the focus to what is beside it, since one
    /// gave it to the field.
    #[cfg(test)]
    fn beside_before(&self, window: &Window, by: Option<u32>, field: &Node) -> usize {
        let key = (by, window.address, field.clone());
        lock(&self.beside).get(&key).copied().unwrap_or_default()
    }

    /// The field request `by` clicked in `window` has the focus.
    pub fn got_it(&self, window: &Window, by: Option<u32>, field: &Node) {
        lock(&self.beside).remove(&(by, window.address, field.clone()));
    }

    /// The text field request `by` picked in `window`, and what has the focus instead, as the window told when
    /// it was asked, or as the active one tells by itself. The pick is forgotten then: whoever is told of it goes on from what has the focus. Not for
    /// a password field, whose card says it. `is_part` tells whether a node is a field or in it.
    fn beside_picked(
        &self,
        window: &Window,
        by: Option<u32>,
        is_part: impl Fn(&Node, &Node) -> bool,
    ) -> Option<(Info, Info)> {
        if !self.last(window)?.has_keyboard {
            self.asked_lately(window).filter(|asked| asked.told)?;
        }
        let (_, took) = self.judged(window)?;
        let mut done = lock(&self.done);
        let clicked = done.get_mut(&window.address)?.clicked.as_mut()?;
        if clicked.by != by || clicked.typed || took.role == PASSWORD {
            return None;
        }
        let field = clicked.picked.as_ref()?;
        if is_part(&took.node, &field.node) {
            self.got_it(window, by, &field.node);
            return None;
        }
        Some((clicked.picked.take()?, took))
    }

    /// [`KeyFocus::beside_picked`], as the application has its controls.
    pub fn beside(&self, bus: &A11y, window: &Window, by: Option<u32>) -> Option<(Info, Info)> {
        self.beside_picked(window, by, |node, field| {
            is_part_of(node, field, |of| bus.parent(of).ok().flatten())
        })
    }

    /// What has the focus in `window`, before a click there, as its application told; `None` where keys may
    /// have moved it since without it telling.
    pub fn before_click(
        &self,
        bus: &A11y,
        hyprland: &Instance,
        window: &Window,
        has_keyboard: bool,
    ) -> Option<Node> {
        if !self.tells_before(window, has_keyboard) {
            return None;
        }
        let frame = frame(bus, hyprland, window)?;
        let pressed = *lock(&self.pressed);
        if let Some(left) = pressed.and_then(|at| KEY_LANDS.checked_sub(at.elapsed())) {
            std::thread::sleep(left);
        }
        self.watch.latest_in(&frame).map(|focus| focus.node)
    }

    /// Whether what `window` told last of its focus still counts: the active one tells of every change.
    fn tells_before(&self, window: &Window, has_keyboard: bool) -> bool {
        let done = lock(&self.done);
        let sent = done.get(&window.address).and_then(|done| done.sent);
        has_keyboard || sent != Some(true)
    }

    /// The click of request `by` just noted in `window` ([`KeyFocus::clicking`]) is made at `at` with the
    /// pointer, by its place alone. `before` is from [`KeyFocus::before_click`].
    pub fn strays(
        &self,
        window: &Window,
        by: Option<u32>,
        at: Point,
        before: Option<Node>,
        rough: bool,
        has_keyboard: bool,
    ) {
        let Some(on) = window_point(window, at) else {
            return;
        };
        let mut strayed = lock(&self.strayed);
        let was = strayed.get(&window.address).filter(|s| s.by == by);
        let stray = Stray {
            at: Instant::now(),
            by,
            on,
            rough,
            before,
            active: has_keyboard,
            acted: None,
            last: true,
            told: was.is_some_and(|s| s.told),
        };
        strayed.insert(window.address, stray);
    }

    /// The text field in `window` that `action` of request `by` would go into, though the request's last click
    /// there picked no field: it has the focus from before. And how long ago that click was, as the active
    /// window may tell a moment later that it gave the focus. Goes by what was read of the focus last. `None`
    /// where that isn't known, where the click may have been on the field, and for text of several lines, in
    /// which a click anywhere is one in it. Nor for a password field, whose card says it.
    pub fn unpicked(
        &self,
        window: &Window,
        by: Option<u32>,
        action: &Action,
    ) -> Option<(Info, Duration)> {
        let stray = lock(&self.strayed).get(&window.address).cloned()?;
        if !stray.last || stray.by != by || !goes_into_field(action) {
            return None;
        }
        let has_keyboard = self.last(window)?.has_keyboard;
        let (focus, field) = self.judged(window)?;
        if !one_line(&field) || field.role == PASSWORD || stray.may_be_on(&field) {
            return None;
        }
        // What a window behind tells as it is asked may be from before the click.
        let asked = !has_keyboard && self.asked(window).is_some_and(|asked| asked.told);
        let told = focus.at.is_some_and(|at| at >= stray.at);
        let brought = match has_keyboard {
            true => focus.at.is_some_and(|at| stray.brought(at)),
            false => !asked && told,
        };
        let from_before = match &stray.before {
            Some(before) if *before != focus.node => !asked && !told,
            Some(_) => !has_keyboard || !brought,
            None => !brought,
        };
        from_before.then(|| (field, stray.at.elapsed()))
    }

    /// Notes that request `by` was told that its click in `window` picked no field; false when it was already.
    /// The field it picks then may be the one it was typing in: its text goes on there, as after
    /// [`KeyFocus::turn_back`].
    pub fn first_unpicked(&self, window: &Window, by: Option<u32>) -> bool {
        let first = {
            let mut strayed = lock(&self.strayed);
            let stray = strayed.get_mut(&window.address).filter(|s| s.by == by);
            stray.is_some_and(|stray| !std::mem::replace(&mut stray.told, true))
        };
        if first {
            self.first_time(window, by);
        }
        first
    }

    /// `action`, keys or text, is about to be sent to `window`, in no menu of its: from what goes into a
    /// control, or on to another, the next text is for that one. After any other shortcut the last click counts
    /// still.
    pub fn goes_on(&self, window: &Window, action: &Action, has_keyboard: bool) {
        if goes_into_field(action) || tabs_on(action) {
            lock(&self.strayed).remove(&window.address);
        } else {
            self.used(window, false, has_keyboard);
        }
    }

    /// A control in `window` is about to be used, or a shortcut. One that `takes_text` is the field that was
    /// picked; any other leaves the text after it without one.
    pub fn used(&self, window: &Window, takes_text: bool, has_keyboard: bool) {
        if let Some(stray) = lock(&self.strayed).get_mut(&window.address) {
            if takes_text {
                stray.last = false;
            } else if has_keyboard {
                stray.acted = Some(Instant::now());
            }
        }
    }

    /// Request `by` is about to use a control in `window`, or to click there: that is how it chooses what it
    /// types into next. With `None`, as for a button, a click before it no longer tells.
    pub fn chooses(&self, window: &Window, by: Option<u32>, choice: Option<Choice>) {
        let mut chosen = lock(&self.chosen);
        if let Some(choice) = choice {
            chosen.insert(window.address, Chosen { by, choice });
        } else if chosen
            .get(&window.address)
            .is_some_and(|c| c.choice == Choice::Click)
        {
            chosen.remove(&window.address);
        }
    }

    fn chosen(&self, window: &Window, by: Option<u32>) -> Option<Choice> {
        let chosen = lock(&self.chosen).get(&window.address).cloned();
        chosen.filter(|c| c.by == by).map(|c| c.choice)
    }

    /// Whether request `by` moved the focus on in `window` without having seen from where, and chose no field
    /// since.
    pub fn is_blind(&self, window: &Window, by: Option<u32>) -> bool {
        self.chosen(window, by) == Some(Choice::Blind)
    }

    /// `action`, keys or text of request `by`, is about to be sent to `window`, in no menu of its. The field it
    /// goes into is the one the request types in from then on. `veiled` tells whether it
    /// can't see or pick all of the window's fields; it is asked only where that matters.
    pub fn types_in(
        &self,
        window: &Window,
        by: Option<u32>,
        action: &Action,
        veiled: impl Fn() -> bool,
    ) {
        let field = self.aimed(window).filter(takes_text);
        let moves = matches!(
            Touches::of(action, field.is_some()),
            Touches::Here(Sends::Moves) | Touches::Anything
        );
        let choice = match (field, self.chosen(window, by)) {
            (Some(field), _) if goes_into_field(action) => Choice::Field(field.node),
            (_, None | Some(Choice::Click)) if moves && veiled() => Choice::Blind,
            (_, Some(Choice::Click)) if moves => return self.chooses(window, by, None),
            _ => return,
        };
        self.chooses(window, by, Some(choice));
    }

    /// Where `action`, text or a key for a field, of request `by` would go in `window`, by what was read of the
    /// focus last. A password field is never chosen by a click at a place. `is_part` tells whether a node is a
    /// field or in it.
    fn goes(
        &self,
        window: &Window,
        by: Option<u32>,
        action: &Action,
        is_part: impl Fn(&Node, &Node) -> bool,
    ) -> Goes {
        let chosen = self.chosen(window, by);
        let Some(control) = self.aimed(window) else {
            return match chosen {
                Some(Choice::Click) => Goes::Chosen,
                _ => Goes::Unknown,
            };
        };
        let is_chosen = match chosen {
            Some(Choice::Field(field)) => is_part(&control.node, &field),
            Some(Choice::Click) => {
                control.role != PASSWORD && self.unpicked(window, by, action).is_none()
            }
            Some(Choice::Blind) | None => false,
        };
        match is_chosen {
            true => Goes::Chosen,
            false => Goes::Beside {
                told: self.judged(window).is_some(),
                control,
            },
        }
    }

    /// [`KeyFocus::goes`], as the application has its controls.
    pub fn goes_to(&self, bus: &A11y, window: &Window, by: Option<u32>, action: &Action) -> Goes {
        self.goes(window, by, action, |node, field| {
            is_part_of(node, field, |of| bus.parent(of).ok().flatten())
        })
    }

    /// The control in `window` the agent's keys and text are meant for: what they were judged on,
    /// or the one it picked.
    pub fn aimed(&self, window: &Window) -> Option<Info> {
        let judged = self.judged(window).map(|(_, info)| info);
        judged.or_else(|| self.doubted(window))
    }

    /// Whether text of request `by` for `field` in `window` is the first since the field was picked,
    /// clicked or otherwise entered. In a field of one line it takes the place of what is there.
    pub fn newly_entered(&self, window: &Window, by: Option<u32>, field: &Node) -> bool {
        lock(&self.edited)
            .get(&window.address)
            .is_none_or(|e| e.by != by || e.field.as_ref().is_some_and(|(node, _)| node != field))
    }

    /// Whether what request `by` types now into `field` in `window` takes the place of its text.
    pub fn replaces(&self, window: &Window, by: Option<u32>, field: &Info) -> bool {
        one_line(field) && self.newly_entered(window, by, &field.node)
    }

    /// Where text goes in at the caret in `window`: noted by [`KeyFocus::acting`] for text about to
    /// be put there, which a field may refuse ([`KeyFocus::not_edited`]).
    pub fn edited(&self, window: &Window) -> Option<Edited> {
        lock(&self.edited).get(&window.address).cloned()
    }

    /// The text didn't get into its field in `window`: the next takes the place of what it holds,
    /// or not, as this one would have.
    pub fn not_edited(&self, window: &Window, before: Option<Edited>) {
        let mut all = lock(&self.edited);
        match before {
            Some(before) => all.insert(window.address, before),
            None => all.remove(&window.address),
        };
    }

    /// Notes what `action` of request `by` does to the field `on` in `window`, if that is known.
    fn edits(&self, window: &Window, by: Option<u32>, on: Option<&Info>, action: &Action) {
        if on.is_some_and(|info| !info.states.has(States::EDITABLE)) {
            return;
        }
        let mut all = lock(&self.edited);
        match edited_by(action) {
            Some(true) => {
                let field = on.map(|info| (info.node.clone(), info.extents));
                all.insert(window.address, Edited { by, field });
            }
            Some(false) => {
                all.remove(&window.address);
            }
            None => {}
        }
    }

    fn last(&self, window: &Window) -> Option<Reading> {
        lock(&self.readings).get(&window.address).cloned()
    }

    /// Whether request `by` should first pick the control it means its keys or text for, instead of
    /// the person being asked: what has the focus in `window` isn't known, as it isn't the active
    /// one, and picking a control gives it the focus. Only once, until it has acted there on a
    /// control that is known or picked: a pick in between that didn't take leads to the person too,
    /// as does one just made whose application doesn't show that it took.
    pub fn turn_back(&self, window: &Window, by: Option<u32>) -> bool {
        let lost = self.last(window).is_some_and(|read| {
            let unsure = matches!(read.reached, Err(Unsure::MaybePassword | Unsure::Untold));
            let unsure = unsure && !self.just_picked(window, by, read.meant());
            !read.has_keyboard && (read.moved_on || unsure)
        });
        lost && self.first_time(window, by)
    }

    /// Whether nothing was done in `window` since it opened, nor anything since that may have touched
    /// any window.
    pub fn untouched(&self, window: &Window) -> bool {
        !lock(&self.done).contains_key(&window.address)
    }

    /// Whether `control` in `window` is the one request `by` picked, with nothing sent since:
    /// picking it again would tell no more.
    fn just_picked(&self, window: &Window, by: Option<u32>, control: Option<&Info>) -> bool {
        let done = lock(&self.done);
        let clicked = done.get(&window.address).and_then(|d| d.clicked.as_ref());
        control.is_some_and(|info| {
            clicked.is_some_and(|c| {
                let picked = c
                    .given
                    .as_ref()
                    .or(c.picked.as_ref().map(|info| &info.node));
                c.by == by && !c.typed && picked == Some(&info.node)
            })
        })
    }

    /// Notes that request `by` was turned back in `window`; false when it was already.
    fn first_time(&self, window: &Window, by: Option<u32>) -> bool {
        let mut before = lock(&self.turned_back);
        let first = !before.contains_key(&(by, window.address));
        before.entry((by, window.address)).or_default();
        first
    }

    /// Gives the control in `window` that the agent picked the focus again, right before it gets its
    /// input: a page may have moved it on since, and tells nothing of it in a window that isn't the
    /// active one. The caret and what is selected stay as they were. A control
    /// that got the focus otherwise has to be on the screen still: the person may have gone to
    /// another tab there. The error says why it can't be told any more what gets the input; request
    /// `by` then has to pick a control, and the person is asked if that doesn't help.
    pub fn refocus(&self, bus: &A11y, window: &Window, by: Option<u32>) -> Result<(), String> {
        let Some(read) = self.last(window) else {
            return Ok(());
        };
        let (node, left) = match (&read.given, &read.reached) {
            (Some(info), _) => (&info.node, self.give_again(bus, window, &info.node)),
            (None, Err(_)) => return Ok(()),
            (None, Ok((focus, _))) => {
                if read.has_keyboard || bus.on_screen(&focus.node) == Some(true) {
                    return Ok(());
                }
                (&focus.node, Err(ELSEWHERE.into()))
            }
        };
        if left.is_err() {
            self.lost(window, by, node);
        }
        left
    }

    /// Whether the field in `window` that request `by` picked holds another text than when it did:
    /// the person may have typed there, and what the agent types would take its place. Only once for
    /// a field, as a page may change its fields itself.
    pub fn changed_since_picked(&self, bus: &A11y, window: &Window, by: Option<u32>) -> bool {
        let Some(info) = self.last(window).and_then(|read| read.given) else {
            return false;
        };
        let node = info.node;
        self.changed(window, by, &node, || self.held(bus, &node))
    }

    fn changed(
        &self,
        window: &Window,
        by: Option<u32>,
        node: &Node,
        now: impl FnOnce() -> Option<Held>,
    ) -> bool {
        let clicked = lock(&self.done)
            .get(&window.address)
            .and_then(|done| done.clicked.clone())
            .filter(|c| c.by == by && c.given.as_ref() == Some(node));
        let Some(then) = clicked.and_then(|c| c.held) else {
            return false;
        };
        if now().is_none_or(|now| now == then) {
            return false;
        }
        let mut told = lock(&self.told_changed);
        let told = told.entry((by, window.address)).or_default();
        let first = !told.contains(node);
        if first {
            told.push(node.clone());
        }
        first
    }

    /// The text of `node`, if it is a field whose text is replaced by what is typed.
    fn held(&self, bus: &A11y, node: &Node) -> Option<Held> {
        let info = bus.info(node, 0).ok()?;
        if !one_line(&info) || info.role == PASSWORD {
            return None;
        }
        bus.text(node).ok().map(|text| self.held_as(&text))
    }

    fn held_as(&self, text: &str) -> Held {
        Held {
            chars: text.chars().count(),
            hash: self.hasher.hash_one(text),
        }
    }

    /// `node` in `window` isn't what gets request `by`'s input, as was thought.
    fn lost(&self, window: &Window, by: Option<u32>, node: &Node) {
        self.read_again();
        lock(&self.done).insert(window.address, Done::touched());
        lock(&self.turned_back)
            .entry((by, window.address))
            .or_default()
            .push(node.clone());
    }

    /// The text sent to `window` didn't all arrive in the control it was meant for. A pick there
    /// says nothing any more, but the next one is tried as any is: its text is looked for again.
    pub fn astray(&self, window: &Window) {
        self.read_again();
        lock(&self.done).insert(window.address, Done::touched());
    }

    fn give_again(&self, bus: &A11y, window: &Window, node: &Node) -> Result<(), String> {
        if bus.on_screen(node) != Some(true) {
            return Err(ELSEWHERE.into());
        }
        let began = Instant::now();
        focus_kept(bus, node)?;
        let info = bus.info(node, 0).map_err(|e| e.to_string())?;
        if info.states.has(States::DEFUNCT) || disabled(&info) {
            return Err("the control can't be used any more".into());
        }
        let pid = u32::try_from(window.pid).unwrap_or_default();
        let other = self
            .watch
            .latest_for(bus, pid)
            .is_some_and(|f| f.at.is_some_and(|at| at > began) && f.node != *node);
        if other {
            return Err("the control's window gives the focus to another one".into());
        }
        Ok(())
    }

    /// The control that took the focus last in the application of `window`, whichever of its windows and menus
    /// that is in. `landed` waits until it can tell of the last key.
    pub fn last_of(&self, bus: &A11y, window: &Window, landed: bool) -> Option<Info> {
        let pressed = *lock(&self.pressed);
        let left = pressed.and_then(|at| KEY_LANDS.checked_sub(at.elapsed()));
        if let Some(left) = left.filter(|_| landed) {
            std::thread::sleep(left);
        }
        let pid = u32::try_from(window.pid).ok()?;
        let focus = self.watch.latest_for(bus, pid)?;
        bus.info(&focus.node, 0).ok()
    }

    /// Something may have changed since the focus was read (the person was asked).
    pub fn read_again(&self) {
        lock(&self.asked).clear();
        for read in lock(&self.readings).values_mut() {
            read.spent = true;
        }
    }

    /// The person was asked, which takes its time: a click before that is no proof any more.
    pub fn answered(&self) {
        self.read_again();
        for done in lock(&self.done).values_mut() {
            if let Some(clicked) = &mut done.clicked {
                clicked.asked = true;
            }
        }
    }

    /// How long to wait until it is known what has the focus in `window`, the active one, when that
    /// isn't known only as request `by` has just clicked there: what it says of the focus may be from
    /// before that, but not for long. The person isn't asked about a field that is known a moment
    /// later, as their approval wouldn't be for that one.
    pub fn landing(&self, window: &Window, by: Option<u32>) -> Option<Duration> {
        self.last(window)
            .filter(|read| read.has_keyboard && read.reached.is_err())?;
        let done = lock(&self.done);
        let clicked = done.get(&window.address)?.clicked.as_ref()?;
        (clicked.by == by && clicked.landing())
            .then(|| CLICK_LANDS.saturating_sub(clicked.at.elapsed()))
    }

    /// Where in `window` request `by` clicked with the pointer, if nothing was sent there since: to
    /// click there again once the person has answered, as that click proves nothing any more.
    pub fn clicked_on(&self, window: &Window, by: Option<u32>) -> Option<Point> {
        let done = lock(&self.done);
        let clicked = done.get(&window.address)?.clicked.as_ref()?;
        let (x, y) = clicked
            .on
            .filter(|_| clicked.by == by && clicked.given.is_none() && !clicked.typed)?;
        Some(Point {
            x: window.at[0] + x,
            y: window.at[1] + y,
        })
    }

    /// The last click in `window` is about to be made again, at the same place, in a field: what it
    /// proves is as new as this one.
    pub fn clicks_again(&self, window: &Window) {
        self.read_again();
        if let Some(clicked) = lock(&self.done)
            .get_mut(&window.address)
            .and_then(|done| done.clicked.as_mut())
        {
            clicked.at = Instant::now();
            clicked.asked = false;
        }
    }

    /// Request `by` is about to do `action`, no click, in `window`, one of `open`, all there are:
    /// keys and text may move the focus with no event to tell, and what may touch any window leaves
    /// none known.
    pub fn acting(
        &self,
        window: Option<&Window>,
        open: &[Window],
        by: Option<u32>,
        action: &Action,
    ) {
        let on = window.and_then(|w| self.aimed(w));
        let in_text = on
            .as_ref()
            .is_some_and(|info| info.states.has(States::EDITABLE));
        self.read_again();
        if let Some(window) = window {
            self.edits(window, by, on.as_ref(), action);
        }
        let touches = match Touches::of(action, in_text) {
            // At the end of a field an arrow may go on to the next one. A field the agent picked is
            // still the one it means, and is given the focus again.
            Touches::Here(Sends::Moves)
                if in_text
                    && only_arrows(action)
                    && window
                        .is_some_and(|w| self.last(w).is_some_and(|read| read.given.is_some())) =>
            {
                Touches::Here(Sends::Text)
            }
            touches => touches,
        };
        if touches == Touches::Nothing {
            return;
        }
        // What this was judged on: the active window said that it has the focus.
        let had = window
            .and_then(|w| self.last(w))
            .filter(|read| read.has_keyboard);
        // Keys that select or scroll come before the ones that matter, and take a pick's proof away.
        let stays = touches == Touches::Here(Sends::Stays);
        if let Some(window) = window.filter(|_| on.is_some() && !stays) {
            lock(&self.turned_back).remove(&(by, window.address));
        }
        *lock(&self.pressed) = Some(Instant::now());
        match (touches, window) {
            (Touches::Nothing, _) => {}
            (Touches::Here(sends), Some(window)) => {
                let mut done = lock(&self.done);
                let done = done.entry(window.address).or_default();
                if sends == Sends::Moves {
                    *done = Done::touched();
                } else {
                    // A page may answer any key by moving the focus. The text is the agent's now.
                    done.sent = Some(done.sent.unwrap_or_default());
                    if let Some(clicked) = &mut done.clicked {
                        clicked.landed |= had.is_some_and(|read| {
                            let reached = read.reached.as_ref();
                            read.at >= clicked.at
                                && reached.is_ok_and(|(focus, info)| clicked.gave(focus, info))
                        });
                        clicked.typed = true;
                        clicked.held = None;
                    }
                }
            }
            // It isn't known where it goes, or what it does.
            (Touches::Here(Sends::Stays), None) => {}
            (Touches::Here(_), None) | (Touches::Anything, _) => self.touch(open, None),
        }
    }

    /// Any of the windows `open` may have changed, by the click if there was one.
    fn touch(&self, open: &[Window], clicked: Option<&Clicked>) {
        let done = Done {
            sent: Some(true),
            clicked: clicked.cloned(),
        };
        let all = open.iter().map(|w| (w.address, done.clone())).collect();
        let before = std::mem::replace(&mut *lock(&self.done), all);
        *lock(&self.before_click) = before;
        lock(&self.edited).retain(|address, _| open.iter().any(|w| w.address == *address));
        // What was read of a window that has closed is of no use.
        lock(&self.readings).retain(|address, _| open.iter().any(|w| w.address == *address));
        lock(&self.strayed).retain(|address, _| open.iter().any(|w| w.address == *address));
        lock(&self.chosen).retain(|address, _| open.iter().any(|w| w.address == *address));
    }

    /// Request `by` is about to click at `at`, in `window` if it is one it works in; `open` are all
    /// the windows. What the click does isn't known: it may open something in any of them.
    pub fn clicking(
        &self,
        window: Option<&Window>,
        open: &[Window],
        by: Option<u32>,
        at: Option<Point>,
    ) {
        self.read_again();
        let clicked = Clicked {
            at: Instant::now(),
            by,
            on: window.zip(at).and_then(|(w, at)| window_point(w, at)),
            rough: false,
            given: None,
            picked: None,
            confirmed: false,
            typed: false,
            asked: false,
            landed: false,
            held: None,
        };
        // One that isn't in the agent's window may have been in any.
        self.touch(open, window.is_none().then_some(&clicked));
        if let Some(window) = window {
            // A click in the field enters it anew; one on a button beside it doesn't leave it. Nor
            // does one the agent was told to make, to go on with what it typed.
            let told = lock(&self.turned_back).contains_key(&(by, window.address));
            lock(&self.edited).retain(|address, e| {
                *address != window.address || told || !e.clicked_at(clicked.on)
            });
            let done = Done {
                sent: Some(true),
                clicked: Some(clicked),
            };
            lock(&self.done).insert(window.address, done);
        }
    }

    /// The application of `window` tells only roughly where its controls are: the click just noted there
    /// ([`KeyFocus::clicking`]) proves nothing by its place.
    pub fn clicking_roughly(&self, window: &Window) {
        let mut done = lock(&self.done);
        let done = done.get_mut(&window.address);
        if let Some(clicked) = done.and_then(|done| done.clicked.as_mut()) {
            clicked.rough = true;
        }
    }

    /// The control that took the focus from the last click of request `by` in `window`, as its application
    /// told then, and as it was: what was read before the person was asked still tells. Where nothing told, the
    /// field that click was for.
    pub fn clicked_into(&self, window: &Window, by: Option<u32>) -> Option<Info> {
        let done = lock(&self.done);
        let clicked = done.get(&window.address)?.clicked.as_ref()?;
        if clicked.by != by {
            return None;
        }
        match self.last(window)?.reached {
            Ok((focus, info)) => focus.at.is_some_and(|at| at >= clicked.at).then_some(info),
            Err(_) => clicked.picked.clone().filter(|_| !clicked.typed),
        }
    }

    /// Where the click just made in `window` for its text field `field` landed: `since` is from before it.
    pub fn landed(
        &self,
        bus: &A11y,
        hyprland: &Instance,
        window: &Window,
        field: &Node,
        since: Instant,
        has_keyboard: bool,
    ) -> Landed {
        landed(
            self.took_focus(bus, window, since),
            has_keyboard,
            |node| is_part_of(node, field, |of| bus.parent(of).ok().flatten()),
            || bus.info(field, 0).ok(),
            || Some(whole(bus, &frame(bus, hyprland, window)?)),
        )
    }

    /// What the application of `window` tells took the focus `since`, a click there, if it tells it soon.
    fn took_focus(&self, bus: &A11y, window: &Window, since: Instant) -> Option<Info> {
        let pid = u32::try_from(window.pid).ok()?;
        let until = Instant::now() + CLICK_WAIT;
        loop {
            let latest = self.watch.latest_for(bus, pid);
            if let Some(focus) = latest.filter(|f| f.at.is_some_and(|at| at >= since)) {
                return bus.info(&focus.node, 0).ok();
            }
            if Instant::now() >= until {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The click in `window` did nothing but give `node` the focus, through the accessibility tree.
    /// `confirmed`: the application showed that it took it ([`Activated::confirmed`]).
    pub fn given(&self, bus: &A11y, window: &Window, node: &Node, confirmed: bool) {
        self.given_with(window, node, confirmed, self.held(bus, node));
        // What it holds is the agent's, and its next text goes on after it. Being given the focus
        // may have selected it.
        if let Some(by) = self.picked_by(window)
            && !self.newly_entered(window, by, node)
            && let Ok(length) = bus.text_length(node)
        {
            let _ = bus.set_caret_offset(node, length);
        }
    }

    /// The request that picked a control in `window` last.
    fn picked_by(&self, window: &Window) -> Option<Option<u32>> {
        let done = lock(&self.done);
        Some(done.get(&window.address)?.clicked.as_ref()?.by)
    }

    /// As [`KeyFocus::given`], for a field that holds the text `held`.
    fn given_with(&self, window: &Window, node: &Node, confirmed: bool, held: Option<Held>) {
        let before = std::mem::take(&mut *lock(&self.before_click));
        let mut all = lock(&self.done);
        let Some(mut done) = all.remove(&window.address) else {
            return;
        };
        // Where nothing was sent, what the application says of the focus counts as it did.
        let untouched = before
            .get(&window.address)
            .is_none_or(|done| done.sent.is_none());
        // The other windows are as they were; one that has opened since isn't known of.
        *all = before;
        let by = done.clicked.as_ref().and_then(|c| c.by);
        // One that didn't take the focus before doesn't count as having it now.
        let turned_back = lock(&self.turned_back).get(&(by, window.address)).cloned();
        let refused = turned_back
            .as_ref()
            .is_some_and(|nodes| nodes.contains(node));
        // Told to pick the field it was typing in, the agent goes on there.
        if turned_back.is_none() || self.newly_entered(window, by, node) {
            lock(&self.edited).remove(&window.address);
        }
        if !refused && let Some(clicked) = &mut done.clicked {
            clicked.given = Some(node.clone());
            clicked.confirmed = confirmed;
            clicked.held = held;
            done.sent = (confirmed || !untouched).then_some(false);
        }
        all.insert(window.address, done);
    }

    fn read(
        &self,
        bus: &A11y,
        hyprland: &Instance,
        window: &Window,
        has_keyboard: bool,
        clicked: Option<&Clicked>,
        sent: bool,
    ) -> Reached {
        let unread = Unsure::MaybePassword;
        let pid = u32::try_from(window.pid).map_err(|_| unread)?;
        // The application focus was seen in is known without the registry.
        let root = match self.watch.latest_for(bus, pid) {
            Some(seen) => Node::app_root(&seen.node.bus),
            None => {
                let apps = bus.applications().map_err(|_| unread)?;
                match skyarch_a11y::owner(&apps, pid) {
                    Some(app) => app.root.clone(),
                    // One that doesn't say whose it is may be this window's.
                    None if apps.iter().any(|a| a.pid.is_none()) => return Err(unread),
                    None => return Err(Unsure::NoTree),
                }
            }
        };
        let windows = bus.children(&root).map_err(|_| unread)?;
        let screen = Screen {
            bus,
            watch: &self.watch,
            given: clicked.and_then(|c| c.given.clone().map(|node| (node, c.at))),
            told: self
                .asked_lately(window)
                .and_then(|asked| asked.told.then_some(asked.at)),
        };
        let mut reached = reach(
            &screen,
            &frame_among(bus, hyprland, &windows, window),
            &windows,
            has_keyboard,
            clicked,
            sent,
        );
        // GTK 4 tells a password entry by its input purpose. One that only hides its text is an
        // ordinary field but for that text, which reads as it is shown (gtktext.c).
        if let Ok((_, info)) = &mut reached
            && one_line(info)
            && bus.text(&info.node).is_ok_and(|text| is_masked(&text))
        {
            info.role = PASSWORD.into();
        }
        reached
    }
}

/// Of a control that was reached: itself, if the agent picked it and still means it, and whether the
/// focus may have moved on from it (`sent`, see [`Done::sent`]).
fn left_to_doubt(
    focus: &Focus,
    info: &Info,
    clicked: Option<&Clicked>,
    has_keyboard: bool,
    sent: Option<bool>,
) -> (Option<Info>, bool) {
    let given = clicked.is_some_and(|c| c.meant(&focus.node, has_keyboard));
    let gave = given || clicked.is_some_and(|c| c.gave(focus, info));
    let moved_on = sent == Some(true) && info.role != PASSWORD && !gave;
    (given.then(|| info.clone()), moved_on)
}

/// What text is hidden with (GTK's own are `●`, `•`, `✱`, `✺` and `*`).
pub const MASKS: &str = "●•✱✺*∗⬤";

/// Whether a field's `text` is a mask instead of what is in it: two or more of one of [`MASKS`].
pub fn is_masked(text: &str) -> bool {
    let mut chars = text.chars();
    let first = chars.next().filter(|c| MASKS.contains(*c));
    let rest = chars.as_str();
    first.is_some_and(|first| !rest.is_empty() && rest.chars().all(|c| c == first))
}

/// Why a control that isn't on the screen gets no input.
const ELSEWHERE: &str = "the window shows another page or tab than the one the control is in";

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What [`reach`] reads of a window, `frame`.
trait Reads {
    /// The control that took focus last in it. Of a web view that is what has the focus in its page, if that can
    /// be told ([`in_view`]).
    fn latest(&self, frame: &Node) -> Option<(Focus, Info)>;
    /// Whether that is by the word of its own application, which said that a web view has it.
    fn told_itself(&self, frame: &Node, focus: &Focus) -> bool;
    /// Whether it says what has the focus in it while it isn't the active window ([`tells`]).
    fn tells(&self, frame: &Node) -> bool;
    /// Whether it shows a password field, if that can be told.
    fn has_password(&self, frame: &Node) -> Option<bool>;
    /// Everything in it.
    fn whole(&self, frame: &Node) -> Walk;
    /// Whether a control is in the page or tab it shows.
    fn on_screen(&self, node: &Node) -> bool;
    /// Waits a moment.
    fn wait(&self, time: Duration);
    /// Since when it has told what has the focus, as it was asked ([`KeyFocus::ask`]).
    fn told(&self) -> Option<Instant>;
}

/// How deep what another process draws lies in what has the focus of a web view, and how many nodes are looked
/// through for it: WebKitGTK 6 has a node of its own in between.
const EMBEDDED: usize = 2;
const MOST_LOOKED_THROUGH: usize = 32;

/// What another process draws in `node`, as a web view's does: that has a focus of its own. `None` when it can't be
/// read.
fn embedded(bus: &A11y, node: &Node) -> Option<Option<Node>> {
    embedded_in(node, |node| bus.children(node).ok())
}

fn embedded_in(node: &Node, children: impl Fn(&Node) -> Option<Vec<Node>>) -> Option<Option<Node>> {
    let mut level = vec![node.clone()];
    let mut left = MOST_LOOKED_THROUGH;
    for _ in 0..EMBEDDED {
        let mut below = Vec::new();
        for here in level.iter().take(left) {
            below.extend(children(here)?);
        }
        if let Some(page) = below.iter().find(|part| part.bus != node.bus) {
            return Some(Some(page.clone()));
        }
        left = left.saturating_sub(level.len());
        level = below;
    }
    Some(None)
}

/// Whether the page `page` always says which of its controls has its focus, whatever window is the active one, as
/// WebKit's does (tried with 2.50: also when a script of the page moves it, and nothing is told of that).
fn says_always(bus: &A11y, page: &Node) -> bool {
    let kit = bus
        .attributes(page)
        .ok()
        .and_then(|mut all| all.remove("toolkit"));
    kit.is_some_and(|kit| kit.starts_with("WebKit"))
}

/// What the keys for the web view `view` go to, which its application says has the focus: what has it in its page,
/// from `walk`, which starts at the view. It has the focus since the view does: the page itself doesn't know
/// whether the view has it. `None` when the page can't be read well enough.
fn in_view(view: (Focus, Info), walk: &Walk) -> Option<(Focus, Info)> {
    match focused_in(walk) {
        Some(info) => {
            let node = info.node.clone();
            Some((Focus { node, ..view.0 }, info.clone()))
        }
        // Nothing in it has.
        None if complete(walk)
            && !walk.nodes[1..]
                .iter()
                .any(|n| n.states.has(States::FOCUSED)) =>
        {
            Some(view)
        }
        None => None,
    }
}

struct Screen<'a> {
    bus: &'a A11y,
    watch: &'a FocusWatch,
    /// The control the agent gave the focus to itself, and when.
    given: Option<(Node, Instant)>,
    told: Option<Instant>,
}

impl Reads for Screen<'_> {
    fn latest(&self, frame: &Node) -> Option<(Focus, Info)> {
        let seen = self.watch.latest_in(frame);
        let given = self.given.clone().map(|(node, at)| Focus {
            node,
            frame: Some(frame.clone()),
            at: Some(at),
        });
        let latest = match (seen, given) {
            (Some(seen), Some(given)) if seen.at > given.at => seen,
            // Not reported, only asked for.
            (_, Some(given)) => Focus { at: None, ..given },
            (seen, None) => seen?,
        };
        // What a page says may come after its application's word for the view that shows it, or not at all.
        let own = self.watch.told_by(frame).1;
        let own = own.filter(|own| own.node == latest.node || latest.node.bus != frame.bus);
        if (menus::tells_with_keyboard(self.bus, frame) || menus::tells_if_asked(self.bus, frame))
            && let Some(view) = own
            && let Some(page) = embedded(self.bus, &view.node)?
        {
            if !says_always(self.bus, &page) {
                return None;
            }
            let info = self.bus.info(&view.node, 0).ok()?;
            let walk = whole(self.bus, &view.node);
            return in_view((view, info), &walk);
        }
        let info = self.bus.info(&latest.node, 0).ok()?;
        Some((latest, believed_alone(self.bus, info)))
    }

    fn told_itself(&self, frame: &Node, focus: &Focus) -> bool {
        let own = self.watch.told_by(frame).1;
        own.is_some_and(|own| own.at.is_some() && own.at == focus.at)
    }

    fn tells(&self, frame: &Node) -> bool {
        tells(self.bus, frame)
    }

    fn has_password(&self, frame: &Node) -> Option<bool> {
        // What changes while it is read may go missing once.
        self.bus
            .has_password(frame, WHOLE)
            .or_else(|| self.bus.has_password(frame, WHOLE))
    }

    fn whole(&self, frame: &Node) -> Walk {
        whole(self.bus, frame)
    }

    fn on_screen(&self, node: &Node) -> bool {
        self.bus.on_screen(node) == Some(true)
    }

    fn wait(&self, time: Duration) {
        std::thread::sleep(time);
    }

    fn told(&self) -> Option<Instant> {
        self.told
    }
}

/// [`KeyFocus::reach`], from what was made out of the window: which of its application's `windows`
/// it is, whether it has the user's keyboard focus, and the agent's click if that was its last
/// input.
///
/// The last control reported, or the one the agent picked, is taken for it when it can't matter
/// much, in a window that shows no password field, and otherwise only when its application confirmed
/// that it has the focus after the agent's last input there: it says so itself, or it took the focus
/// the agent gave it. A window that isn't the active one may tell nothing when its page or a key
/// moves the focus, and the control from before still say it is focused, so that counts for nothing
/// there once the agent has `sent` something; Firefox tells nothing at all there ([`tells`]), so in
/// its windows nothing is confirmed. And right after a click even a control that says it is focused
/// may be the one from before: that is waited for. What such a window told as it was asked
/// ([`KeyFocus::ask`]), with nothing sent since, is what has the focus.
///
/// Nor does such a window tell that it shows another page or tab, whoever went there: a control of
/// the one before is not what gets the keys.
fn reach(
    reads: &impl Reads,
    frame: &Frame,
    windows: &[Node],
    has_keyboard: bool,
    clicked: Option<&Clicked>,
    sent: bool,
) -> Reached {
    let found = reach_any(reads, frame, windows, has_keyboard, clicked, sent)?;
    match frame {
        Frame::Told(node) if !has_keyboard && !reads.on_screen(&found.0.node) => {
            Err(unsure(&reads.whole(node)))
        }
        _ => Ok(found),
    }
}

/// As [`reach`], shown or not.
fn reach_any(
    reads: &impl Reads,
    frame: &Frame,
    windows: &[Node],
    has_keyboard: bool,
    clicked: Option<&Clicked>,
    sent: bool,
) -> Reached {
    let node = match frame {
        Frame::Told(node) => node,
        // Nothing of it was read, so nothing can be ruled out.
        Frame::Absent if !windows.is_empty() => return Err(Unsure::MaybePassword),
        Frame::Absent => return Err(Unsure::NoTree),
        // It is any of them.
        Frame::Untold => {
            return Err(windows
                .iter()
                .map(|w| unsure(&reads.whole(w)))
                .min()
                .unwrap_or(Unsure::NoTree));
        }
    };
    let latest = || {
        reads.latest(node).filter(|(_, info)| {
            !info.states.has(States::DEFUNCT) && (!has_keyboard || info.states.has(States::FOCUSED))
        })
    };
    let tells = has_keyboard || reads.tells(node);
    let clicked = clicked.filter(|_| tells);
    let asked = reads.told().filter(|_| !has_keyboard);
    let gave = |(focus, info): &(Focus, Info)| {
        let told = asked.zip(focus.at).is_some_and(|(since, at)| at >= since);
        told || clicked.is_some_and(|c| c.holds(&focus.node) || c.proves(focus, info, has_keyboard))
    };
    let landing = clicked.is_some_and(Clicked::landing);
    let believed = tells && !landing && (has_keyboard || !sent);
    let landed = || {
        let step = Duration::from_millis(20);
        let mut waited = Duration::ZERO;
        let began = Instant::now();
        while landing && waited < CLICK_WAIT && began.elapsed() < WHOLE.time {
            reads.wait(step);
            waited += step;
            if let Some(found) = latest().filter(|f| gave(f)) {
                return Some(found);
            }
        }
        None
    };
    if let Some(found) = latest() {
        // It said by its own word what has it, and another application something else since.
        if asked.is_some() && found.0.node.bus != node.bus && !reads.told_itself(node, &found.0) {
            return Err(Unsure::MaybePassword);
        }
        let says_so = found.1.states.has(States::FOCUSED) && believed;
        if found.1.role == PASSWORD
            || says_so
            || gave(&found)
            || reads.has_password(node) == Some(false)
        {
            return Ok(found);
        }
        return landed().ok_or(Unsure::MaybePassword);
    }
    if let Some(found) = landed() {
        return Ok(found);
    }
    // No event told: a window may have had its focus before anything listened.
    let walk = reads.whole(node);
    let what = unsure(&walk);
    match focused_in(&walk) {
        Some(info) if believed || info.role == PASSWORD || what != Unsure::MaybePassword => Ok((
            Focus {
                node: info.node.clone(),
                frame: Some(node.clone()),
                at: None,
            },
            info.clone(),
        )),
        _ => Err(what),
    }
}

/// Roles of what is picked in a list, a table or a row of tabs.
const ITEMS: [&str; 4] = ["page tab", "tree item", "list item", "table cell"];
pub const QT: &str = "Qt";

/// Takes back what Qt says wrongly: it calls the current tab, and the current item of a tree, a list or
/// a table, focused whatever has the focus. Such an item has it only while what it is in does.
fn believe(walked: &mut [Info], qt: impl FnOnce() -> bool) {
    let without: Vec<usize> = (0..walked.len())
        .filter(|&i| claims(&walked[i]))
        .filter(|&i| {
            let holder = walked[..i].iter().rev().find(|n| n.depth < walked[i].depth);
            !holder.is_some_and(|n| n.states.has(States::FOCUSED))
        })
        .collect();
    if !without.is_empty() && qt() {
        for i in without {
            unfocus(&mut walked[i]);
        }
    }
}

/// [`believe`], of one read by itself.
fn believed_alone(bus: &A11y, mut info: Info) -> Info {
    if claims(&info) && is_qt(bus, &info.node) {
        let holder = bus.parent(&info.node).ok().flatten();
        let holder = holder.and_then(|node| bus.info(&node, 0).ok());
        if !holder.is_some_and(|holder| holder.states.has(States::FOCUSED)) {
            unfocus(&mut info);
        }
    }
    info
}

/// Whether it is an item that says it has the focus.
fn claims(info: &Info) -> bool {
    info.states.has(States::FOCUSED) && ITEMS.contains(&info.role.as_str())
}

fn unfocus(info: &mut Info) {
    info.states = States(info.states.0 & !(1 << States::FOCUSED));
}

pub fn is_qt(bus: &A11y, node: &Node) -> bool {
    let toolkit = bus.toolkit(node);
    toolkit.is_some_and(|toolkit| toolkit.eq_ignore_ascii_case(QT))
}

/// Whether an application says what has the focus in a window of its that isn't the active one.
/// Firefox doesn't: it only notes there what is to have the focus, says nothing of it, and what is
/// noted, or a page's own script, moves the focus when the first key comes
/// (nsFocusManager::SetFocusInner). One that can't be told may be like it.
pub fn tells(bus: &A11y, node: &Node) -> bool {
    bus.toolkit(node).is_some_and(|toolkit| toolkit != GECKO)
}

/// Whether `node` is Firefox's, or of another application made as it is.
pub fn is_firefox(bus: &A11y, node: &Node) -> bool {
    bus.toolkit(node).as_deref() == Some(GECKO)
}

const GECKO: &str = "Gecko";

/// Everything the window `frame` shows. What changes while it is read may go missing
/// once, so it is read again then.
fn whole(bus: &A11y, frame: &Node) -> Walk {
    let mut walk = bus.walk(frame, WHOLE);
    if walk.unread != 0 && !walk.truncated {
        walk = bus.walk(frame, WHOLE);
    }
    believe(&mut walk.nodes, || is_qt(bus, frame));
    walk
}

/// Whether everything in the window was read. A document without anything in it is a page its
/// browser hasn't filled in yet.
fn complete(walk: &Walk) -> bool {
    let empty = |i: usize, info: &Info| {
        info.role.starts_with("document")
            && walk.nodes.get(i + 1).is_none_or(|n| n.depth <= info.depth)
    };
    !walk.truncated && walk.unread == 0 && !walk.nodes.iter().enumerate().any(|(i, n)| empty(i, n))
}

/// What a control in the window may be when it isn't known which it is.
fn unsure(walk: &Walk) -> Unsure {
    if !complete(walk) || walk.nodes.iter().any(|n| n.role == PASSWORD) {
        Unsure::MaybePassword
    } else if walk.nodes.len() <= 1 {
        // Electron without a screen reader: a frame, and nothing in it.
        Unsure::NoTree
    } else {
        Unsure::Untold
    }
}

/// The control in the window that says it is focused: the innermost of those that do, if each is
/// inside the one before. A window read in part may have one further in, so only a text field,
/// which holds no other, counts then.
fn focused_in(walk: &Walk) -> Option<&Info> {
    let mut innermost: Option<usize> = None;
    for (i, node) in walk.nodes.iter().enumerate() {
        // The window itself is no control.
        if node.depth == 0 || !node.states.has(States::FOCUSED) {
            continue;
        }
        if let Some(outer) = innermost
            && walk.nodes[outer + 1..=i]
                .iter()
                .any(|n| n.depth <= walk.nodes[outer].depth)
        {
            return None;
        }
        innermost = Some(i);
    }
    let found = &walk.nodes[innermost?];
    let field = found.states.has(States::EDITABLE) && !found.role.starts_with("document");
    (field || complete(walk)).then_some(found)
}

/// Which of its application's accessible windows a window is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Frame {
    /// This one.
    Told(Node),
    /// One of them, but which can't be told.
    Untold,
    /// It may be none of them: a GTK dialog of Firefox's isn't in the tree Firefox publishes.
    Absent,
}

/// The accessible window of `window` (an application's root's children are its windows), if its
/// application has an accessibility tree and it can be told among them.
pub fn frame(bus: &A11y, hyprland: &Instance, window: &Window) -> Option<Node> {
    let apps = bus.applications().ok()?;
    let app = skyarch_a11y::owner(&apps, u32::try_from(window.pid).ok()?)?;
    match frame_among(bus, hyprland, &bus.children(&app.root).ok()?, window) {
        Frame::Told(node) => Some(node),
        Frame::Untold | Frame::Absent => None,
    }
}

/// Which of its application's accessible `windows` is `window`.
fn frame_among(bus: &A11y, hyprland: &Instance, windows: &[Node], window: &Window) -> Frame {
    // Its process's other windows, as Hyprland has them.
    let Ok(open) = hyprland.windows() else {
        return Frame::Absent;
    };
    let others: Vec<Window> = open
        .into_iter()
        .filter(|w| w.mapped && w.pid == window.pid && w.address != window.address)
        .collect();
    let seen: Vec<Seen> = windows
        .iter()
        .map(|w| match bus.info(w, 0) {
            Ok(info) => Seen {
                name: info.name,
                size: info.extents.map(|e| [e.width, e.height]),
                active: info.states.has(States::ACTIVE),
            },
            Err(_) => Seen::default(),
        })
        .collect();
    match which(&seen, window, &others) {
        Which::One(i) => Frame::Told(windows[i].clone()),
        Which::Several => Frame::Untold,
        Which::Absent => Frame::Absent,
    }
}

/// Reads the controls of `window`, if its application has an accessibility tree and something
/// in it can be clicked.
pub fn read(bus: &A11y, hyprland: &Instance, window: &Window) -> Option<Controls> {
    read_within(bus, hyprland, window, 1)
}

/// The same with the patience an approval is worth: a page a common walk doesn't get through.
pub fn read_all(bus: &A11y, hyprland: &Instance, window: &Window) -> Option<Controls> {
    read_within(bus, hyprland, window, PATIENT)
}

/// How many times as much as commonly is read of a window where all of it matters.
pub const PATIENT: usize = 3;

/// The limits of reading `window`, with `patience` times what is common. Where places aren't `exact` as deep as
/// anything lies (libadwaita puts a list's rows deep): what isn't read may be where something else is told to be.
pub fn limits(window: &Window, exact: bool, patience: usize) -> Limits {
    Limits {
        depth: if exact { 40 } else { WHOLE.depth },
        nodes: patience * MAX_NODES,
        time: patience as u32 * MAX_TIME,
        showing_only: true,
        clip: Some(Extents {
            x: 0,
            y: 0,
            width: window.size[0],
            height: window.size[1],
        }),
        closed: &[],
    }
}

/// What `walk` reads within `limits`, where nothing may be missing. What changes meanwhile may fail to answer
/// once, so it is read again then, in the time that is left. If something is missing still, it counts as cut
/// short.
pub fn read_through(limits: Limits, walk: impl Fn(Limits) -> Walk) -> Walk {
    let mut read = walk(limits);
    if read.unread != 0 && !read.truncated {
        let time = limits.time.saturating_sub(read.took);
        let again = walk(Limits { time, ..limits });
        // One that ran out of time has less than the first.
        if !again.truncated {
            read = again;
        }
        read.truncated = read.unread != 0;
    }
    read
}

fn read_within(
    bus: &A11y,
    hyprland: &Instance,
    window: &Window,
    patience: usize,
) -> Option<Controls> {
    let started = Instant::now();
    let target = frame(bus, hyprland, window)?;
    let [wx, wy] = window.at;
    let [ww, wh] = window.size;
    let rough = !menus::exact_places(bus, &target);
    let limits = limits(window, !rough, patience);
    // What is missing may be drawn where something else is told to be.
    let mut walk = match rough {
        true => read_through(limits, |limits| bus.walk(&target, limits)),
        false => bus.walk(&target, limits),
    };
    leave_out_hidden(&mut walk.nodes);
    believe(&mut walk.nodes, || is_qt(bus, &target));
    let astray = menus::astray(bus, &mut walk.nodes);
    let list: Vec<Control> = walk
        .nodes
        .iter()
        .zip(&astray)
        .enumerate()
        .filter(|(i, (info, _))| {
            let action = || first_action(bus, &info.node);
            clickable(info) || opens_menu(info, action) || acts_as_a_whole(&walk.nodes, *i, action)
        })
        .filter_map(|(_, (info, astray))| {
            let e = info.extents.filter(|e| e.width > 0 && e.height > 0)?;
            let control = Control {
                astray: *astray,
                rough,
                ..Control::of(info, [wx + e.x, wy + e.y, e.width, e.height])
            };
            // Web content below the fold is VISIBLE too: keep what is in the window.
            let c = control.center();
            let inside = c.x >= wx && c.x < wx + ww && c.y >= wy && c.y < wy + wh;
            inside.then_some(control)
        })
        .collect();
    if list.is_empty() {
        return None;
    }
    let (text, more_text) = screen_text(bus, &walk.nodes, &list, window);
    Some(Controls {
        list,
        text,
        more_text,
        nodes: walk.nodes.len(),
        took: started.elapsed(),
        to_type: None,
        truncated: walk.truncated,
        walked: walk.nodes,
    })
}

/// `control` as it is now in `window`: `None` when it is gone from the screen.
pub fn again(bus: &A11y, window: &Window, control: &Control) -> Option<Control> {
    if let Some(place) = control.menu.as_ref().filter(|_| control.in_shut_menu()) {
        return menus::again(bus, window, control, place);
    }
    let info = bus.info(&control.node, 0).ok()?;
    // Web content is VISIBLE but never SHOWING (docs/reports/at-spi.md).
    if !(info.states.has(States::SHOWING) || info.states.has(States::VISIBLE))
        || info.states.has(States::DEFUNCT)
    {
        return None;
    }
    let e = info.extents.filter(|e| e.width > 0 && e.height > 0)?;
    let rect = match control.astray {
        true => control.rect,
        false => [window.at[0] + e.x, window.at[1] + e.y, e.width, e.height],
    };
    Some(Control {
        menu: control.menu.clone(),
        astray: control.astray,
        rough: control.rough,
        ..Control::of(&believed_alone(bus, info), rect)
    })
}

/// How far above and below a place, in layout pixels, what stands there is by it: a table's row,
/// a label and its field.
const BY: i32 = 48;
/// Taller things (a list, a page) hold what is by the place rather than stand by it.
pub const TALLEST: i32 = 160;
/// Roles whose whole text says what their buttons do.
const DIALOGS: [&str; 3] = ["dialog", "alert", "alert dialog"];

/// What stands by the place at `at` (layout coordinates) in `window`, in words: the names and
/// labels of its row, and all of a dialog's when the place is in one ([`by`]). What is typed into
/// a field is left out, and the time that passes. `None` when some of it couldn't be read.
pub fn around(
    bus: &A11y,
    window: &Window,
    walked: &[Info],
    at: Point,
    strict: bool,
) -> Option<Vec<String>> {
    let inside = Point {
        x: at.x - window.at[0],
        y: at.y - window.at[1],
    };
    let mut words = Vec::new();
    for info in by(walked, inside, strict) {
        words.push(without_times(&says(bus, info)?, !strict));
    }
    words.retain(|w| !w.is_empty());
    Some(words)
}

/// The longest name that reads as a button's, in words, and how large what has it may be.
const LABEL_WORDS: usize = 5;
const LABEL_SIZE: [i32; 2] = [400, 72];

/// The names of what is drawn within `margin` of the place at `at` and is no control, but small and
/// named like one: a page's own button, which its tree has as a mere text.
pub fn labels_at(walked: &[Info], window: &Window, at: Point, margin: i32) -> Vec<String> {
    let (x, y) = (at.x - window.at[0], at.y - window.at[1]);
    let there = |info: &&Info| {
        info.extents.is_some_and(|e| {
            (1..=LABEL_SIZE[0]).contains(&e.width)
                && (1..=LABEL_SIZE[1]).contains(&e.height)
                && x >= e.x - margin
                && x < e.x + e.width + margin
                && y >= e.y - margin
                && y < e.y + e.height + margin
        })
    };
    let short = |name: &str| (1..=LABEL_WORDS).contains(&name.split_whitespace().count());
    walked
        .iter()
        .filter(|info| !is_typed(info) && short(&info.name))
        .filter(there)
        .map(|info| info.name.trim().to_owned())
        .collect()
}

/// All that is written about a control at `at` in `window` that itself only says yes: in the dialog it
/// is in, or, in none, in all of the window. `None` when some of that couldn't be read.
pub fn about(bus: &A11y, hyprland: &Instance, window: &Window, at: Point) -> Option<Vec<String>> {
    let read = read(bus, hyprland, window)?;
    if read.truncated {
        return None;
    }
    let inside = Point {
        x: at.x - window.at[0],
        y: at.y - window.at[1],
    };
    match dialog_at(&read.walked, inside) {
        Some(dialog) => (read.walked[dialog].iter())
            .filter(|info| !is_typed(info))
            .map(|info| says(bus, info))
            .collect(),
        None if read.more_text => None,
        None => {
            let names = read.walked.into_iter().filter(|info| !is_typed(info));
            let names = names.map(|info| info.name);
            Some(names.chain(read.text).collect())
        }
    }
}

/// The innermost dialog that the place is in: what it holds, among those `walked`.
fn dialog_at(walked: &[Info], at: Point) -> Option<std::ops::Range<usize>> {
    let holds = |info: &Info| {
        info.extents.is_some_and(|e| {
            at.x >= e.x && at.x < e.x + e.width && at.y >= e.y && at.y < e.y + e.height
        })
    };
    walked
        .iter()
        .rposition(|info| DIALOGS.contains(&info.role.as_str()) && holds(info))
        .map(|d| d + 1..end(walked, d))
}

/// What a node says: its name, or a text's own. `None` when it has a text that can't be read.
fn says(bus: &A11y, info: &Info) -> Option<String> {
    if !info.name.trim().is_empty() {
        return Some(info.name.clone());
    }
    if !TEXT_ROLES.contains(&info.role.as_str()) {
        return Some(String::new());
    }
    text_of(bus, info)
}

/// The text of a node, empty when it is of a kind without; `None` when it can't be read.
fn text_of(bus: &A11y, info: &Info) -> Option<String> {
    match bus.text(&info.node) {
        Ok(text) => Some(text),
        // A list's item often has none of its own: what is in it says it.
        Err(_) => {
            let interfaces = bus.interfaces(&info.node).ok()?;
            let has = interfaces.iter().any(|i| i.ends_with(".Text"));
            (!has).then(String::new)
        }
    }
}

fn is_typed(info: &Info) -> bool {
    info.states.has(States::EDITABLE) || info.role == PASSWORD
}

/// Where what is inside node `i` ends: its nodes follow it, deeper.
fn end(walked: &[Info], i: usize) -> usize {
    let deeper = walked[i + 1..]
        .iter()
        .take_while(|n| n.depth > walked[i].depth);
    i + 1 + deeper.count()
}

/// The nodes that stand by `at`, in window coordinates ([`around`]): those of its own row, the
/// largest thing around it no taller than [`TALLEST`] that holds words besides it. Where nothing
/// is such a row, those as high up as it in what holds it; and with `strict`, those as high up
/// in all of the window as well.
fn by(walked: &[Info], at: Point, strict: bool) -> Vec<&Info> {
    let holds = |info: &Info| {
        info.extents.is_some_and(|e| {
            at.x >= e.x && at.x < e.x + e.width && at.y >= e.y && at.y < e.y + e.height
        })
    };
    let innermost = (0..walked.len())
        .filter(|&i| holds(&walked[i]))
        .max_by_key(|&i| walked[i].depth);
    let mut row = None;
    let mut holder = 0..walked.len();
    if let Some(own) = innermost {
        let mut depth = walked[own].depth;
        for i in (0..own).rev() {
            if walked[i].depth >= depth {
                continue;
            }
            depth = walked[i].depth;
            let inside = i..end(walked, i);
            let worded = inside.clone().any(|k| {
                let info = &walked[k];
                let around = (k..end(walked, k)).contains(&own);
                let words = TEXT_ROLES.contains(&info.role.as_str())
                    || (!info.name.trim().is_empty() && !clickable(info));
                words && !around && !(own..end(walked, own)).contains(&k)
            });
            if !worded {
                continue;
            }
            if walked[i].extents.is_none_or(|e| e.height > TALLEST) {
                holder = inside;
                break;
            }
            row = Some(inside);
        }
    }
    let dialog = dialog_at(walked, at);
    let beside = |info: &Info| {
        info.extents.is_some_and(|e| {
            e.width > 0
                && e.height > 0
                && e.height <= TALLEST
                && (e.y + e.height / 2 - at.y).abs() <= BY
        })
    };
    walked
        .iter()
        .enumerate()
        .filter(|(i, info)| {
            let near = match &row {
                Some(row) => row.contains(i),
                None => holder.contains(i) && beside(info),
            };
            let near = near || (strict && beside(info));
            !is_typed(info) && (near || dialog.as_ref().is_some_and(|d| d.contains(i)))
        })
        .map(|(_, info)| info)
        .collect()
}

/// What a window holds that a control in it acts on, wherever that stands: a mail's text for
/// Send, the total for a purchase, the chosen file for Delete.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Content {
    /// What its fields hold, passwords left out. Compared only, never told.
    pub fields: Vec<String>,
    /// The amounts of money it shows.
    pub amounts: Vec<String>,
    /// What is selected or checked, in words.
    pub selected: Vec<String>,
}

/// How long reading a window's content may take.
const CONTENT_TIME: Duration = Duration::from_millis(1500);

/// The content of `window` ([`Content`]), of the nodes `walked` in it: always its fields, with
/// `strict` the amounts too, with `selection` what is selected. `None` when some can't be read.
pub fn content(
    bus: &A11y,
    window: &Window,
    walked: &[Info],
    strict: bool,
    selection: bool,
) -> Option<Content> {
    let until = Instant::now() + CONTENT_TIME;
    let mut content = Content::default();
    // What was said last: the label a number stands after.
    let mut before = String::new();
    for (i, info) in walked.iter().enumerate() {
        if Instant::now() >= until {
            return None;
        }
        if !shows(info, window) || info.role == PASSWORD {
            continue;
        }
        if info.states.has(States::EDITABLE) {
            content.fields.push(text_of(bus, info)?);
            continue;
        }
        if strict {
            let said = says(bus, info)?;
            content.amounts.extend(amounts(&before, &said));
            if !said.trim().is_empty() {
                before = said;
            }
        }
        let chosen = info.states.has(States::SELECTED) || info.states.has(States::CHECKED);
        if selection && chosen {
            let mut words = info.name.clone();
            if words.trim().is_empty() {
                for inside in walked[i..end(walked, i)].iter().filter(|n| !is_typed(n)) {
                    words += &format!(" {}", says(bus, inside)?);
                }
            }
            let words = title(&words, strict);
            content.selected.push(format!("{} {words}", info.role));
        }
    }
    Some(content)
}

/// Whether the middle of a node is in `window`.
fn shows(info: &Info, window: &Window) -> bool {
    let [ww, wh] = window.size;
    info.extents.is_some_and(|e| {
        let (x, y) = (e.x + e.width / 2, e.y + e.height / 2);
        e.width > 0 && e.height > 0 && x >= 0 && x < ww && y >= 0 && y < wh
    })
}

/// A control's states that say it is on or open, in words.
fn on(states: States) -> Vec<&'static str> {
    [
        (States::CHECKED, "checked"),
        (States::PRESSED, "pressed"),
        (States::SELECTED, "selected"),
        (States::EXPANDED, "expanded"),
    ]
    .into_iter()
    .filter(|(bit, _)| states.has(*bit))
    .map(|(_, word)| word)
    .collect()
}

/// An application's accessible window, as far as it tells which Hyprland window it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Seen {
    name: String,
    size: Option<[i32; 2]>,
    active: bool,
}

/// Which of an application's accessible windows a window is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Which {
    One(usize),
    /// Any of several.
    Several,
    /// Maybe none of them.
    Absent,
}

/// Which of an application's accessible windows is `window`: the one with its title, else the
/// one of its size among those, else the one whose active state matches whether `window` has the
/// keyboard. On Wayland a window's accessible extents give its size but not where it is on screen:
/// Firefox with a second window, while a terminal has the focus, is told apart by title.
///
/// `others` are the other windows of its process, as Hyprland has them. An application may have
/// more than its tree does, and what fits `window` least badly may then be another's: so it must
/// have its title or its size (or no name to go by), and not the title of one of the others; and
/// while there are more windows than the tree has, a title or size that only `window` has.
///
/// Only the window with the user's keyboard focus is active, and the window asked about is often
/// the agent's, which doesn't have it. So the active state is the last thing to go by, and it
/// points to `window` only when that has the keyboard; when it doesn't, it rules the active
/// window out: the user's, in another window of the same application.
fn which(seen: &[Seen], window: &Window, others: &[Window]) -> Which {
    let title = window.title.trim();
    let titled = |s: &Seen| !title.is_empty() && s.name.trim() == title;
    let sized = |s: &Seen| s.size == Some(window.size);
    let missing = others.len() + 1 > seen.len();
    // What tells `window` from the others of its process, where one isn't in the tree.
    let by_title = titled_alone(title, others) || !missing;
    let by_size = !missing || others.iter().all(|o| o.size != window.size);
    let mut left: Vec<usize> = (0..seen.len())
        .filter(|&i| {
            let s = &seen[i];
            let name = s.name.trim();
            let anothers =
                !name.is_empty() && name != title && others.iter().any(|o| o.title.trim() == name);
            let nameless = name.is_empty() && !missing;
            !anothers && ((by_title && titled(s)) || (by_size && sized(s)) || nameless)
        })
        .collect();
    if left.is_empty() {
        return Which::Absent;
    }
    // Each step keeps the windows that match, if any do.
    let has_keyboard = window.has_focus();
    let steps: [&dyn Fn(&Seen) -> bool; 2] = [&titled, &sized];
    for matches in steps {
        if left.iter().any(|&i| matches(&seen[i])) {
            left.retain(|&i| matches(&seen[i]));
        }
        if let [one] = left[..] {
            return Which::One(one);
        }
    }
    left.retain(|&i| seen[i].active == has_keyboard);
    match left[..] {
        [one] => Which::One(one),
        _ => Which::Several,
    }
}

/// Whether none of `others` has the title `title`.
fn titled_alone(title: &str, others: &[Window]) -> bool {
    others.iter().all(|o| o.title.trim() != title)
}

/// The text `window` shows, from the nodes of its walk: text roles inside the window, never inside
/// an editable node, and not what only repeats a control's name (GTK's label in every button).
fn screen_text(
    bus: &A11y,
    nodes: &[Info],
    controls: &[Control],
    window: &Window,
) -> (Vec<String>, bool) {
    let mut lines: Vec<String> = Vec::new();
    let mut used = 0;
    // The depth of the editable node being skipped, if inside one.
    let mut editable: Option<usize> = None;
    for info in nodes {
        if let Some(depth) = editable {
            if info.depth > depth {
                continue;
            }
            editable = None;
        }
        if info.states.has(States::EDITABLE) || info.role == PASSWORD {
            editable = Some(info.depth);
            continue;
        }
        if !TEXT_ROLES.contains(&info.role.as_str()) {
            continue;
        }
        if !shows(info, window) {
            continue;
        }
        let raw = if info.name.trim().is_empty() {
            bus.text(&info.node).unwrap_or_default()
        } else {
            info.name.clone()
        };
        let line = clean(&raw);
        if line.is_empty() || controls.iter().any(|c| c.name == line) || lines.last() == Some(&line)
        {
            continue;
        }
        if used + line.chars().count() > TEXT_BUDGET {
            return (lines, true);
        }
        used += line.chars().count();
        lines.push(line);
    }
    (lines, false)
}

/// One line of text: whitespace collapsed, object placeholders (U+FFFC, where Gecko's text holds a
/// link or image) dropped, and cut at [`LINE_BUDGET`] characters.
fn clean(text: &str) -> String {
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c == '\u{fffc}')
        .filter(|w| !w.is_empty())
        .collect();
    let line = words.join(" ");
    if line.chars().count() <= LINE_BUDGET {
        return line;
    }
    let cut: String = line.chars().take(LINE_BUDGET).collect();
    format!("{cut}…")
}

fn clickable(info: &Info) -> bool {
    if info.states.has(States::EDITABLE) || CLICKABLE.contains(&info.role.as_str()) {
        return true;
    }
    info.states.has(States::FOCUSABLE)
        && !CONTAINERS.contains(&info.role.as_str())
        && !is_nameless_box(info)
}

/// Whether `info` is GTK 4's `generic` without a name: its scrolled boxes take the focus so that the arrows
/// scroll them. Nobody can tell what a click on one would do.
fn is_nameless_box(info: &Info) -> bool {
    info.role == "generic" && info.name.trim().is_empty()
}

/// Whether the node `i` of `walked` is a box without a name that is a control all the same: it has an
/// action that activates it, and holds no control.
fn acts_as_a_whole(
    walked: &[Info],
    i: usize,
    first_action: impl FnOnce() -> Option<String>,
) -> bool {
    is_nameless_box(&walked[i])
        && !walked[i + 1..end(walked, i)].iter().any(clickable)
        && first_action().is_some_and(|name| activates(&name))
}

/// GTK 4's role of a page of a stack, and those of the tabs that show one.
const PAGE: &str = "tab panel";
const TAB_LIST: &str = "tab list";
const TAB: &str = "tab";

/// The furthest that a place in a window can be: cairo's coordinates go no further.
const FURTHEST: i32 = 1 << 23;

/// Takes out of `walked`, a window as read from its top down, what it doesn't show though it says so. GTK 4
/// says of all it has that it shows. Of a stack's pages it leaves out only one that was shown before, and of
/// what was never shown it gives a size that is whatever was in its memory, at the window's corner
/// (`gtk_widget_accessible_get_bounds`).
fn leave_out_hidden(walked: &mut Vec<Info>) {
    let mut out = vec![false; walked.len()];
    let mut holders: Vec<usize> = Vec::new();
    // Each page, by what holds it, and each tab.
    let mut pages: Vec<(usize, usize)> = Vec::new();
    let mut tabs: Vec<(usize, usize)> = Vec::new();
    for i in 0..walked.len() {
        let info = &walked[i];
        while holders
            .last()
            .is_some_and(|&h| walked[h].depth >= info.depth)
        {
            holders.pop();
        }
        if let Some(&above) = holders.last() {
            out[i] = out[above] || never_shown(info, &walked[above]);
            match info.role.as_str() {
                PAGE if !out[i] => pages.push((above, i)),
                TAB if !out[i] && walked[above].role == TAB_LIST => tabs.push((above, i)),
                _ => {}
            }
        }
        holders.push(i);
    }
    for behind in behind(walked, &pages, &tabs) {
        let end = end(walked, behind);
        out[behind..end].fill(true);
    }
    let mut out = out.into_iter();
    walked.retain(|_| !out.next().unwrap_or(false));
}

/// Whether `info`, which is in `above`, was never shown, by its place.
fn never_shown(info: &Info, above: &Info) -> bool {
    let Some(e) = info.extents else {
        return false;
    };
    let far = |at: i32| !(-FURTHEST..=FURTHEST).contains(&at);
    let impossible = [e.x, e.y, e.width, e.height].into_iter().any(far);
    let at_corner = |e: Extents| (e.x, e.y) == (0, 0);
    // A page is where its stack is, or further in.
    impossible
        || (info.role == PAGE && at_corner(e) && above.extents.is_some_and(|a| !at_corner(a)))
}

/// Which of the `pages` are behind another: where several of one stack are left, those that aren't of the tab
/// that is selected, in the row of tabs that has one for each of them. Where two rows have, or two stacks have
/// pages for the same row, it isn't known which belongs to which, so none is.
fn behind(walked: &[Info], pages: &[(usize, usize)], tabs: &[(usize, usize)]) -> Vec<usize> {
    let name = |i: usize| walked[i].name.trim();
    let holders = |of: &[(usize, usize)]| {
        let mut holders: Vec<usize> = of.iter().map(|&(above, _)| above).collect();
        holders.sort_unstable();
        holders.dedup();
        holders
    };
    let rows = holders(tabs);
    let fits = |stack: usize, row: usize| {
        of(pages, stack)
            .all(|page| !name(page).is_empty() && of(tabs, row).any(|tab| name(tab) == name(page)))
    };
    let stacks = holders(pages);
    let mut behind = Vec::new();
    for &stack in &stacks {
        let mut fitting = rows.iter().filter(|&&row| fits(stack, row));
        let (Some(&row), None) = (fitting.next(), fitting.next()) else {
            continue;
        };
        if stacks
            .iter()
            .any(|&other| other != stack && fits(other, row))
        {
            continue;
        }
        let mut selected = of(tabs, row).filter(|&tab| walked[tab].states.has(States::SELECTED));
        let (Some(front), None) = (selected.next(), selected.next()) else {
            continue;
        };
        if of(pages, stack).any(|page| name(page) == name(front)) {
            behind.extend(of(pages, stack).filter(|&page| name(page) != name(front)));
        }
    }
    behind
}

/// Of `pairs` of what holds something and that, those that `holder` holds.
fn of(pairs: &[(usize, usize)], holder: usize) -> impl Iterator<Item = usize> + '_ {
    let its = pairs.iter().filter(move |(above, _)| *above == holder);
    its.map(|&(_, i)| i)
}

/// Whether `info` is an entry that opens a menu: GTK 3 calls those of a menu bar (File, Edit) by the
/// role of the menu itself, and gives only them an action, which opens it as Enter does.
fn opens_menu(info: &Info, first_action: impl FnOnce() -> Option<String>) -> bool {
    info.role == "menu"
        && !info.name.trim().is_empty()
        && first_action().is_some_and(|name| activates(&name))
}

/// How a control was used without the pointer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Activated {
    /// Its own action, by name.
    Action(String),
    /// Its own action, by name, which opened a window of this title: its application answers only
    /// once that is closed again.
    Opened { action: String, window: String },
    /// A text field, given keyboard focus; `selected` when its text was selected, so that typing
    /// replaces it, `confirmed` when its application showed that it took the focus.
    Focus { selected: bool, confirmed: bool },
    /// A text field, given keyboard focus and its caret put before the character `at`, where a click
    /// put it.
    Caret { at: i32, confirmed: bool },
}

impl Activated {
    /// Whether it gave the control keyboard focus.
    pub fn focused(&self) -> bool {
        matches!(self, Activated::Focus { .. } | Activated::Caret { .. })
    }

    /// Whether the application showed that the control took the focus: it hadn't it before, and had
    /// it after.
    pub fn confirmed(&self) -> bool {
        match self {
            Activated::Action(_) | Activated::Opened { .. } => false,
            Activated::Focus { confirmed, .. } | Activated::Caret { confirmed, .. } => *confirmed,
        }
    }

    /// The title of the window it opened, where that is known.
    pub fn opened(&self) -> Option<&str> {
        match self {
            Activated::Opened { window, .. } => Some(window),
            _ => None,
        }
    }

    /// For the record: `action press`, `focus`.
    pub fn describe(&self) -> String {
        match self {
            Activated::Action(name) | Activated::Opened { action: name, .. } => {
                format!("action {name}")
            }
            Activated::Focus {
                selected: false, ..
            } => "focus".into(),
            Activated::Focus { selected: true, .. } => "focus, its text selected".into(),
            Activated::Caret { at, .. } => format!("focus, caret at {at}"),
        }
    }
}

/// Why a control wasn't used, or may not have been.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotUsed {
    /// Nothing was done: a click may do it instead.
    Click(String),
    /// It was told to act and didn't answer, and no window opened. An application answers late when
    /// its action takes its time, so it may well have acted: a click would do it twice.
    Unknown(String),
}

/// Roles of what a click selects, where another key or a second click opens it.
const OPENED_ITEMS: [&str; 4] = ["tree item", "list item", "table cell", "icon"];
/// How long an item may take to show that it is selected.
const SELECTED_WITHIN: Duration = Duration::from_millis(200);

/// Whether the click just made on `control` selected it: an item in a list, a tree or a table that wasn't
/// selected before and is still there. Applications don't tell whether it does more than that.
pub fn selects(bus: &A11y, control: &Control) -> bool {
    if !OPENED_ITEMS.contains(&control.role.as_str()) || control.on.contains(&"selected") {
        return false;
    }
    let until = Instant::now() + SELECTED_WITHIN;
    loop {
        match bus.info(&control.node, 0) {
            Ok(info) if info.states.has(States::SELECTED) => return true,
            Ok(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
            _ => return false,
        }
    }
}

/// Whether the window whose nodes are `walked` is a dialog that picks files: one that says so (GTK's),
/// or a dialog with one of the user's own `folders` in a list, as such a dialog has them at the side.
pub fn picks_files(walked: &[Info], folders: &[String]) -> bool {
    let Some(window) = walked.first() else {
        return false;
    };
    let folder = |info: &Info| {
        OPENED_ITEMS.contains(&info.role.as_str()) && folders.iter().any(|f| *f == info.name.trim())
    };
    window.role == FILE_CHOOSER
        || (DIALOGS.contains(&window.role.as_str()) && walked.iter().any(folder))
}

const FILE_CHOOSER: &str = "file chooser";

/// The same of `window`, of which all is read only when it is a dialog.
pub fn is_file_dialog(
    bus: &A11y,
    hyprland: &Instance,
    window: &Window,
    folders: &[String],
) -> bool {
    let role = frame(bus, hyprland, window).and_then(|frame| Some(bus.info(&frame, 0).ok()?.role));
    role.is_some_and(|role| role == FILE_CHOOSER || DIALOGS.contains(&role.as_str()))
        && read(bus, hyprland, window).is_some_and(|c| picks_files(&c.walked, folders))
}

/// Why `control`, picked from the list, can't be used, if it is disabled now: it may have changed
/// since it was listed. One that doesn't answer is left to [`activate`].
pub fn unusable(bus: &A11y, control: &Control) -> Option<String> {
    let info = bus.info(&control.node, 0).ok()?;
    disabled(&info).then(|| why_disabled(control))
}

pub fn why_disabled(control: &Control) -> String {
    format!("{} is disabled", control.describe())
}

/// Uses `control` the way a screen reader does: a text field gets keyboard focus, anything else
/// its first action, if that is one that activates. The error says why not, and whether the caller
/// may click instead. `opened` tells the title of a window that opened since, if one did.
pub fn activate(
    bus: &A11y,
    control: &Control,
    has_keyboard: bool,
    opened: &mut dyn FnMut() -> Option<String>,
) -> Result<Activated, NotUsed> {
    if control.editable {
        return focus(bus, &control.node, has_keyboard).map_err(NotUsed::Click);
    }
    match press(bus, &control.node, &control.role, opened) {
        Ok(how) => Ok(how),
        // A GTK 4 menu button is a button without actions around a toggle button of the same
        // name that has them: use the child.
        Err(NotUsed::Click(why)) if why == NO_ACTIONS => {
            let children = bus.children(&control.node).unwrap_or_default();
            let tried = children
                .iter()
                .filter(|child| {
                    bus.info(child, 0)
                        .is_ok_and(|i| i.name == control.name && !i.name.is_empty())
                })
                .map(|child| press(bus, child, &control.role, opened));
            first_told(tried).unwrap_or(Err(NotUsed::Click(why)))
        }
        Err(why) => Err(why),
    }
}

/// The outcome of the first control that was told to act, whether it answered or not: no other is
/// `tried` after it. `None` when nothing was done with any.
fn first_told(
    mut tried: impl Iterator<Item = Result<Activated, NotUsed>>,
) -> Option<Result<Activated, NotUsed>> {
    tried.find(|outcome| !matches!(outcome, Err(NotUsed::Click(_))))
}

const NO_ACTIONS: &str = "it has no actions";

/// More roles that hold other things, beyond the [`CONTAINERS`] that [`clickable`] leaves out. A
/// click in one is a click on what it holds, so taking focus, which lists it as a control, doesn't
/// make it the one a click uses. An action that activates it, or editable text, still does.
const HOLDERS: [&str; 28] = [
    "document text",
    "document email",
    "document spreadsheet",
    "document presentation",
    "application",
    "window",
    "dialog",
    "alert",
    "viewport",
    "panel",
    "filler",
    "section",
    "grouping",
    "form",
    "landmark",
    "list",
    "list box",
    "tree",
    "tree table",
    "table",
    "tool bar",
    "menu bar",
    "status bar",
    "page tab list",
    "split pane",
    "paragraph",
    "heading",
    "label",
];

/// The most ancestors walked, as from the object at a point to the control a click there uses.
pub const MAX_ANCESTORS: usize = 64;

/// The control a click at a point uses, as the accessibility tree has it.
#[derive(Debug, Clone)]
pub struct Hit {
    /// The control, with its place in layout coordinates.
    pub control: Control,
    /// The point, in its window's coordinates: where a text field's caret goes.
    pub at: (i32, i32),
}

impl Hit {
    /// A click at `at` (layout coordinates) on `control` of `window`; `None` outside the window.
    pub fn of(control: &Control, window: &Window, at: Point) -> Option<Hit> {
        Some(Hit {
            control: control.clone(),
            at: window_point(window, at)?,
        })
    }
}

/// The control a left click at `at` (layout coordinates) in `window` would use, from the window's
/// accessibility tree: the deepest object there (`Component.GetAccessibleAtPoint`), then the
/// nearest of it and its ancestors that a click uses ([`usable`]). Window coordinates are asked
/// in, as for extents: an application on Wayland knows no other. The error says why there is
/// none, and the caller clicks with the pointer instead.
///
/// Firefox fills in a page's tree once it is asked for, after the page is shown: first there is
/// nothing at the point, then a control without its actions. That is looked up again for
/// [`FILL_WAIT`] at most. Only looking is repeated: nothing is used here.
pub fn at_point(
    bus: &A11y,
    hyprland: &Instance,
    window: &Window,
    at: Point,
) -> Result<Hit, String> {
    let deadline = Instant::now() + FILL_WAIT;
    let look = || {
        let found = look_at(bus, hyprland, window, at);
        let filling = match &found {
            Ok(hit) => !hit.control.editable && bare(bus, &hit.control.node),
            Err(miss) => miss.filling,
        };
        (found, filling)
    };
    look_until_filled(look, || {
        std::thread::sleep(Duration::from_millis(50));
        Instant::now() < deadline
    })
    .map_err(|miss| miss.why)
}

/// How long a tree may take to be filled in once something in it is asked for.
const FILL_WAIT: Duration = Duration::from_millis(400);

/// What `look` finds, once it says that the tree isn't still being filled in or `wait` gives up.
fn look_until_filled<T>(mut look: impl FnMut() -> (T, bool), mut wait: impl FnMut() -> bool) -> T {
    loop {
        let (found, filling) = look();
        if !filling || !wait() {
            return found;
        }
    }
}

/// Whether `node` has no action, nor anything in it.
fn bare(bus: &A11y, node: &Node) -> bool {
    first_action(bus, node).is_none()
        && bus
            .children(node)
            .is_ok_and(|children| children.iter().all(|c| first_action(bus, c).is_none()))
}

/// Why there is no control to use at a point.
struct Miss {
    why: String,
    /// The tree may not have been filled in there yet.
    filling: bool,
}

impl<T: Into<String>> From<T> for Miss {
    fn from(why: T) -> Miss {
        Miss {
            why: why.into(),
            filling: false,
        }
    }
}

/// [`at_point`], looked up once.
fn look_at(bus: &A11y, hyprland: &Instance, window: &Window, at: Point) -> Result<Hit, Miss> {
    let (x, y) = window_point(window, at).ok_or("the point is outside the window")?;
    let frame = frame(bus, hyprland, window)
        .ok_or("its window has no accessibility tree, or can't be told in it")?;
    if !menus::exact_places(bus, &frame) {
        return Err(ROUGH_PLACES.into());
    }
    let deepest = bus
        .deepest_at_point(&frame, x, y)
        .map_err(|e| format!("its accessibility tree can't tell what is there ({e})"))?
        .ok_or_else(|| Miss {
            why: "its accessibility tree has nothing there".into(),
            filling: true,
        })?;
    let info = nearest_usable(ancestry(bus, deepest.clone(), &frame), |info| {
        first_action(bus, &info.node)
    })
    .ok_or_else(|| Miss {
        why: "nothing there can be used without the pointer".into(),
        filling: empty_page(bus, &deepest),
    })?;
    let [wx, wy] = window.at;
    let rect = match info.extents {
        Some(e) => [wx + e.x, wy + e.y, e.width, e.height],
        None => [at.x, at.y, 1, 1],
    };
    let control = Control::of(&info, rect);
    // An answer in other coordinates than asked would use a control somewhere else.
    if !covers(info.extents, x, y) {
        return Err(format!(
            "its accessibility tree answered with {}, which is not at the point",
            control.describe()
        )
        .into());
    }
    // A person's click on a disabled control does nothing; its action might not refuse.
    if control.disabled {
        return Err(why_disabled(&control).into());
    }
    Ok(Hit {
        control,
        at: (x, y),
    })
}

/// Why no control is told by a place.
const ROUGH_PLACES: &str =
    "its application tells only roughly where its controls are, so another may be there";

/// Whether the application of `window` tells exactly where its controls are ([`menus::exact_places`]).
pub fn exact_places(bus: &A11y, window: &Window) -> bool {
    menus::root(bus, window).is_some_and(|root| menus::exact_places(bus, &root))
}

/// The control among those `read` of its window that a click on `control` with the pointer may use in its
/// place, as the places are only rough. What it lies in isn't one, nor what is a part of it, nor another text
/// field, where a click changes nothing. Nor is a row of a list that does nothing itself: a click on one that
/// holds a text field, or no control at all, only moves the focus. `uses` tells of a row without a control,
/// with all that is in it, whether a click there may do more.
pub fn may_press<'a>(
    read: &'a Controls,
    control: &Control,
    uses: impl Fn(&Control, &[Info]) -> bool,
) -> Option<&'a Control> {
    let at = control.center();
    // What is in a node of the window: by the tree, as two that lie in each other by their places needn't.
    let within = |node: &Node| {
        let i = read.walked.iter().position(|info| info.node == *node);
        i.map_or(&[][..], |i| &read.walked[i..end(&read.walked, i)])
    };
    let holds = |all: &[Info], node: &Node| all.iter().any(|info| info.node == *node);
    let its = within(&control.node);
    let acts = |row: &Control, all: &[Info]| {
        let others = read.list.iter().filter(|c| c.role != ROW && !c.disabled);
        let mut inside = others.filter(|c| holds(all, &c.node)).peekable();
        match inside.peek() {
            // A click on the row may be one on the switch in it.
            Some(_) => !inside.any(|c| c.editable),
            None => uses(row, all),
        }
    };
    read.list.iter().filter(|_| control.rough).find(|other| {
        let [x, y, w, h] = other.rect;
        let all = within(&other.node);
        other.node != control.node
            && !other.editable
            && !other.disabled
            && other.has_rough_place()
            && (x - BACK..x + w + ROUGHLY).contains(&at.x)
            && (y - BACK..y + h + ROUGHLY).contains(&at.y)
            && !holds(all, &control.node)
            && !holds(its, &other.node)
            && (other.role != ROW || acts(other, all))
    })
}

/// The role of a row in a list.
const ROW: &str = "list item";

/// Whether `control` has an action of its own that a click on it stands for, or can't tell now.
pub fn acts(bus: &A11y, control: &Control) -> bool {
    match bus.actions(&control.node) {
        Ok(actions) => actions
            .first()
            .is_some_and(|action| activates_as(&control.role, &action.name)),
        Err(e) => e.timed_out(),
    }
}

/// Where a click for a text field landed, by what has the focus after it.
#[derive(Debug, Clone)]
pub enum Landed {
    InField,
    /// This has the focus now.
    Beside(Box<Info>),
    /// Nothing tells.
    Unknown,
}

/// [`KeyFocus::landed`], from what `took` the focus since the click, if anything told, the field as it is
/// `now` and the `whole` window. `is_part` tells whether a node is the field or in it.
fn landed(
    took: Option<Info>,
    has_keyboard: bool,
    is_part: impl Fn(&Node) -> bool,
    now: impl FnOnce() -> Option<Info>,
    whole: impl FnOnce() -> Option<Walk>,
) -> Landed {
    let by = |info: Info| match is_part(&info.node) {
        true => Landed::InField,
        false => Landed::Beside(Box::new(info)),
    };
    if let Some(took) = took {
        return by(took);
    }
    // A click in what has the focus already moves nothing, so nothing is told: that may be the field, or the
    // one beside it. Only the active window can be asked.
    if !has_keyboard {
        return Landed::Unknown;
    }
    if now().is_some_and(|field| field.states.has(States::FOCUSED)) {
        return Landed::InField;
    }
    let focused = whole().and_then(|walk| focused_in(&walk).cloned());
    focused.map_or(Landed::Unknown, by)
}

/// Whether the application of `window` is to be asked what has the focus there, by putting the keyboard on it:
/// one that tells only then ([`menus::tells_with_keyboard`]), and one that tells then too if that is `doubtful`.
pub fn is_asked(bus: &A11y, window: &Window, doubtful: impl FnOnce() -> bool) -> bool {
    menus::root(bus, window).is_some_and(|root| {
        menus::tells_with_keyboard(bus, &root) || (menus::tells_if_asked(bus, &root) && doubtful())
    })
}

/// Whether `node` holds a page, and has nothing in it.
fn empty_page(bus: &A11y, node: &Node) -> bool {
    bus.info(node, 0)
        .is_ok_and(|info| CONTAINERS.contains(&info.role.as_str()))
        && bus.children(node).is_ok_and(|children| children.is_empty())
}

/// Uses the control a click landed on ([`at_point`]) as [`activate`] does, and puts a text
/// field's caret where the click is, as a click would. A field of one line keeps its text
/// selected instead: what is typed next replaces it, wherever in it the click was.
pub fn click(
    bus: &A11y,
    hit: &Hit,
    has_keyboard: bool,
    opened: &mut dyn FnMut() -> Option<String>,
) -> Result<Activated, NotUsed> {
    let how = activate(bus, &hit.control, has_keyboard, opened)?;
    let Activated::Focus {
        selected: false,
        confirmed,
    } = how
    else {
        return Ok(how);
    };
    let node = &hit.control.node;
    let (x, y) = hit.at;
    match bus.offset_at_point(node, x, y) {
        Ok(Some(offset)) if bus.set_caret_offset(node, offset).unwrap_or(false) => {
            Ok(Activated::Caret {
                at: offset,
                confirmed,
            })
        }
        _ => Ok(how),
    }
}

/// Whether `found` at a point is `field`, which takes text, or a part of it that takes the same click.
/// GTK 4 gives the widget inside its entry there, which the tree leaves out otherwise: it takes the
/// focus, and doesn't say that it takes text.
pub fn takes_click(found: &Node, field: &Info, parent: impl Fn(&Node) -> Option<Node>) -> bool {
    field.states.has(States::EDITABLE)
        && !field.states.has(States::DEFUNCT)
        && !disabled(field)
        && is_part_of(found, &field.node, parent)
}

/// Whether `node` is `field` or lies in it, not deeper than the text of an entry.
fn is_part_of(node: &Node, field: &Node, parent: impl Fn(&Node) -> Option<Node>) -> bool {
    const DEEP: usize = 3;
    std::iter::successors(Some(node.clone()), parent)
        .take(DEEP)
        .any(|here| here == *field)
}

/// `at`, in layout coordinates, in `window`'s own coordinates; `None` outside it.
fn window_point(window: &Window, at: Point) -> Option<(i32, i32)> {
    let (x, y) = (at.x - window.at[0], at.y - window.at[1]);
    let [width, height] = window.size;
    (x >= 0 && y >= 0 && x < width && y < height).then_some((x, y))
}

/// Whether `extents` hold the point, in window coordinates. Unknown or empty extents (Gecko gives
/// some objects none) don't tell otherwise.
fn covers(extents: Option<Extents>, x: i32, y: i32) -> bool {
    extents.is_none_or(|e| {
        e.width <= 0
            || e.height <= 0
            || (x >= e.x && x < e.x + e.width && y >= e.y && y < e.y + e.height)
    })
}

/// `from` and its ancestors, read, up to and without the window's frame.
fn ancestry<'a>(bus: &'a A11y, from: Node, frame: &'a Node) -> impl Iterator<Item = Info> + 'a {
    let mut next = Some(from);
    std::iter::from_fn(move || {
        let node = next.take().filter(|n| n != frame)?;
        let info = bus.info(&node, 0).ok()?;
        next = bus.parent(&node).ok().flatten();
        Some(info)
    })
    .take(MAX_ANCESTORS)
}

/// The name of `node`'s first action, if it has any.
fn first_action(bus: &A11y, node: &Node) -> Option<String> {
    bus.actions(node).ok()?.into_iter().next().map(|a| a.name)
}

/// The first of `chain` (the object at a point, then its ancestors) that a click there uses
/// ([`usable`]), unless that only holds what is at the point: a page's own action presses the page,
/// not the text or canvas in it that was meant, so then there is none. `first_action` gives an object's first action; it is asked only of objects that
/// aren't plainly usable, as it costs calls.
fn nearest_usable(
    chain: impl IntoIterator<Item = Info>,
    first_action: impl Fn(&Info) -> Option<String>,
) -> Option<Info> {
    let mut chain = chain.into_iter().enumerate();
    let (above, found) = chain.find(|(_, info)| usable(info, || first_action(info)))?;
    let role = found.role.as_str();
    // Editable text is used by the caret's place in it, whatever holds it.
    let holds = CONTAINERS.contains(&role) || (above > 0 && HOLDERS.contains(&role));
    if holds && !found.states.has(States::EDITABLE) {
        return None;
    }
    // Chromium's action for what no click uses, as a part of a page that scrolls: it does nothing, where a click
    // gives that the keys.
    let does_nothing =
        || first_action(&found).is_some_and(|name| name.eq_ignore_ascii_case("dodefault"));
    if HOLDERS.contains(&role) && !found.states.has(States::EDITABLE) && does_nothing() {
        return None;
    }
    // Gecko's action on text presses the nearest ancestor that takes a click: the whole page, where
    // the page listens for clicks anywhere.
    let presses_ancestor = !clickable(&found)
        && first_action(&found).is_some_and(|name| name.eq_ignore_ascii_case("clickancestor"));
    if presses_ancestor
        && let Some((_, ancestor)) = chain.find(|(_, info)| first_action(info).is_some())
        && CONTAINERS.contains(&ancestor.role.as_str())
    {
        return None;
    }
    Some(found)
}

/// Whether a click on `info` uses it: it is editable text, or a control ([`clickable`]) that
/// isn't there to hold others ([`HOLDERS`]), or its first action (`first_action`) activates it
/// (Gecko's `clickAncestor` on text in a clickable element).
fn usable(info: &Info, first_action: impl FnOnce() -> Option<String>) -> bool {
    info.states.has(States::EDITABLE)
        || (clickable(info) && !HOLDERS.contains(&info.role.as_str()))
        || first_action().is_some_and(|name| activates_as(&info.role, &name))
}

/// Carries out the first action of `node`, a control of `role`, if it is one that activates. A window
/// it `opened` is an answer too, as Qt gives none while a dialog it opened is there.
fn press(
    bus: &A11y,
    node: &Node,
    role: &str,
    opened: &mut dyn FnMut() -> Option<String>,
) -> Result<Activated, NotUsed> {
    let actions = bus.actions(node).unwrap_or_default();
    let first = actions
        .first()
        .ok_or_else(|| NotUsed::Click(NO_ACTIONS.into()))?;
    if !activates_as(role, &first.name) {
        return Err(NotUsed::Click(format!(
            "its first action, {:?}, is not one that activates it",
            first.name
        )));
    }
    let mut window = None;
    let answer = bus.do_action_unless(node, first.index, &mut || {
        window = opened();
        window.is_some()
    });
    answered(&first.name, answer, window)
}

/// What the `answer` to a control's `action` means; there is none when a `window` opened first. Only
/// its own no says that nothing was done: after any error, a timeout above all, it may have been.
fn answered(
    action: &str,
    answer: skyarch_a11y::Result<Option<bool>>,
    window: Option<String>,
) -> Result<Activated, NotUsed> {
    let action = action.to_owned();
    match answer {
        Ok(Some(true)) => Ok(Activated::Action(action)),
        Ok(None) => Ok(Activated::Opened {
            action,
            window: window.unwrap_or_default(),
        }),
        Ok(Some(false)) => Err(NotUsed::Click(format!("it refused its action {action:?}"))),
        Err(e) => Err(NotUsed::Unknown(format!(
            "it was told to {action:?} and gave no answer ({e})"
        ))),
    }
}

fn activates(action: &str) -> bool {
    ACTIVATING.contains(&action.to_lowercase().as_str())
}

/// Whether `action` activates a control of `role`. An item's toggle expands or collapses it (Qt
/// gives tree and list items one), which isn't what a click on it does: opening it.
fn activates_as(role: &str, action: &str) -> bool {
    let item = ITEM_ROLES.contains(&role);
    activates(action) && !(item && TOGGLING.contains(&action.to_lowercase().as_str()))
}

/// Roles of an entry in a list, tree or table.
const ITEM_ROLES: [&str; 5] = [
    "list item",
    "tree item",
    "table cell",
    "table row",
    "tree table cell",
];

/// Actions that expand or collapse an item rather than open it.
const TOGGLING: [&str; 3] = ["toggle", "expand", "collapse"];

/// Gives a text field keyboard focus. The answer says little (Gecko's is always yes, and GTK 4
/// doesn't implement it), so the field's own state decides. Where a window doesn't tell ([`tells`])
/// the field is asked to take the focus all the same, but that isn't confirmed. Nor is it in a window
/// that isn't the active one and doesn't show it in time: GTK 3 and Qt note there what is to have the
/// focus, and it has it when the first key comes. Only what can take the focus gets it. A field
/// of one line gets its text selected, as Tab would select it: focus given this way leaves the caret
/// where it was, and what is typed next would be added to a name the application filled in, not put
/// in its place.
fn focus(bus: &A11y, node: &Node, has_keyboard: bool) -> Result<Activated, String> {
    let tells = has_keyboard || tells(bus, node);
    let before = bus.info(node, 0).ok();
    let untold = !tells && before.as_ref().is_some_and(takes_focus);
    // What it said before the focus was given it says nothing of now.
    let hadnt = before.is_some_and(|info| !info.states.has(States::FOCUSED));
    give_focus(bus, node)?;
    let deadline = Instant::now() + FOCUS_WAIT;
    loop {
        let late = Instant::now() >= deadline;
        if let Ok(info) = bus.info(node, 0)
            && let has = info.states.has(States::FOCUSED)
            && (untold || has || (late && !has_keyboard && takes_focus(&info)))
        {
            let selected = one_line(&info) && bus.select_all(node).unwrap_or(false);
            let confirmed = tells && hadnt && has;
            return Ok(Activated::Focus {
                selected,
                confirmed,
            });
        }
        if late {
            return Err(format!(
                "it was given keyboard focus but didn't report it within {} ms",
                FOCUS_WAIT.as_millis()
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Whether a control can have the focus.
fn takes_focus(info: &Info) -> bool {
    info.states.has(States::FOCUSABLE) && !info.states.has(States::DEFUNCT) && !disabled(info)
}

fn give_focus(bus: &A11y, node: &Node) -> Result<(), String> {
    match bus.grab_focus(node) {
        Ok(true) => Ok(()),
        Ok(false) => Err("it refused keyboard focus".into()),
        Err(e) => Err(format!("it can't be given keyboard focus ({e})")),
    }
}

/// How long typed text may take to show up in its field.
const ARRIVES: Duration = Duration::from_secs(1);
/// How long a field may take to tell that its text was selected.
const SELECTS: Duration = Duration::from_millis(300);
/// The most parts of a field's text read to tell what is in it (the paragraphs of a page's editor).
const MOST_PARTS: usize = 300;

/// How long a control that lost the focus may take to be followed by the event that says what has it.
const MOVES: Duration = Duration::from_millis(100);
/// How often a field is looked at while it is watched for each character.
const WATCH_STEP: Duration = Duration::from_millis(4);

/// Looks whether what is typed arrives in the field it is meant for. In a window that isn't the
/// active one that is the only way to know, as it doesn't say what has the focus. In one with a
/// password field each character is waited for before the next is typed (`watched`): a page may move
/// the focus on at any of them, and what follows would go into the password field, or a password into
/// the field after its own.
pub struct Arriving<'a> {
    field: Box<dyn Shows + 'a>,
    /// What it held; `None` when its text can't be read, and only the focus tells.
    before: Option<Filled>,
    text: &'a str,
    /// After how many of the text's characters it looks whether as many are there.
    looks: Vec<usize>,
    /// The window isn't the active one: how many came is all that tells.
    counts: bool,
    /// Up to which character each is waited for: none when it isn't watched.
    watched: usize,
    patience: Duration,
    /// What the field held when what was typed had last arrived, and how much of it had.
    last: Option<(Filled, usize)>,
    /// Of the characters typed, how many are there, when they aren't all: none known when the field
    /// can't be read any more.
    pub short: Option<Short>,
    /// All that was typed is what the field held before, which doesn't show that it was replaced.
    pub same: bool,
    /// See [`Arriving::may_put_back`].
    looks_back: bool,
    /// The field has the text again that was to be replaced: its application put it there.
    pub put_back: bool,
}

/// Not all that was typed is in the field, or the rest wouldn't be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Short {
    pub typed: usize,
    pub there: Option<usize>,
    /// Another control has the focus now.
    pub moved: bool,
}

/// The field that text is typed into, as [`Arriving`] sees it.
trait Shows {
    fn filled(&self) -> Option<Filled>;
    /// Whether another control of its window has taken the focus, as far as that is told.
    fn lost(&self) -> bool;
}

struct Typed<'a> {
    bus: &'a A11y,
    node: Node,
    /// Only how much is in it is read.
    secret: bool,
    /// Where its window says what has the focus in it: only while it is the active one.
    focus: Option<Holding<'a>>,
}

/// What tells whether a field still has the focus.
struct Holding<'a> {
    watch: &'a FocusWatch,
    pid: u32,
    frame: Option<Node>,
    since: Instant,
    /// It was waited for once what took the focus from it, and nothing did: another window has the
    /// keyboard, or a layer.
    waited: std::cell::Cell<bool>,
}

impl Shows for Typed<'_> {
    fn filled(&self) -> Option<Filled> {
        if !self.secret {
            return filled(self.bus, &self.node);
        }
        let length = usize::try_from(self.bus.text_length(&self.node).ok()?).ok()?;
        let selection = self.bus.selection(&self.node).ok().flatten();
        Some(Filled::hidden(length, selection))
    }

    fn lost(&self) -> bool {
        let Some(focus) = &self.focus else {
            return false;
        };
        let has_it = |info: Info| info.states.has(States::FOCUSED);
        if self.bus.info(&self.node, 0).is_ok_and(has_it) {
            return false;
        }
        let began = Instant::now();
        loop {
            let other = focus.watch.latest_for(self.bus, focus.pid);
            if let Some(other) = other
                && taken(&other, &self.node, focus.frame.as_ref(), focus.since)
            {
                // The choices under a field that is typed into: the text goes on in the field.
                let role = self.bus.info(&other.node, 0).map(|info| info.role);
                return !role.is_ok_and(|role| CHOICES.contains(&role.as_str()));
            }
            if focus.waited.get() || began.elapsed() >= MOVES {
                focus.waited.set(true);
                return false;
            }
            std::thread::sleep(WATCH_STEP);
        }
    }
}

/// What a field may offer to choose from while text is typed into it.
const CHOICES: [&str; 4] = ["list item", "menu item", "tree item", "table cell"];

/// Whether `latest` says that another control than `field` took the focus in its window, `frame`,
/// `since` then. One whose window isn't known may be in it.
fn taken(latest: &Focus, field: &Node, frame: Option<&Node>, since: Instant) -> bool {
    let elsewhere = latest
        .frame
        .as_ref()
        .zip(frame)
        .is_some_and(|(a, b)| a != b);
    latest.node != *field && !elsewhere && latest.at.is_some_and(|at| at >= since)
}

/// How text for a field is looked after.
#[derive(Debug, Clone, Copy)]
pub struct Watch {
    /// Its window is the active one, and says what has the focus.
    pub active: bool,
    /// Its window has a password field, or may have one.
    pub password: bool,
}

/// Whether text in `field` of `window` may end up in a password field or come from one: the window
/// shows one, or it can't be told that it doesn't.
pub fn beside_password(bus: &A11y, hyprland: &Instance, window: &Window, field: &Info) -> bool {
    field.role == PASSWORD
        || frame(bus, hyprland, window)
            .is_none_or(|frame| bus.has_password(&frame, WHOLE) != Some(false))
}

impl KeyFocus {
    /// Looks after `text` that is about to be typed into `field` of `window`, whose own text is all
    /// `replaced`. `None` when nothing can tell whether it arrives.
    #[allow(clippy::too_many_arguments)]
    pub fn arriving<'a>(
        &'a self,
        bus: &'a A11y,
        hyprland: &Instance,
        window: &Window,
        field: &Info,
        replaced: bool,
        text: &'a str,
        watch: Watch,
    ) -> Option<Arriving<'a>> {
        let pid = u32::try_from(window.pid).ok();
        let focus = pid.filter(|_| watch.active).map(|pid| Holding {
            watch: &self.watch,
            pid,
            frame: frame(bus, hyprland, window),
            since: Instant::now(),
            waited: std::cell::Cell::new(false),
        });
        let typed = Typed {
            bus,
            node: field.node.clone(),
            secret: field.role == PASSWORD,
            focus,
        };
        Arriving::new(Box::new(typed), one_line(field), replaced, text, watch)
    }
}

impl<'a> Arriving<'a> {
    fn new(
        field: Box<dyn Shows + 'a>,
        one_line: bool,
        replaced: bool,
        text: &'a str,
        watch: Watch,
    ) -> Option<Arriving<'a>> {
        let mut before = field.filled();
        if let Some(held) = before.as_mut().filter(|_| replaced) {
            // Firefox tells of a selection a little after it was made. That it is gone is the only
            // sign of a text typed over the same one.
            let deadline = Instant::now() + SELECTS;
            while held.selection.is_none() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
                // One that can't be read any more shows with the first character.
                let Some(now) = field.filled() else { break };
                *held = now;
            }
            held.selected = Some(held.chars());
        }
        let before = before.filter(|held| held.selected.is_some());
        if before.is_none() && !(watch.active && watch.password) {
            return None;
        }
        let looks = looks(text, one_line);
        Some(Arriving {
            field,
            before,
            text,
            watched: looks
                .last()
                .copied()
                .filter(|_| watch.password)
                .unwrap_or(0),
            looks,
            counts: !watch.active,
            patience: ARRIVES,
            last: None,
            short: None,
            same: false,
            looks_back: false,
            put_back: false,
        })
    }

    /// The field may write by itself into what is typed there, as its window isn't the active one: Qt's
    /// file dialog puts the name of the file selected in its list into the name field whenever that
    /// selection changes, unless the field has the keyboard, and what is typed changes it.
    pub fn may_put_back(&mut self) {
        self.looks_back = true;
    }

    /// The first `typed` characters were typed: whether to go on.
    pub fn go_on(&mut self, typed: usize) -> bool {
        let watched = typed <= self.watched;
        let counted = self.counts && self.looks.contains(&typed);
        if !watched && !counted {
            return true;
        }
        let expected = self.text.chars().take(typed).filter(|c| *c != '\n').count();
        // After the last one a page may go on to the next field, or to another page.
        let more = self.text.chars().nth(typed).is_some();
        let line_end = self.text.chars().nth(typed - 1) == Some('\n');
        let Some(before) = self.before.clone().filter(|_| !line_end || counted) else {
            // Nothing in the field tells that it was taken.
            std::thread::sleep(Duration::from_millis(20));
            return !more || !self.is_lost(expected, None);
        };
        let deadline = Instant::now() + self.patience;
        loop {
            let now = self.field.filled();
            let last = self.last.as_ref();
            let there = now
                .as_ref()
                .map(|now| arrived(&before, last, now, expected));
            if let Some((now, there)) = now.zip(there) {
                let so_far = self.text.chars().take(typed).filter(|c| *c != '\n');
                if last.is_none() && held_already(&before, &now, so_far) {
                    self.same = !more;
                    return true;
                }
                let changed = !now.is_like(last.map_or(&before, |(then, _)| then));
                self.put_back = self.looks_back && counted && {
                    let so_far = self.text.chars().take(typed).filter(|c| *c != '\n');
                    puts_back(&before, &now, &so_far.collect::<String>())
                };
                if (changed || !watched) && (there >= expected || !counted) && !self.put_back {
                    self.last = Some((now, there.min(expected)));
                    return !more || !self.is_lost(expected, Some(there.min(expected)));
                }
            } else if !self.counts && !more {
                return true;
            }
            if more && self.is_lost(expected, there) {
                return false;
            }
            if Instant::now() >= deadline {
                self.short = Some(Short {
                    typed: expected,
                    there: match self.put_back {
                        true => Some(0),
                        false => there.map(|there| there.min(expected)),
                    },
                    moved: watched && self.field.lost(),
                });
                return false;
            }
            std::thread::sleep(if watched {
                WATCH_STEP
            } else {
                Duration::from_millis(20)
            });
        }
    }

    /// Whether another control has the focus now, when `there` of the `typed` characters are known to
    /// be in the field: the rest isn't typed then.
    fn is_lost(&mut self, typed: usize, there: Option<usize>) -> bool {
        let lost = self.watched > 0 && self.field.lost();
        if lost {
            self.short = Some(Short {
                typed,
                there,
                moved: true,
            });
        }
        lost
    }
}

/// Whether what was typed so far (`text`) is all that a field held `before` and holds `now`, where it
/// isn't told what is selected, as in a window of Firefox's that isn't the active one: nothing shows
/// then whether it took the place of the same text.
fn held_already(before: &Filled, now: &Filled, text: impl Iterator<Item = char>) -> bool {
    let all = before.selection.is_none() && before.selected == Some(before.chars());
    let typed: Vec<char> = text.collect();
    all && now.selection.is_none()
        && now.text == before.text
        && now.secret == before.secret
        && !typed.is_empty()
        && if now.secret {
            now.chars() == typed.len()
        } else {
            now.text.chars().eq(typed)
        }
}

/// Whether a field that `typed` was to replace all of has what it held `before` again.
fn puts_back(before: &Filled, now: &Filled, typed: &str) -> bool {
    let held = &before.text;
    !before.secret
        && !now.secret
        // An address bar that completes it to the same leaves the end selected.
        && now.selection.is_none()
        && !held.is_empty()
        && before.selected == Some(before.chars())
        && now.text.contains(held)
        && !typed.contains(held)
}

/// After how many characters of `text` to look whether they arrived: the first one, before more go
/// astray, and the last before Enter, which may send them or close the page. In a field of one line
/// that is its first newline.
fn looks(text: &str, one_line: bool) -> Vec<usize> {
    let end = if one_line {
        text.split('\n').next().unwrap_or_default()
    } else {
        text.trim_end_matches('\n')
    };
    let first = end.chars().position(|c| c != '\n').map(|i| i + 1);
    let mut looks = Vec::from_iter(first);
    looks.push(end.chars().count());
    looks.dedup();
    looks.retain(|at| *at > 0);
    looks
}

/// What is in a text field. Compared only, never told.
#[derive(Clone, PartialEq, Eq)]
struct Filled {
    /// Its text, without newlines: a page's editor has a paragraph for each line.
    text: String,
    selection: Option<(i32, i32)>,
    /// How much of the text is selected; `None` when that can't be told.
    selected: Option<usize>,
    /// It is a password field's: only its length was read, and `text` stands for that.
    secret: bool,
}

impl Filled {
    /// A password field with `length` characters in it.
    fn hidden(length: usize, selection: Option<(i32, i32)>) -> Filled {
        let text = "•".repeat(length);
        Filled {
            selected: selected(&text, selection, length),
            text,
            selection,
            secret: true,
        }
    }

    fn chars(&self) -> usize {
        self.text.chars().count()
    }

    /// Whether nothing shows that something was typed since it held `then`. How much was selected
    /// may be known for `then` only because the agent did it.
    fn is_like(&self, then: &Filled) -> bool {
        (&self.text, self.selection) == (&then.text, then.selection)
    }
}

/// How many of the `typed` characters came into a field since it held `before`, at least: what was
/// selected then was replaced. `last` is what it held when it was last seen that they arrived, and
/// how many.
fn arrived(before: &Filled, last: Option<&(Filled, usize)>, now: &Filled, typed: usize) -> usize {
    match last {
        // Still the completion of what was typed until then, selected to be typed over.
        Some((then, there)) if now == then && now.selection.is_some() => return *there,
        // It held something else in between, so the same text again is what was typed.
        Some(_) => {}
        None if now.text == before.text && !typed_over(before, now, typed) => return 0,
        None => {}
    }
    let kept = before.chars() - before.selected.unwrap_or_default().min(before.chars());
    now.chars().saturating_sub(kept)
}

/// Whether a field that holds the same text as `before` does so because the `typed` characters took
/// the place of the same ones, which were selected: they aren't any more, or only what the field
/// completed them with is.
fn typed_over(before: &Filled, now: &Filled, typed: usize) -> bool {
    match (before.selection, now.selection) {
        (Some(_), None) => before.selected == Some(typed),
        (Some((from, _)), Some((completed, _))) => {
            usize::try_from(completed - from).is_ok_and(|came| came == typed)
        }
        (None, _) => false,
    }
}

/// The text of `field` and of the paragraphs in it, without line ends.
pub fn text_with_parts(bus: &A11y, field: &Node) -> Option<String> {
    filled(bus, field).map(|filled| filled.text)
}

fn filled(bus: &A11y, field: &Node) -> Option<Filled> {
    let own = bus.text(field).ok()?;
    let selection = bus.selection(field).ok().flatten();
    let mut text = String::new();
    let mut left = MOST_PARTS;
    let mut parts = vec![(field.clone(), own.clone())];
    while let Some((node, part)) = parts.pop() {
        text.extend(part.chars().filter(|c| !LEFT_OUT.contains(c)));
        if !part.contains(OBJECT) {
            continue;
        }
        for child in bus.children(&node).ok()? {
            left = left.checked_sub(1)?;
            // A picture has none.
            if let Ok(part) = bus.text(&child) {
                parts.push((child, part));
            }
        }
    }
    let selected = selected(&own, selection, text.chars().count());
    Some(Filled {
        text,
        selection,
        selected,
        secret: false,
    })
}

/// Where a text holds another object, such as a paragraph with a text of its own.
const OBJECT: char = '\u{fffc}';
const LEFT_OUT: [char; 3] = ['\n', '\r', OBJECT];

/// How much `selection` selects of a field with the text `own` and `all` characters in it and its
/// parts; `None` where it has some of the parts but not everything.
fn selected(own: &str, selection: Option<(i32, i32)>, all: usize) -> Option<usize> {
    let Some((from, to)) = selection else {
        return Some(0);
    };
    let (from, to) = (usize::try_from(from).ok()?, usize::try_from(to).ok()?);
    if from == 0 && to >= own.chars().count() {
        return Some(all);
    }
    let within: Vec<char> = own.chars().take(to).skip(from).collect();
    let counted = within.iter().filter(|c| !LEFT_OUT.contains(c)).count();
    (!within.contains(&OBJECT)).then_some(counted)
}

/// Gives a control the focus it should still have, with a field's caret and selection left as they
/// were: GTK 3 selects all of an entry's text when it is given the focus, also when it has it.
fn focus_kept(bus: &A11y, node: &Node) -> Result<(), String> {
    let field = Field { bus, node };
    // A control without text has neither.
    let before = field.marked();
    give_focus(bus, node)?;
    match before {
        Some(before) => mark_again(&field, before),
        None => Ok(()),
    }
}

/// The caret of a text field, and what is selected, in characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Marked {
    selection: Option<(i32, i32)>,
    caret: i32,
}

/// What [`mark_again`] needs of a text field.
trait Marks {
    fn marked(&self) -> Option<Marked>;
    fn select(&self, from: i32, to: i32);
    fn set_caret(&self, at: i32);
}

struct Field<'a> {
    bus: &'a A11y,
    node: &'a Node,
}

impl Marks for Field<'_> {
    fn marked(&self) -> Option<Marked> {
        Some(Marked {
            selection: self.bus.selection(self.node).ok()?,
            caret: self.bus.caret_offset(self.node).ok()?,
        })
    }

    // Whether it did is seen by reading it again.
    fn select(&self, from: i32, to: i32) {
        let _ = self.bus.select(self.node, from, to);
    }

    fn set_caret(&self, at: i32) {
        let _ = self.bus.set_caret_offset(self.node, at);
    }
}

/// Puts a field's selection and caret back as they were `before`, if they changed. The next key may
/// replace or delete what is selected, so the error says that it couldn't be.
fn mark_again(field: &impl Marks, before: Marked) -> Result<(), String> {
    if field.marked() == Some(before) {
        return Ok(());
    }
    match before.selection {
        None => field.set_caret(before.caret),
        // Shift with an arrow goes on from the end the caret is at.
        Some((start, end)) if before.caret == start => field.select(end, start),
        Some((start, end)) => field.select(start, end),
    }
    if field.marked() == Some(before) {
        Ok(())
    } else {
        Err("what was selected in it can't be selected again".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(name: &str, size: [i32; 2], active: bool) -> Seen {
        Seen {
            name: name.into(),
            size: Some(size),
            active,
        }
    }

    /// A window as Hyprland lists it (its j/clients JSON); focus history 0 has the keyboard.
    fn window(title: &str, size: [i32; 2], focus_history: i64) -> Window {
        serde_json::from_value(serde_json::json!({
            "address": "0x1", "mapped": true, "hidden": false, "at": [0, 0], "size": size,
            "workspace": { "id": 1, "name": "1" }, "floating": false, "monitor": 0,
            "class": "firefox", "title": title, "initialClass": "firefox",
            "initialTitle": title, "pid": 1, "xwayland": false, "fullscreen": 0,
            "focusHistoryID": focus_history,
        }))
        .unwrap()
    }

    #[test]
    fn the_window_is_told_apart_by_title_then_size_then_focus() {
        // Firefox with two windows, neither active: a terminal has the focus.
        let firefox = [
            seen("BBC News — Mozilla Firefox", [2518, 1120], false),
            seen("Hyprland - ArchWiki — Mozilla Firefox", [1253, 1120], false),
        ];
        let wiki = window("Hyprland - ArchWiki — Mozilla Firefox", [1253, 1120], 1);
        assert_eq!(which(&firefox, &wiki, &[]), Which::One(1));
        // The title changed between the two reads (a page loading): its size still tells.
        assert_eq!(
            which(&firefox, &window("Loading…", [2518, 1120], 1), &[]),
            Which::One(0)
        );
        // Two of a title, told apart by size.
        let twins = [
            seen("New Tab — Mozilla Firefox", [1253, 1120], false),
            seen("New Tab — Mozilla Firefox", [2518, 1120], false),
            seen("BBC News — Mozilla Firefox", [2518, 1120], false),
        ];
        let tab = window("New Tab — Mozilla Firefox", [2518, 1120], 1);
        assert_eq!(which(&twins, &tab, &[]), Which::One(1));
        // Two of a size, no title to go by, and the window has the keyboard: the active one.
        let same = [seen("a", [800, 600], false), seen("b", [800, 600], true)];
        assert_eq!(
            which(&same, &window("c", [800, 600], 0), &[]),
            Which::One(1)
        );
        // Nothing tells them apart: no window rather than the wrong one.
        let unknown = [seen("a", [800, 600], false), seen("b", [800, 600], false)];
        assert_eq!(
            which(&unknown, &window("c", [800, 600], 1), &[]),
            Which::Several
        );
        assert_eq!(
            which(&unknown, &window("c", [800, 600], 0), &[]),
            Which::Several
        );
    }

    #[test]
    fn a_window_missing_in_the_tree_isnt_taken_for_one_that_is_there() {
        // Firefox's tree has its main window; a GTK dialog of its own isn't in it.
        let main = "Sign in — Mozilla Firefox";
        let tree = [seen(main, [1253, 1120], false)];
        let browser = window(main, [1253, 1120], 1);
        let dialog = window("Print", [600, 700], 0);
        let find = |tree: &[Seen], window: &Window, other: &Window| {
            which(tree, window, std::slice::from_ref(other))
        };
        assert_eq!(find(&tree, &dialog, &browser), Which::Absent);
        assert_eq!(find(&tree, &browser, &dialog), Which::One(0));
        // Tiled beside it, at the same size.
        let tiled = window("Print", [1253, 1120], 0);
        assert_eq!(find(&tree, &tiled, &browser), Which::Absent);
        // Its page's title changed between the two reads: only its size may tell, if no other
        // window has it.
        let loading = window("Loading…", [1253, 1120], 1);
        assert_eq!(find(&tree, &loading, &dialog), Which::One(0));
        assert_eq!(find(&tree, &loading, &tiled), Which::Absent);
        assert_eq!(find(&tree, &tiled, &loading), Which::Absent);
        // Both with one title: which of them the tree has isn't told by it.
        let same = window(main, [600, 700], 0);
        let other_size = window(main, [800, 700], 1);
        assert_eq!(find(&tree, &same, &other_size), Which::Absent);
        // Two main windows, and the dialog: not the one the user isn't in.
        let two = [
            seen(main, [1253, 1120], true),
            seen("Search — Mozilla Firefox", [1253, 1120], false),
        ];
        let search = window("Search — Mozilla Firefox", [1253, 1120], 2);
        assert_eq!(which(&two, &dialog, &[browser, search]), Which::Absent);
    }

    #[test]
    fn the_only_window_still_has_to_fit() {
        let alone = |name: &str, size| {
            which(
                &[seen(name, size, true)],
                &window("Notes", [800, 600], 0),
                &[],
            )
        };
        assert_eq!(alone("Notes", [800, 600]), Which::One(0));
        // GTK's shadows count in one size and not the other; a title may have just changed.
        assert_eq!(alone("Notes", [852, 652]), Which::One(0));
        assert_eq!(alone("Notes *", [800, 600]), Which::One(0));
        // An application that gives its window no name.
        assert_eq!(alone("", [0, 0]), Which::One(0));
        // Neither: it may be one that has just closed.
        assert_eq!(alone("Preferences", [400, 300]), Which::Absent);
        // More in the tree than Hyprland has (GTK 3's menus): told as before.
        let menu = [seen("Notes", [800, 600], true), seen("", [120, 200], false)];
        assert_eq!(
            which(&menu, &window("Notes", [800, 600], 0), &[]),
            Which::One(0)
        );
    }

    #[test]
    fn the_agents_window_is_not_the_users_active_one() {
        // The user browses in one Firefox window (active), the agent works in the other, tiled
        // beside it at the same size.
        let firefox = [
            seen("BBC News — Mozilla Firefox", [1253, 1120], true),
            seen("Hyprland - ArchWiki — Mozilla Firefox", [1253, 1120], false),
        ];
        let agents = window("Hyprland - ArchWiki — Mozilla Firefox", [1253, 1120], 1);
        assert_eq!(which(&firefox, &agents, &[]), Which::One(1));
        // Its title changed while it loads: not the active one, which has the keyboard.
        let loading = window("Loading…", [1253, 1120], 1);
        assert_eq!(which(&firefox, &loading, &[]), Which::One(1));
        // Both on the same page: still the one without the keyboard.
        let twins = [
            seen("New Tab — Mozilla Firefox", [1253, 1120], true),
            seen("New Tab — Mozilla Firefox", [1253, 1120], false),
        ];
        let tab = window("New Tab — Mozilla Firefox", [1253, 1120], 1);
        assert_eq!(which(&twins, &tab, &[]), Which::One(1));
        // The user's own window, asked about while it has the keyboard: the active one.
        let users = window("New Tab — Mozilla Firefox", [1253, 1120], 0);
        assert_eq!(which(&twins, &users, &[]), Which::One(0));
    }

    /// A window as read whole: its objects with their depth, the window itself first.
    fn walk(nodes: &[(usize, Info)]) -> Walk {
        Walk {
            nodes: nodes
                .iter()
                .map(|(depth, info)| Info {
                    depth: *depth,
                    ..info.clone()
                })
                .collect(),
            calls: 0,
            took: Duration::ZERO,
            truncated: false,
            unread: 0,
        }
    }

    fn focus_on(info: &Info) -> (Focus, Info) {
        let focus = Focus {
            node: info.node.clone(),
            frame: None,
            at: Some(Instant::now()),
        };
        (focus, info.clone())
    }

    /// The sign-in page's window, with nothing in it saying that it is focused.
    fn sign_in() -> Walk {
        walk(&[
            (0, info("window", "frame", &[])),
            (1, info("page", "document web", &[])),
            (2, info("name", "entry", &[States::EDITABLE])),
            (2, info("password", PASSWORD, &[States::EDITABLE])),
        ])
    }

    fn search() -> Walk {
        walk(&[
            (0, info("window", "frame", &[])),
            (1, info("search", "entry", &[States::EDITABLE])),
        ])
    }

    /// A window's focus as events tell it, one after another as time passes, and what is in it.
    struct Told {
        /// What took focus last, from this much waiting on.
        latest: Vec<(Duration, (Focus, Info))>,
        has_password: Option<bool>,
        whole: Vec<(Node, Walk)>,
        waited: std::cell::Cell<Duration>,
        /// How often the window was searched or read.
        read: std::cell::Cell<usize>,
        /// Whether it shows another page than the one the controls are in.
        elsewhere: std::cell::Cell<bool>,
        /// Whether it says what has the focus while it isn't the active window.
        tells: bool,
        /// Since when it told, as it was asked.
        told: std::cell::Cell<Option<Instant>>,
        /// Whether its own application said that a web view has the focus.
        itself: bool,
    }

    impl Told {
        fn new(latest: Option<(Focus, Info)>, has_password: Option<bool>) -> Told {
            Told {
                latest: latest.into_iter().map(|l| (Duration::ZERO, l)).collect(),
                has_password,
                whole: Vec::new(),
                waited: Default::default(),
                read: Default::default(),
                elsewhere: Default::default(),
                tells: true,
                told: Default::default(),
                itself: false,
            }
        }

        /// A window with `walk` in it, in which nothing was seen to take focus.
        fn silent(frame: &Node, walk: Walk) -> Told {
            let mut told = Told::new(None, None);
            told.whole.push((frame.clone(), walk));
            told
        }

        fn after(mut self, wait: u64, found: (Focus, Info)) -> Told {
            self.latest.push((Duration::from_millis(wait), found));
            self
        }

        fn reach(&self, has_keyboard: bool, clicked: Option<&Clicked>) -> Reached {
            self.reach_after(has_keyboard, clicked, false)
        }

        fn reach_after(
            &self,
            has_keyboard: bool,
            clicked: Option<&Clicked>,
            sent: bool,
        ) -> Reached {
            let window = info("window", "frame", &[]).node;
            let windows = [window.clone(), info("other", "frame", &[]).node];
            super::reach(
                self,
                &Frame::Told(window),
                &windows,
                has_keyboard,
                clicked,
                sent,
            )
        }
    }

    impl Reads for Told {
        fn latest(&self, frame: &Node) -> Option<(Focus, Info)> {
            assert_eq!(*frame, info("window", "frame", &[]).node);
            let latest = self.latest.iter().rev();
            latest
                .filter(|(from, _)| *from <= self.waited.get())
                .map(|(_, found)| found.clone())
                .next()
        }

        fn told_itself(&self, _: &Node, _: &Focus) -> bool {
            self.itself
        }

        fn tells(&self, _: &Node) -> bool {
            self.tells
        }

        fn has_password(&self, _: &Node) -> Option<bool> {
            self.read.set(self.read.get() + 1);
            self.has_password
        }

        fn whole(&self, frame: &Node) -> Walk {
            self.read.set(self.read.get() + 1);
            let (_, walk) = self
                .whole
                .iter()
                .find(|(node, _)| node == frame)
                .expect("read whole, though its focus is known");
            walk.clone()
        }

        fn on_screen(&self, _: &Node) -> bool {
            !self.elsewhere.get()
        }

        fn wait(&self, time: Duration) {
            self.waited.set(self.waited.get() + time);
        }

        fn told(&self) -> Option<Instant> {
            self.told.get()
        }
    }

    fn click(at: Instant, on: Option<(i32, i32)>) -> Clicked {
        Clicked {
            at,
            by: ASKED,
            on,
            rough: false,
            given: None,
            picked: None,
            confirmed: false,
            typed: false,
            asked: false,
            landed: false,
            held: None,
        }
    }

    fn role(reached: Reached) -> Result<String, Unsure> {
        reached.map(|(_, info)| info.role)
    }

    #[test]
    fn keys_reach_the_focus_in_their_own_window() {
        // The agent's window while the user is in the other: its field says it is unfocused.
        let password = info("password", PASSWORD, &[States::EDITABLE]);
        let told = Told::new(Some(focus_on(&password)), Some(true));
        assert_eq!(role(told.reach(false, None)), Ok(PASSWORD.into()));
        assert_eq!(told.read.get(), 0);
        // With the keyboard, a control that says it is unfocused isn't the one.
        let name = info("name", "entry", &[States::EDITABLE]);
        let window = info("window", "frame", &[]).node;
        let mut told = Told::silent(&window, sign_in());
        told.latest = vec![(Duration::ZERO, focus_on(&name))];
        assert_eq!(role(told.reach(true, None)), Err(Unsure::MaybePassword));
        // The one that says so is, though no event told.
        let mut walk = sign_in();
        walk.nodes[3].states = States(1 << States::EDITABLE | 1 << States::FOCUSED);
        let (focus, info) = Told::silent(&window, walk).reach(true, None).unwrap();
        assert_eq!(info.role, PASSWORD);
        assert!(focus.at.is_none());
    }

    #[test]
    fn a_web_view_is_told_by_the_process_that_draws_in_it() {
        let node = |bus: &str, path: &str| Node::new(bus, path).unwrap();
        // As WebKitGTK 6 has it: the view, a node of its own, and the page's process.
        let below = |here: &Node| match here.path.as_str() {
            "/view" => Some(vec![node(":1.1", "/socket"), node(":1.1", "/input")]),
            "/socket" => Some(vec![node(":1.2", "/page")]),
            "/input" | "/button" => Some(Vec::new()),
            "/row" => Some(vec![node(":1.1", "/button")]),
            _ => None,
        };
        let embedded = |path: &str| embedded_in(&node(":1.1", path), below);
        assert_eq!(embedded("/view"), Some(Some(node(":1.2", "/page"))));
        assert_eq!(embedded("/row"), Some(None));
        assert_eq!(embedded("/button"), Some(None));
        assert_eq!(embedded("/gone"), None);
    }

    #[test]
    fn the_keys_for_a_web_view_go_to_what_has_the_focus_in_its_page() {
        let view = || focus_on(&info("view", "generic", &[States::FOCUSED]));
        let page = |fields: &[(usize, Info)]| {
            let above = [
                (0, view().1),
                (1, info("page", "document web", &[States::FOCUSED])),
            ];
            walk(&[&above[..], fields].concat())
        };
        let on = [States::EDITABLE, States::FOCUSED];
        for role in ["entry", PASSWORD] {
            let fields = [
                (2, info("other", "entry", &[States::EDITABLE])),
                (2, info("field", role, &on)),
            ];
            let (focus, found) = in_view(view(), &page(&fields)).unwrap();
            assert_eq!((found.role.as_str(), &focus.node), (role, &found.node));
            // Since its application said that the view has it.
            assert_eq!(focus.at.is_some(), view().0.at.is_some());
        }
        // None of them: the page has it, or nothing in it.
        let fields = [(2, info("other", "entry", &[States::EDITABLE]))];
        let found = in_view(view(), &page(&fields)).unwrap().1;
        assert_eq!(found.role, "document web");
        let mut none = page(&fields);
        none.nodes[1].states = States(0);
        assert_eq!(in_view(view(), &none).unwrap().1.role, "generic");
        // One that isn't filled in yet, wasn't read to its end, or names two: it can't be told.
        assert!(in_view(view(), &page(&[])).is_none());
        let mut cut = none;
        cut.truncated = true;
        assert!(in_view(view(), &cut).is_none());
        let two = [(2, info("a", "entry", &on)), (2, info("b", PASSWORD, &on))];
        assert!(in_view(view(), &page(&two)).is_none());
    }

    #[test]
    fn a_page_is_believed_beside_a_password_field_only_by_its_applications_word() {
        let mut name = focus_on(&info("name", "entry", &[States::EDITABLE, States::FOCUSED]));
        name.0.node.bus = ":1.77".into();
        let asked = Instant::now();
        name.0.at = Some(asked);
        let mut told = Told::new(Some(name), Some(true));
        told.told.set(Some(asked));
        // The page's own process says so, and what the window was asked for came before it.
        assert_eq!(
            role(told.reach_after(false, None, true)),
            Err(Unsure::MaybePassword)
        );
        told.itself = true;
        assert_eq!(
            role(told.reach_after(false, None, true)),
            Ok("entry".into())
        );
        // From before the last keys it isn't enough.
        told.told.set(None);
        assert_eq!(
            role(told.reach_after(false, None, true)),
            Err(Unsure::MaybePassword)
        );
    }

    #[test]
    fn the_last_focus_reported_isnt_enough_beside_a_password_field() {
        let name = info("name", "entry", &[States::EDITABLE]);
        let focused = info("name", "entry", &[States::EDITABLE, States::FOCUSED]);
        // A hidden sign-in page may have moved its focus on to the password with no event.
        let told = Told::new(Some(focus_on(&name)), Some(true));
        assert_eq!(role(told.reach(false, None)), Err(Unsure::MaybePassword));
        assert_eq!(told.waited.get(), Duration::ZERO);
        // Nor when it can't be told whether there is one.
        let told = Told::new(Some(focus_on(&name)), None);
        assert_eq!(role(told.reach(false, None)), Err(Unsure::MaybePassword));
        // Without one it is, as before, and nothing is waited for.
        let told = Told::new(Some(focus_on(&name)), Some(false));
        let old = click(Instant::now(), None);
        assert_eq!(role(told.reach(false, Some(&old))), Ok("entry".into()));
        assert_eq!(told.waited.get(), Duration::ZERO);
        // It says itself that it is focused: the window isn't even searched.
        let told = Told::new(Some(focus_on(&focused)), Some(true));
        assert_eq!(role(told.reach(false, None)), Ok("entry".into()));
        assert_eq!(role(told.reach(true, None)), Ok("entry".into()));
        assert_eq!(told.read.get(), 0);
    }

    #[test]
    fn a_click_confirms_the_focus_it_gave() {
        let name = info("name", "entry", &[States::EDITABLE]);
        let before = focus_on(&name);
        let clicked = click(Instant::now(), None);
        // Reported since the click.
        let told = Told::new(Some(focus_on(&name)), Some(true));
        assert_eq!(role(told.reach(false, Some(&clicked))), Ok("entry".into()));
        assert_eq!(told.read.get(), 0);
        // The click was on the control that had it already, which reports nothing.
        let mut placed = before.clone();
        placed.1.extents = Some(Extents {
            x: 10,
            y: 10,
            width: 200,
            height: 30,
        });
        placed.1.states = States(1 << States::EDITABLE | 1 << States::FOCUSED);
        let told = Told::new(Some(placed.clone()), Some(true));
        let on_it = click(Instant::now(), Some((50, 20)));
        assert_eq!(role(told.reach(true, Some(&on_it))), Ok("entry".into()));
        // Only the active window's page surely gave it the focus.
        assert_eq!(
            role(told.reach(false, Some(&on_it))),
            Err(Unsure::MaybePassword)
        );
        let beside = click(Instant::now(), Some((50, 60)));
        let told = Told::new(Some(placed), Some(true));
        assert_eq!(
            role(told.reach(true, Some(&beside))),
            Err(Unsure::MaybePassword)
        );
    }

    #[test]
    fn the_place_of_a_click_proves_nothing_where_places_are_rough() {
        let mut field = long_ago(&info("name", "entry", &[States::EDITABLE, States::FOCUSED]));
        field.1.extents = Some(Extents {
            x: 10,
            y: 10,
            width: 200,
            height: 30,
        });
        let on_it = click(Instant::now(), Some((50, 20)));
        let rough = Clicked {
            rough: true,
            ..on_it.clone()
        };
        // It says it has the focus, from before the click, which may have gone to the field below.
        let judged = |clicked: &Clicked| {
            let told = Told::new(Some(field.clone()), Some(true));
            role(told.reach(true, Some(clicked)))
        };
        assert_eq!(judged(&on_it), Ok("entry".into()));
        assert_eq!(judged(&rough), Err(Unsure::MaybePassword));
        // What is told since does.
        let told = Told::new(Some(focus_on(&field.1)), Some(true));
        let rough = Clicked {
            at: Instant::now()
                .checked_sub(Duration::from_millis(50))
                .unwrap(),
            ..rough
        };
        let told = Told {
            latest: vec![(
                Duration::ZERO,
                (
                    Focus {
                        at: Some(Instant::now()),
                        ..told.latest[0].1.0.clone()
                    },
                    field.1.clone(),
                ),
            )],
            ..told
        };
        assert_eq!(role(told.reach(true, Some(&rough))), Ok("entry".into()));
    }

    #[test]
    fn what_a_click_gave_the_focus_is_known_after_the_answer() {
        let mut work = Work::new(false, true);
        let open = [work.page.clone(), work.other.clone()];
        let at = Point { x: 30, y: 40 };
        work.keys.clicking(Some(&work.page), &open, ASKED, Some(at));
        work.keys.clicking_roughly(&work.page);
        // It says nothing of it yet.
        let _ = work.judged();
        assert!(work.keys.clicked_into(&work.page, ASKED).is_none());
        work.told.latest[0].1.0.at = Some(Instant::now());
        work.keys.read_again();
        assert_eq!(work.judged(), Ok("name".into()));
        work.keys.answered();
        let into = |by| work.keys.clicked_into(&work.page, by).map(|i| i.name);
        assert_eq!(into(ASKED), Some("name".into()));
        assert_eq!(into(Some(2)), None);
    }

    #[test]
    fn text_right_after_a_click_waits_for_the_focus_it_gives() {
        let name = info("name", "entry", &[States::EDITABLE, States::FOCUSED]);
        let password = info("password", PASSWORD, &[States::EDITABLE, States::FOCUSED]);
        let before = focus_on(&name);
        let clicked = click(Instant::now(), None);
        // The name still says it is focused; the password's event comes 100 ms later.
        for has_keyboard in [true, false] {
            let told = Told::new(Some(before.clone()), Some(true)).after(100, focus_on(&password));
            assert_eq!(
                role(told.reach(has_keyboard, Some(&clicked))),
                Ok(PASSWORD.into())
            );
            assert_eq!(told.waited.get(), Duration::from_millis(100));
            // It never comes.
            let told = Told::new(Some(before.clone()), Some(true));
            assert_eq!(
                role(told.reach(has_keyboard, Some(&clicked))),
                Err(Unsure::MaybePassword)
            );
            assert_eq!(told.waited.get(), CLICK_WAIT);
        }
        // Without an event before, what says it is focused may be from before the click too.
        let mut walk = sign_in();
        walk.nodes[2].states = States(1 << States::EDITABLE | 1 << States::FOCUSED);
        let window = info("window", "frame", &[]).node;
        let told = Told::silent(&window, walk);
        assert_eq!(
            role(told.reach(true, Some(&clicked))),
            Err(Unsure::MaybePassword)
        );
        assert_eq!(role(told.reach(true, None)), Ok("entry".into()));
        // Long after a click, what says it is focused is.
        if let Some(long_ago) = Instant::now().checked_sub(CLICK_LANDS) {
            let mut later = before;
            later.0.at = long_ago.checked_sub(CLICK_LANDS);
            let told = Told::new(Some(later), Some(true));
            let clicked = click(long_ago, None);
            assert_eq!(role(told.reach(true, Some(&clicked))), Ok("entry".into()));
        }
    }

    #[test]
    fn the_focus_is_read_once_for_an_action() {
        let page = window("Sign in", [800, 600], 1);
        let name = info("name", "entry", &[States::EDITABLE]);
        let keys = KeyFocus::new(FocusWatch::default());
        assert!(keys.judged(&page).is_none());
        let reading = Reading {
            window: page.address,
            title: page.title.clone(),
            has_keyboard: false,
            count: 3,
            at: Instant::now(),
            spent: false,
            reached: Ok(focus_on(&name)),
            given: None,
            picked: None,
            moved_on: false,
            by_answer: false,
        };
        lock(&keys.readings).insert(page.address, reading);
        let holds = |window: &Window, has_keyboard, count| {
            let read = keys.last(&page).unwrap();
            read.holds(window, has_keyboard, count)
        };
        assert!(holds(&page, false, 3));
        // Focus moved somewhere, the page is another, or the window got the keyboard.
        assert!(!holds(&page, false, 4));
        assert!(!holds(&window("Welcome", [800, 600], 1), false, 3));
        assert!(!holds(&page, true, 3));
        // The person answered an approval: a moment ago isn't now.
        keys.read_again();
        assert!(!holds(&page, false, 3));
        lock(&keys.readings).get_mut(&page.address).unwrap().spent = false;
        // Once the agent acts it is read again, but the text goes by the field it was judged for.
        let open = [page.clone()];
        let clicked = || lock(&keys.done)[&page.address].clicked.is_some();
        keys.clicking(Some(&page), &open, ASKED, Some(Point { x: 5, y: 5 }));
        assert!(clicked());
        assert!(!holds(&page, false, 3));
        assert_eq!(keys.judged(&page).unwrap().1.name, "name");
        // A key may move the focus: the click no longer says where it is.
        keys.acting(Some(&page), &open, ASKED, &key(&["tab"]));
        assert!(!clicked());
    }

    fn key(combos: &[&str]) -> Action {
        Action::Key {
            combos: combos.iter().map(|c| (*c).into()).collect(),
        }
    }

    fn text(text: &str) -> Action {
        Action::Type { text: text.into() }
    }

    /// The request the tests' actions are for.
    const ASKED: Option<u32> = Some(1);

    /// A window as the agent works in it, action by action.
    struct Work {
        keys: KeyFocus,
        page: Window,
        /// Another window that is open.
        other: Window,
        has_keyboard: bool,
        /// What it tells of its focus, whatever the agent does.
        told: Told,
    }

    impl Work {
        /// A window whose application says what has the focus, active or not. Its name field says it
        /// is focused, and goes on saying so.
        fn new(has_keyboard: bool, has_password: bool) -> Work {
            let name = info("name", "entry", &[States::EDITABLE, States::FOCUSED]);
            let keys = KeyFocus::new(FocusWatch::default());
            let mut other = window("Notes", [800, 600], 2);
            other.address = "0x2".parse().unwrap();
            Work {
                keys,
                page: window("Sign in", [800, 600], 1),
                other,
                has_keyboard,
                told: Told::new(Some(long_ago(&name)), Some(has_password)),
            }
        }

        /// Firefox's, which says nothing while it isn't active.
        fn firefox(has_keyboard: bool, has_password: bool) -> Work {
            let mut work = Work::new(has_keyboard, has_password);
            work.told.tells = false;
            work
        }

        /// What the next action is judged on.
        fn judged(&self) -> Result<String, Unsure> {
            self.judged_in(&self.page, ASKED)
        }

        fn judged_in(&self, page: &Window, by: Option<u32>) -> Result<String, Unsure> {
            let shown = |node: &Node| {
                let elsewhere = self.told.elsewhere.get();
                (!elsewhere).then(|| Info {
                    node: node.clone(),
                    ..info("given", "entry", &[States::EDITABLE])
                })
            };
            let asked = self.keys.asked_lately(page).filter(|asked| asked.told);
            self.told.told.set(asked.as_ref().map(|asked| asked.at));
            let reached =
                self.keys
                    .read_as(page, self.has_keyboard, by, 0, shown, |clicked, sent| {
                        let given = clicked.and_then(|c| c.given.clone());
                        if let Some(node) = given.filter(|_| asked.is_none()) {
                            // As `Screen` puts it before what was told until then.
                            let mut field = Info {
                                node: node.clone(),
                                ..info("given", "entry", &[States::EDITABLE])
                            };
                            if self.has_keyboard {
                                field.states = States(field.states.0 | 1 << States::FOCUSED);
                            }
                            let told = Told {
                                whole: self.told.whole.clone(),
                                elsewhere: self.told.elsewhere.clone(),
                                tells: self.told.tells,
                                ..Told::new(Some(long_ago(&field)), self.told.has_password)
                            };
                            return told.reach_after(self.has_keyboard, clicked, sent);
                        }
                        self.told.reach_after(self.has_keyboard, clicked, sent)
                    });
            reached.map(|(_, info)| info.name)
        }

        fn acts(&self, action: &Action) {
            self.acts_in(&self.page, action);
        }

        fn acts_in(&self, window: &Window, action: &Action) {
            let open = [self.page.clone(), self.other.clone()];
            self.keys.acting(Some(window), &open, ASKED, action);
        }

        /// The agent picks a field by its number.
        fn picks(&self, field: &str) -> Node {
            self.clicks_in(&self.page);
            let node = info(field, "entry", &[]).node;
            self.keys.given_with(
                &self.page,
                &node,
                !self.has_keyboard && self.told.tells,
                None,
            );
            node
        }

        /// The same in a window behind of GTK 3 or Qt, or one under skyarch's card, which only notes it.
        fn picks_unsure(&self, field: &str) -> Node {
            self.clicks_in(&self.page);
            let node = info(field, "entry", &[]).node;
            self.keys.given_with(&self.page, &node, false, None);
            node
        }

        /// The agent picks a field by its number, in GTK 4, where the pointer clicks it.
        fn clicks(&self, field: &str) -> Node {
            let open = [self.page.clone(), self.other.clone()];
            let at = Some(Point { x: 30, y: 40 });
            self.keys.clicking(Some(&self.page), &open, ASKED, at);
            self.keys.clicking_roughly(&self.page);
            let field = info(field, "entry", &[States::EDITABLE]);
            self.keys.picked(&self.page, Some(field.clone()));
            field.node
        }

        /// The window is asked what has the focus, and says that `field` does, or nothing.
        fn asked(&mut self, field: Option<&Info>) {
            let at = Instant::now();
            if let Some(field) = field {
                self.told.latest = vec![(Duration::ZERO, focus_on(field))];
            }
            let told = field.is_some();
            let frame = info("window", "frame", &[]).node;
            self.keys.answers(&self.page, Asked { frame, at, told });
        }

        /// What the text was picked for, and what has the focus instead.
        fn beside(&self) -> Option<(String, String)> {
            let beside = self
                .keys
                .beside_picked(&self.page, ASKED, |node, field| node == field);
            beside.map(|(field, took)| (field.name, took.name))
        }

        /// All that was done and told is `ago`.
        fn passes(&self, ago: Duration) {
            let back = |at: &mut Instant| *at = at.checked_sub(ago).unwrap();
            for done in lock(&self.keys.done).values_mut() {
                if let Some(clicked) = &mut done.clicked {
                    back(&mut clicked.at);
                }
            }
            for asked in lock(&self.keys.asked).values_mut() {
                back(&mut asked.at);
            }
            for read in lock(&self.keys.readings).values_mut() {
                back(&mut read.at);
            }
        }

        fn clicks_in(&self, window: &Window) {
            let open = [self.page.clone(), self.other.clone()];
            self.keys.clicking(Some(window), &open, ASKED, None);
        }

        /// The field the next action is for.
        fn node(&self) -> Node {
            assert!(self.judged().is_ok());
            self.keys.aimed(&self.page).unwrap().node
        }

        /// Whether text typed now takes the place of what the field holds.
        fn replaces(&self) -> bool {
            let _ = self.judged();
            let field = self.keys.aimed(&self.page).unwrap();
            self.keys.replaces(&self.page, ASKED, &field)
        }

        /// The field the next action is meant for, when it isn't known whether it gets it.
        fn doubted(&self) -> Option<Node> {
            self.keys.doubted(&self.page).map(|info| info.node)
        }

        fn turned_back(&self) -> bool {
            self.keys.turn_back(&self.page, ASKED)
        }
    }

    /// `info` took the focus before all the test does.
    fn long_ago(info: &Info) -> (Focus, Info) {
        let (mut focus, info) = focus_on(info);
        focus.at = None;
        (focus, info)
    }

    const LOST: Result<String, Unsure> = Err(Unsure::MaybePassword);

    /// A text field that doesn't say it is focused, as in every window that isn't the active one.
    fn field(name: &str) -> Info {
        info(name, "entry", &[States::EDITABLE])
    }

    /// Where the name field is in the tests of a click that picks nothing.
    const NAME_AT: Extents = Extents {
        x: 100,
        y: 100,
        width: 200,
        height: 30,
    };
    /// Where nothing is.
    const EMPTY: Point = Point { x: 600, y: 500 };

    fn at_place(info: Info) -> Info {
        Info {
            extents: Some(NAME_AT),
            ..info
        }
    }

    impl Work {
        /// A window whose name field has the focus, at [`NAME_AT`]; `behind` it is one of GTK 4, that has to be
        /// asked.
        fn with_name(behind: bool) -> Work {
            let states = [States::EDITABLE, States::FOCUSED];
            Work::with(behind, at_place(info("name", "entry", &states)))
        }

        fn with(behind: bool, field: Info) -> Work {
            let mut work = Work::new(!behind, false);
            work.told.latest = vec![(Duration::ZERO, long_ago(&field))];
            work
        }

        /// The agent clicks at `at` with the pointer, by its place alone, with the focus on `before`.
        fn strays(&self, at: Point, before: Option<&str>, rough: bool) {
            let open = [self.page.clone(), self.other.clone()];
            self.keys.clicking(Some(&self.page), &open, ASKED, Some(at));
            if rough {
                self.keys.clicking_roughly(&self.page);
            }
            let before = before.map(|name| info(name, "entry", &[]).node);
            self.keys
                .strays(&self.page, ASKED, at, before, rough, self.has_keyboard);
        }

        /// The window behind is asked, and says that what had the focus last still has it.
        fn asked_again(&mut self) {
            let (_, (_, field)) = self.told.latest[0].clone();
            self.asked(Some(&field));
        }

        /// The field that keeps `action` from being done.
        fn unpicked(&self, action: &Action) -> Option<String> {
            let _ = self.judged();
            let field = self.keys.unpicked(&self.page, ASKED, action);
            field.map(|(field, _)| field.name)
        }

        /// It is sent, as the agent does it.
        fn sends(&self, action: &Action) {
            self.sends_while(false, action);
        }

        /// The same, `veiled` by one of skyarch's surfaces or not.
        fn sends_while(&self, veiled: bool, action: &Action) {
            self.keys.goes_on(&self.page, action, self.has_keyboard);
            self.keys.types_in(&self.page, ASKED, action, || veiled);
            self.acts(action);
        }

        /// The agent picks a field by its number, as [`Work::clicks`].
        fn chooses(&self, field: &str) {
            let node = self.clicks(field);
            let choice = Some(Choice::Field(node));
            self.keys.chooses(&self.page, ASKED, choice);
        }

        /// The window says that `field` has the focus. Whether text for it would go where the agent chose, or
        /// what it would go into.
        fn goes(&mut self, now: Option<&Info>) -> Result<(), String> {
            self.asked(now);
            let _ = self.judged();
            let same = |node: &Node, field: &Node| node == field;
            match self.keys.goes(&self.page, ASKED, &text("alpha"), same) {
                Goes::Chosen => Ok(()),
                Goes::Beside { control, .. } => Err(control.name),
                Goes::Unknown => Err("unknown".into()),
            }
        }
    }

    #[test]
    fn text_after_a_click_on_an_empty_place_isnt_for_the_field_from_before() {
        for behind in [false, true] {
            for before in [Some("name"), None] {
                let mut work = Work::with_name(behind);
                assert_eq!(work.unpicked(&text("alpha")), None);
                work.strays(EMPTY, before, behind);
                if behind {
                    work.asked_again();
                }
                for action in [
                    text("alpha"),
                    text("alpha\n"),
                    key(&["a"]),
                    key(&["enter"]),
                    key(&["backspace"]),
                    key(&["ctrl+v"]),
                    key(&["ctrl+a", "delete"]),
                ] {
                    let held = work.unpicked(&action);
                    assert_eq!(
                        held.as_deref(),
                        Some("name"),
                        "{action:?}, behind: {behind}"
                    );
                }
                // To another request the click is none of its own.
                let other = work.keys.unpicked(&work.page, Some(2), &text("alpha"));
                assert!(other.is_none());
            }
        }
    }

    #[test]
    fn a_tab_from_a_field_it_didnt_see_chooses_none() {
        let password = info("password", PASSWORD, &[States::EDITABLE]);
        // The form under the card: GTK gave its title the focus, and the agent presses tab to get there.
        let mut work = Work::new(false, true);
        assert_eq!(work.goes(Some(&field("title"))), Err("title".into()));
        assert!(!work.keys.is_blind(&work.page, ASKED));
        work.sends_while(true, &key(&["tab"]));
        assert_eq!(work.goes(None), Err("unknown".into()));
        assert_eq!(work.goes(Some(&field("place"))), Err("place".into()));
        assert_eq!(work.goes(Some(&password)), Err("password".into()));
        // The card closing doesn't tell it where it is.
        assert!(work.keys.is_blind(&work.page, ASKED));
        // Picked by its number it is chosen, for the request that did.
        work.chooses("title");
        assert!(!work.keys.is_blind(&work.page, ASKED));
        assert_eq!(work.goes(Some(&field("title"))), Ok(()));
        let by_another = work
            .keys
            .goes(&work.page, Some(2), &text("alpha"), |a, b| a == b);
        assert!(matches!(by_another, Goes::Beside { .. }));
        // More text goes on there, and none after a tab, or where the click landed beside it.
        work.sends_while(true, &text("alpha"));
        assert_eq!(work.goes(Some(&field("title"))), Ok(()));
        work.sends_while(true, &key(&["tab"]));
        assert_eq!(work.goes(Some(&field("place"))), Err("place".into()));
        work.chooses("user");
        assert_eq!(work.goes(Some(&field("place"))), Err("place".into()));
        // Tab until it has the focus then.
        work.sends_while(true, &key(&["tab"]));
        assert_eq!(work.goes(Some(&field("user"))), Ok(()));
        // A password field is one that is asked about once it is picked, and not before.
        work.sends_while(true, &key(&["tab"]));
        assert_eq!(work.goes(Some(&password)), Err("password".into()));
        work.chooses("password");
        assert_eq!(work.goes(Some(&password)), Ok(()));
    }

    #[test]
    fn a_field_it_types_in_as_the_card_opens_stays_the_one_chosen() {
        let mut work = Work::new(false, false);
        assert_eq!(work.goes(Some(&field("title"))), Err("title".into()));
        work.sends(&text("al"));
        assert_eq!(work.goes(Some(&field("title"))), Ok(()));
        assert_eq!(work.goes(Some(&field("place"))), Err("place".into()));
        // Without anything over the window a tab is no riddle.
        let work = Work::new(false, false);
        work.sends(&key(&["tab"]));
        assert!(!work.keys.is_blind(&work.page, ASKED));
    }

    #[test]
    fn a_click_at_a_place_chooses_what_it_gave_the_focus() {
        let clicked = || {
            let work = Work::new(false, true);
            work.strays(EMPTY, Some("title"), true);
            work.keys.chooses(&work.page, ASKED, Some(Choice::Click));
            work
        };
        let mut work = clicked();
        assert_eq!(work.goes(Some(&field("place"))), Ok(()));
        // The person is asked where nothing tells.
        assert_eq!(work.goes(None), Ok(()));
        // Not a password field, and not once a key may have moved on.
        let password = info("password", PASSWORD, &[States::EDITABLE]);
        assert_eq!(work.goes(Some(&password)), Err("password".into()));
        work.sends_while(true, &key(&["ctrl+a"]));
        assert_eq!(work.goes(Some(&field("place"))), Ok(()));
        work.sends_while(true, &key(&["tab"]));
        assert_eq!(work.goes(Some(&field("place"))), Err("place".into()));
        assert!(work.keys.is_blind(&work.page, ASKED));
        // Nor after a button.
        let mut work = clicked();
        work.keys.chooses(&work.page, ASKED, None);
        assert_eq!(work.goes(Some(&field("place"))), Err("place".into()));
        // The click picked none: the title had the focus before it.
        let mut work = clicked();
        let title = at_place(field("title"));
        assert_eq!(work.goes(Some(&title)), Err("title".into()));
    }

    #[test]
    fn a_field_the_click_gave_the_focus_is_picked() {
        // The active window tells so, whatever had it before.
        for before in [Some("title"), None] {
            let mut work = Work::with_name(false);
            work.strays(EMPTY, before, false);
            let name = work.told.latest[0].1.1.clone();
            work.told.latest = vec![(Duration::ZERO, focus_on(&name))];
            assert_eq!(work.judged(), Ok("name".into()));
            assert_eq!(work.unpicked(&text("alpha")), None);
        }
        // It doesn't tell: the field it finds may have had the focus all along.
        let work = Work::with_name(false);
        work.strays(EMPTY, Some("title"), false);
        assert!(work.unpicked(&text("alpha")).is_some());
        // One behind says it as it is asked: another field than before.
        let mut work = Work::with_name(true);
        work.strays(EMPTY, Some("title"), true);
        work.asked_again();
        assert_eq!(work.judged(), Ok("name".into()));
        assert_eq!(work.unpicked(&text("alpha")), None);
    }

    #[test]
    fn a_click_that_may_be_on_the_field_picks_it() {
        let held = |at: (i32, i32), rough: bool| {
            let work = Work::with_name(false);
            work.strays(Point { x: at.0, y: at.1 }, Some("name"), rough);
            work.unpicked(&text("alpha")).is_some()
        };
        assert!(!held((150, 110), false));
        assert!(held((150, 140), false));
        assert!(held((95, 110), false));
        // Where places are only rough, one near it may be too.
        assert!(!held((150, 140), true));
        assert!(!held((95, 110), true));
        assert!(held((150, 200), true));
        assert!(held((80, 110), true));
        // A field that tells no place may be anywhere.
        for extents in [
            None,
            Some(Extents {
                width: 1,
                ..NAME_AT
            }),
        ] {
            let name = info("name", "entry", &[States::EDITABLE, States::FOCUSED]);
            let work = Work::with(false, Info { extents, ..name });
            work.strays(EMPTY, Some("name"), false);
            assert_eq!(work.unpicked(&text("alpha")), None);
        }
    }

    #[test]
    fn a_click_anywhere_is_fine_where_there_is_no_field_of_one_line() {
        let focused = [States::EDITABLE, States::FOCUSED];
        for held in [
            info(
                "letter",
                "text",
                &[States::EDITABLE, States::FOCUSED, States::MULTI_LINE],
            ),
            info("page", "document web", &focused),
            info("cell", "table cell", &focused),
            info("canvas", "drawing area", &[States::FOCUSED]),
            // Its card says that it is one.
            info("password", PASSWORD, &focused),
        ] {
            let work = Work::with(false, at_place(held.clone()));
            work.strays(EMPTY, Some(&held.name), false);
            assert_eq!(work.judged(), Ok(held.name.clone()));
            assert_eq!(work.unpicked(&text("alpha")), None, "{}", held.name);
        }
        // An application that tells nothing: neither what has the focus, nor what it shows.
        let mut work = Work::with_name(false);
        work.told.latest.clear();
        let window = info("window", "frame", &[]);
        work.told
            .whole
            .push((window.node.clone(), walk(&[(0, window)])));
        work.strays(EMPTY, None, false);
        assert_eq!(work.judged(), Err(Unsure::NoTree));
        assert_eq!(work.unpicked(&text("alpha")), None);
    }

    #[test]
    fn a_shortcut_after_a_click_is_the_windows() {
        for behind in [false, true] {
            let mut work = Work::with_name(behind);
            work.strays(EMPTY, Some("name"), behind);
            for shortcut in ["ctrl+s", "escape", "f5", "alt+left", "pagedown"] {
                if behind {
                    work.asked_again();
                }
                let action = key(&[shortcut]);
                assert_eq!(work.unpicked(&action), None, "{shortcut}");
                work.sends(&action);
            }
            // Text after them isn't.
            if behind {
                work.asked_again();
            }
            assert_eq!(work.unpicked(&text("alpha")), Some("name".into()));
            // A tab goes on to a control, and picks it.
            for tab in [key(&["tab"]), key(&["shift+tab", "a"]), text("\talpha")] {
                assert_eq!(work.unpicked(&tab), None, "{tab:?}");
            }
            assert!(work.unpicked(&key(&["a", "tab"])).is_some());
            work.sends(&key(&["tab"]));
            if behind {
                work.asked_again();
            }
            assert_eq!(work.unpicked(&text("alpha")), None);
        }
    }

    #[test]
    fn it_is_told_once_that_a_click_picked_no_field() {
        let work = Work::with_name(false);
        let first = |by| work.keys.first_unpicked(&work.page, by);
        assert!(!first(ASKED));
        work.strays(EMPTY, Some("name"), false);
        assert!(!first(Some(2)));
        assert!(first(ASKED));
        // The same again, and after another such click: the person is asked.
        assert!(work.unpicked(&text("alpha")).is_some());
        assert!(!first(ASKED));
        work.strays(EMPTY, Some("name"), false);
        assert!(work.unpicked(&text("alpha")).is_some());
        assert!(!first(ASKED));
        // They agreed: the text after it goes on there.
        work.sends(&text("alpha"));
        assert_eq!(work.unpicked(&text("bravo")), None);
        work.strays(EMPTY, Some("name"), false);
        assert!(first(ASKED));
        // The field is picked, as it was told.
        work.keys.used(&work.page, true, true);
        assert_eq!(work.unpicked(&text("alpha")), None);
        // A window that has closed is forgotten.
        work.strays(EMPTY, Some("name"), false);
        work.keys
            .clicking(None, std::slice::from_ref(&work.other), ASKED, None);
        assert!(lock(&work.keys.strayed).is_empty());
    }

    #[test]
    fn text_goes_on_in_the_field_that_is_picked_as_it_was_told() {
        let field = at_place(info("given", "entry", &[States::EDITABLE, States::FOCUSED]));
        for behind in [false, true] {
            for tree in [false, true] {
                let mut work = Work::with(behind, field.clone());
                let ask = |work: &mut Work| {
                    if behind {
                        work.asked_again();
                    }
                };
                ask(&mut work);
                assert!(work.replaces());
                work.sends(&text("hello "));
                work.strays(EMPTY, Some("given"), false);
                ask(&mut work);
                assert!(work.unpicked(&text("world")).is_some());
                assert!(work.keys.first_unpicked(&work.page, ASKED));
                // It picks the same field, as it was told.
                let open = [work.page.clone(), work.other.clone()];
                let on_it = Some(Point { x: 150, y: 110 });
                work.keys.clicking(Some(&work.page), &open, ASKED, on_it);
                work.keys.used(&work.page, true, !behind);
                if tree {
                    work.keys.given_with(&work.page, &field.node, behind, None);
                } else {
                    work.keys.picked(&work.page, Some(field.clone()));
                    ask(&mut work);
                }
                let case = format!("behind: {behind}, through the tree: {tree}");
                assert_eq!(work.unpicked(&text("world")), None, "{case}");
                assert!(!work.replaces(), "{case}");
                // Another field than that is entered anew.
                assert!(work.keys.replaces(
                    &work.page,
                    ASKED,
                    &info("title", "entry", &[States::EDITABLE])
                ));
            }
        }
    }

    #[test]
    fn it_isnt_sent_back_twice_for_the_same_window() {
        // It was told to pick a field, and now it isn't known what has the focus: the person is asked.
        let mut work = Work::with_name(true);
        work.strays(EMPTY, Some("name"), true);
        work.asked_again();
        assert!(work.unpicked(&text("alpha")).is_some());
        assert!(work.keys.first_unpicked(&work.page, ASKED));
        work.clicks_in(&work.page);
        let _ = work.judged();
        assert!(work.keys.moved_on(&work.page));
        assert!(!work.turned_back());
        // Once it has typed in a field that is known, it is told again.
        work.asked_again();
        assert!(work.judged().is_ok());
        work.sends(&text("alpha"));
        work.sends(&key(&["f5"]));
        let _ = work.judged();
        assert!(work.turned_back());
    }

    #[test]
    fn a_field_that_gets_the_focus_back_by_the_click_is_picked() {
        let now = Instant::now();
        let back = |ms: u64| now.checked_sub(Duration::from_millis(ms)).unwrap();
        // Whether text is held back: the click was `clicked` ago, and the field that had the focus before says
        // again, `told` ago, that it has it. `acted`: how long ago a shortcut or a button was used.
        let held = |clicked: u64, acted: Option<u64>, told: u64, was_active: bool| {
            let mut work = Work::with_name(false);
            work.strays(EMPTY, Some("name"), false);
            {
                let mut strayed = lock(&work.keys.strayed);
                let stray = strayed.get_mut(&work.page.address).unwrap();
                stray.at = back(clicked);
                stray.acted = acted.map(back);
                stray.active = was_active;
            }
            work.told.latest[0].1.0.at = Some(back(told));
            assert_eq!(work.judged(), Ok("name".into()));
            work.unpicked(&text("alpha")).is_some()
        };
        // A page that gives the field beside its icon the focus again.
        assert!(!held(1000, None, 900, true));
        // From before the click, or long after it, as when the window gets the keyboard back.
        assert!(held(1000, None, 1100, true));
        assert!(held(1000, None, 500, true));
        // Nor of a click while the window was behind: it tells as it becomes the active one.
        assert!(held(1000, None, 900, false));
        // Ctrl+L goes back to the address bar.
        assert!(!held(5000, Some(1000), 900, true));
        assert!(!held(5000, Some(1000), 900, false));
        assert!(held(5000, Some(1000), 1100, true));
        assert!(held(5000, Some(1000), 500, true));
        // One that isn't the active one tells nothing by a shortcut.
        let work = Work::with_name(true);
        work.strays(EMPTY, Some("name"), true);
        work.sends(&key(&["ctrl+l"]));
        assert!(lock(&work.keys.strayed)[&work.page.address].acted.is_none());
        let work = Work::with_name(false);
        work.strays(EMPTY, Some("name"), false);
        work.sends(&key(&["ctrl+l"]));
        assert!(lock(&work.keys.strayed)[&work.page.address].acted.is_some());
    }

    #[test]
    fn a_button_used_after_the_click_picks_no_field() {
        for behind in [false, true] {
            let mut work = Work::with_name(behind);
            work.strays(EMPTY, Some("name"), behind);
            let open = [work.page.clone(), work.other.clone()];
            let button = Some(Point { x: 700, y: 20 });
            work.keys.clicking(Some(&work.page), &open, ASKED, button);
            work.keys.used(&work.page, false, !behind);
            if behind {
                work.asked_again();
            }
            assert!(work.unpicked(&text("alpha")).is_some(), "behind: {behind}");
            work.keys.used(&work.page, true, !behind);
            assert_eq!(work.unpicked(&text("alpha")), None);
        }
    }

    #[test]
    fn what_had_the_focus_before_a_click_is_only_known_where_it_is_told() {
        let work = Work::with_name(true);
        let known = |has_keyboard| work.keys.tells_before(&work.page, has_keyboard);
        assert!(known(true) && known(false));
        work.acts(&text("alpha"));
        assert!(known(true) && known(false));
        // It tells of no key that moves the focus while it is behind.
        work.acts(&key(&["tab"]));
        assert!(known(true) && !known(false));
    }

    #[test]
    fn a_window_behind_that_isnt_asked_is_picked_in_first_as_before() {
        // GTK 3 and Qt: it isn't known any more what has the focus.
        let work = Work::with_name(true);
        work.strays(EMPTY, Some("name"), false);
        assert_eq!(work.judged(), Ok("name".into()));
        assert!(work.keys.moved_on(&work.page));
        assert_eq!(work.unpicked(&text("alpha")), None);
        assert!(work.turned_back());
    }

    #[test]
    fn a_window_that_tells_when_it_is_asked_needs_no_card() {
        // The text follows the click in the same reply, or one reply later.
        for later in [Duration::ZERO, Duration::from_secs(5)] {
            for has_password in [true, false] {
                let mut work = Work::new(false, has_password);
                let place = work.clicks("place");
                let _ = work.judged();
                assert_eq!(work.doubted(), Some(place.clone()));
                work.passes(later);
                work.asked(Some(&field("place")));
                assert_eq!(work.judged(), Ok("place".into()));
                assert!(!work.keys.moved_on(&work.page));
                assert_eq!(work.node(), place);
                assert_eq!(work.beside(), None);
                // The next field the same way.
                work.acts(&text("bravo"));
                work.clicks("user");
                work.asked(Some(&field("user")));
                assert_eq!(work.judged(), Ok("user".into()));
            }
        }
    }

    #[test]
    fn a_field_given_the_focus_unseen_is_sure_once_the_window_says_so() {
        let mut work = Work::new(false, true);
        // One that is sure needs no answer.
        assert!(work.judged().is_ok() && !work.keys.needs_answer(&work.page));
        work.picks("place");
        assert!(work.judged().is_ok() && !work.keys.needs_answer(&work.page));
        // Nor does what is judged the same whichever field has it.
        let plain = Work::new(false, false);
        plain.picks_unsure("place");
        assert!(plain.judged().is_ok() && !plain.keys.needs_answer(&plain.page));

        for name in ["title", "place"] {
            let picked = work.picks_unsure(name);
            assert_eq!(work.judged(), LOST);
            assert!(work.keys.needs_answer(&work.page));
            // It says nothing: the person is asked about the field, as if it hadn't been asked.
            work.asked(None);
            assert_eq!(work.judged(), LOST);
            assert_eq!(work.doubted(), Some(picked.clone()));
            assert!(!work.turned_back());
            work.asked(Some(&field(name)));
            assert_eq!(work.judged(), Ok(name.into()));
            assert_eq!((work.node(), work.doubted()), (picked.clone(), None));
            // It is asked again right before the keys go, also after a card.
            assert!(work.keys.needs_answer(&work.page));
            work.keys.answered();
            assert!(work.keys.needs_answer(&work.page));
            // And for the next text there.
            work.acts(&text("alpha"));
            assert_eq!(work.judged(), LOST);
            assert_eq!(work.doubted(), Some(picked));
            assert!(work.keys.needs_answer(&work.page));
        }
    }

    #[test]
    fn an_answer_that_names_another_field_leaves_the_one_given_the_focus_in_doubt() {
        let password = info("password", PASSWORD, &[States::EDITABLE]);
        for other in [field("title"), password] {
            for typed in [false, true] {
                let mut work = Work::new(false, true);
                let place = work.picks_unsure("place");
                if typed {
                    work.asked(Some(&field("place")));
                    assert!(work.judged().is_ok());
                    work.acts(&text("alpha"));
                }
                work.asked(Some(&other));
                assert_eq!(work.judged(), LOST, "{}", other.name);
                assert_eq!(work.doubted(), Some(place));
                assert!(work.keys.needs_answer(&work.page));
            }
        }
        // It got the focus from elsewhere, not from the agent.
        let work = Work::new(false, true);
        work.acts(&key(&["tab"]));
        assert_eq!(work.judged(), LOST);
        assert!(!work.keys.needs_answer(&work.page), "it is to pick one");
    }

    #[test]
    fn what_covers_a_window_is_looked_at_only_for_a_key_that_may_move_the_focus() {
        // Reading a large window for it takes a while.
        let looks = |work: &Work, action: &Action| {
            let looked = std::cell::Cell::new(false);
            let _ = work.judged();
            work.keys.types_in(&work.page, ASKED, action, || {
                looked.set(true);
                false
            });
            looked.get()
        };
        for action in [text("alpha"), key(&["ctrl+a"]), key(&["pagedown"])] {
            assert!(!looks(&Work::new(false, true), &action), "{action:?}");
        }
        assert!(looks(&Work::new(false, true), &key(&["tab"])));
        // Nor after a field was picked: that is the one its text is held against.
        let work = Work::new(false, true);
        let place = work.picks("place");
        let choice = Some(Choice::Field(place));
        work.keys.chooses(&work.page, ASKED, choice);
        assert!(!looks(&work, &key(&["tab"])));
    }

    #[test]
    fn text_for_a_field_beside_the_one_with_the_focus_is_refused_once() {
        let mut work = Work::new(false, true);
        work.clicks("place");
        work.asked(Some(&field("title")));
        assert_eq!(work.judged(), Ok("title".into()));
        assert_eq!(work.beside(), Some(("place".into(), "title".into())));
        assert_eq!(work.beside(), None);
        // After text the application may go on to the next field by itself, as one for a code does.
        work.clicks("place");
        work.asked(Some(&field("place")));
        assert!(work.judged().is_ok());
        work.acts(&text("1"));
        work.asked(Some(&field("title")));
        assert_eq!(work.judged(), Ok("title".into()));
        assert_eq!(work.beside(), None);
    }

    #[test]
    fn a_password_field_that_has_the_focus_is_judged_as_one_whatever_was_picked() {
        let mut work = Work::new(false, true);
        work.clicks("place");
        work.asked(Some(&info("password", PASSWORD, &[States::EDITABLE])));
        assert_eq!(work.judged(), Ok("password".into()));
        assert_eq!(work.keys.judged(&work.page).unwrap().1.role, PASSWORD);
        assert_eq!(work.beside(), None);
    }

    #[test]
    fn a_window_that_doesnt_answer_leaves_the_picked_field_to_the_card() {
        for (has_password, before) in [
            (true, field("title")),
            (true, info("password", PASSWORD, &[States::EDITABLE])),
            (false, field("title")),
        ] {
            let mut work = Work::new(false, has_password);
            work.told.latest = vec![(Duration::ZERO, long_ago(&before))];
            let place = work.clicks("place");
            work.asked(None);
            let unsure = match has_password {
                true => Unsure::MaybePassword,
                false => Unsure::Untold,
            };
            assert_eq!(work.judged(), Err(unsure));
            assert_eq!(work.doubted(), Some(place.clone()));
            // The person is asked right away, and it is clicked again after that.
            assert!(!work.turned_back());
            assert!(work.keys.only_clicked(&work.page, &place));
            work.keys.answered();
            let into = work.keys.clicked_into(&work.page, ASKED);
            assert_eq!(into.map(|info| info.node), Some(place));
        }
        // What it told before doesn't stand in for the answer.
        let mut work = Work::new(false, false);
        work.clicks("place");
        work.asked(Some(&field("title")));
        assert!(work.judged().is_ok());
        work.asked(None);
        assert_eq!(work.judged(), Err(Unsure::Untold));
        // With no field picked the agent is told to pick one, once.
        let mut work = Work::new(false, true);
        work.acts(&key(&["tab"]));
        work.asked(None);
        assert_eq!(work.judged(), LOST);
        assert_eq!(work.doubted(), None);
        assert!(work.turned_back());
        assert!(!work.turned_back());
    }

    #[test]
    fn what_a_window_told_is_only_as_old_as_its_answer() {
        let place = field("place");
        let told = || {
            let mut work = Work::new(false, true);
            work.clicks("place");
            work.asked(Some(&place));
            assert_eq!(work.judged(), Ok("place".into()));
            assert!(work.keys.asked_lately(&work.page).is_some());
            work
        };
        let is_asked_again = |work: &Work| work.keys.asked_lately(&work.page).is_none();
        // After text, a key, a click, in another window too, and the person's answer.
        for action in [text("alpha"), key(&["tab"]), key(&["home"])] {
            let work = told();
            work.acts(&action);
            assert!(is_asked_again(&work), "{action:?}");
            assert_eq!(work.judged(), LOST, "{action:?}");
            let work = told();
            work.acts_in(&work.other, &action);
            assert!(is_asked_again(&work), "{action:?}");
        }
        let work = told();
        work.clicks_in(&work.page);
        assert!(is_asked_again(&work));
        let work = told();
        work.keys.answered();
        assert!(is_asked_again(&work));
        assert_eq!(work.judged(), LOST);
        // Nor does it count for long.
        let work = told();
        work.passes(CLICK_LANDS);
        assert!(is_asked_again(&work));
        // The active window tells by itself.
        let mut work = told();
        work.has_keyboard = true;
        let window = info("window", "frame", &[]).node;
        work.told.whole.push((window, sign_in()));
        assert_eq!(work.judged(), LOST);
    }

    /// A GTK 4 window behind, whose application tells for each key what has the focus, late if it is busy.
    struct Behind {
        keys: KeyFocus,
        watch: FocusWatch,
        page: Window,
        frame: Node,
        sent: std::cell::Cell<u64>,
        /// What each of the next questions brings: what is told until then, in order.
        brings: std::cell::RefCell<std::collections::VecDeque<Vec<&'static str>>>,
    }

    impl Behind {
        fn new(brings: &[&[&'static str]]) -> Behind {
            let watch = FocusWatch::default();
            Behind {
                keys: KeyFocus::new(watch.clone()),
                watch,
                page: window("Sign in", [800, 600], 1),
                frame: info("window", "frame", &[]).node,
                sent: Default::default(),
                brings: std::cell::RefCell::new(brings.iter().map(|b| b.to_vec()).collect()),
            }
        }

        fn tells(&self, field: &str) {
            self.watch.took(field_node(field), self.frame.clone());
        }

        /// Asks once more: the field it is sure of, and how many questions that took.
        fn asks(&self) -> (Option<Node>, u64) {
            let before = self.sent.get();
            let touch = || {
                self.sent.set(self.sent.get() + 1);
                let told = self.brings.borrow_mut().pop_front();
                told.into_iter()
                    .flatten()
                    .for_each(|field| self.tells(field));
                true
            };
            let sent = || self.sent.get();
            let questions = Questions {
                touch: &touch,
                sent: &sent,
                go_on: &|| true,
            };
            let answer = self
                .keys
                .question(&self.page, &self.frame, &questions, || true);
            let node = answer.unwrap().map(|focus| focus.node);
            (node, self.sent.get() - before)
        }
    }

    fn field_node(name: &str) -> Node {
        info(name, "entry", &[]).node
    }

    #[test]
    fn a_late_answer_isnt_taken_for_that_to_the_next_question() {
        // It is told of the name only as the next question is asked, after a click in the password.
        let behind = Behind::new(&[&[], &["name"], &["password"]]);
        assert_eq!(behind.asks(), (None, 1));
        assert_eq!(behind.asks(), (Some(field_node("password")), 2));
        // Two late ones that say the same are no more sure.
        let behind = Behind::new(&[&[], &[], &["name"], &["name"], &["password"]]);
        assert_eq!(behind.asks(), (None, 1));
        assert_eq!(behind.asks(), (None, 1));
        assert_eq!(behind.asks(), (Some(field_node("password")), 3));
        // Told between the questions, it isn't outstanding any more.
        let behind = Behind::new(&[&[], &["password"]]);
        assert_eq!(behind.asks(), (None, 1));
        behind.tells("name");
        assert_eq!(behind.asks(), (Some(field_node("password")), 1));
        // The same of what is told late of a key.
        let behind = Behind::new(&[&["name"], &["name"], &["place"]]);
        assert_eq!(behind.asks(), (Some(field_node("name")), 1));
        behind.sent.set(behind.sent.get() + 1);
        assert_eq!(behind.asks(), (Some(field_node("place")), 2));
    }

    #[test]
    fn a_window_that_told_nothing_for_long_is_believed_once_it_tells() {
        // Nothing in it had the focus, whatever was sent there.
        let behind = Behind::new(&[&["name"], &["name"], &["place"], &[], &["name"], &["place"]]);
        behind.sent.set(20);
        assert_eq!(behind.asks(), (Some(field_node("name")), 2));
        // That was all: from then on one question does, until one is left unanswered.
        assert_eq!(behind.asks(), (Some(field_node("place")), 1));
        assert_eq!(behind.asks(), (None, 1));
        assert_eq!(behind.asks(), (Some(field_node("place")), 2));
        // One that is all it was sent for isn't asked twice.
        let behind = Behind::new(&[&["name"]]);
        for _ in 0..20 {
            behind.sent.set(behind.sent.get() + 1);
            behind.tells("name");
        }
        assert_eq!(behind.asks(), (Some(field_node("name")), 1));
    }

    #[test]
    fn a_window_that_never_comes_to_rest_isnt_waited_for_without_end() {
        // It goes on moving its focus, or the person stops the request.
        for stops in [false, true] {
            let behind = Behind::new(&[]);
            behind.sent.set(1000);
            let began = Instant::now();
            let go_on = || {
                behind.tells("name");
                !stops
            };
            let touch = || panic!("asked though it isn't quiet");
            let questions = Questions {
                touch: &touch,
                sent: &|| behind.sent.get(),
                go_on: &go_on,
            };
            let answer = behind
                .keys
                .question(&behind.page, &behind.frame, &questions, || true);
            assert!(answer.expect("it was waited for").is_none());
            let limit = match stops {
                true => CLICK_WAIT,
                false => QUIET_WITHIN + CLICK_WAIT,
            };
            assert!(began.elapsed() < limit, "{:?}", began.elapsed());
        }
    }

    #[test]
    fn only_the_windows_own_application_answers_for_it() {
        let behind = Behind::new(&[&[]]);
        let claims = Node::new(":1.66", "/name").unwrap();
        let sent = std::cell::Cell::new(0);
        let touch = || {
            sent.set(sent.get() + 1);
            behind.watch.took(claims.clone(), behind.frame.clone());
            true
        };
        let questions = Questions {
            touch: &touch,
            sent: &|| sent.get(),
            go_on: &|| true,
        };
        let answer = behind
            .keys
            .question(&behind.page, &behind.frame, &questions, || true);
        assert!(answer.unwrap().is_none());
        // Nor is it taken for the one that has the focus after an answer.
        for has_password in [true, false] {
            let mut work = Work::new(false, has_password);
            work.clicks("place");
            work.asked(Some(&Info {
                node: claims.clone(),
                ..field("place")
            }));
            assert_eq!(work.judged(), LOST);
        }
    }

    #[test]
    fn keys_go_only_by_an_answer_that_is_new_and_still_true() {
        let watch = FocusWatch::default();
        let mut work = Work::new(false, true);
        work.keys = KeyFocus::new(watch.clone());
        let frame = info("window", "frame", &[]).node;
        work.clicks("place");
        // Never asked, or no longer.
        assert!(!work.keys.answer_stands(&work.page));
        watch.took(field_node("place"), frame.clone());
        work.asked(Some(&field("place")));
        assert!(work.judged().is_ok());
        assert!(work.keys.answer_stands(&work.page));
        // The page goes on to another field while the text is judged.
        watch.took(field_node("password"), frame.clone());
        assert!(!work.keys.answer_stands(&work.page));
        watch.took(field_node("place"), frame);
        assert!(work.keys.answer_stands(&work.page));
        work.passes(ANSWER_LASTS);
        assert!(!work.keys.answer_stands(&work.page));
        // One that says nothing isn't asked again: the person was.
        work.asked(None);
        let _ = work.judged();
        assert!(work.keys.answer_stands(&work.page));
    }

    #[test]
    fn a_click_beside_a_field_is_told_in_the_active_window_too() {
        let mut work = Work::new(true, true);
        let place = work.clicks("place");
        // The title says that it has the focus, which may be from before the click for a moment.
        let title = info("title", "entry", &[States::EDITABLE, States::FOCUSED]);
        work.told.latest = vec![(Duration::ZERO, long_ago(&title))];
        assert_eq!(work.judged(), LOST);
        assert_eq!(work.beside(), None);
        assert!(work.keys.landing(&work.page, ASKED).is_some());
        work.passes(CLICK_LANDS);
        work.keys.read_again();
        assert_eq!(work.judged(), Ok("title".into()));
        assert_eq!(work.beside(), Some(("place".into(), "title".into())));
        assert_eq!(work.beside(), None);
        // How often is counted for a request and a field, until it gets the focus.
        let (keys, page) = (&work.keys, &work.page);
        assert_eq!(keys.went_beside(page, ASKED, &place), 1);
        assert_eq!(keys.went_beside(page, ASKED, &place), 2);
        assert_eq!(keys.beside_before(page, ASKED, &place), 2);
        assert_eq!(keys.beside_before(page, Some(2), &place), 0);
        assert_eq!(keys.beside_before(page, ASKED, &title.node), 0);
        work.has_keyboard = false;
        work.clicks("place");
        work.asked(Some(&field("place")));
        assert!(work.judged().is_ok());
        assert_eq!(work.beside(), None);
        assert_eq!(work.keys.beside_before(&work.page, ASKED, &place), 0);
    }

    #[test]
    fn a_hidden_window_says_nothing_after_a_tab() {
        // Hidden or not, the user is in another window: name field, Tab, text for the password.
        let work = Work::new(false, true);
        assert_eq!(work.judged(), Ok("name".into()));
        work.acts(&key(&["tab"]));
        // Though the name field says that it is focused still.
        assert_eq!(work.judged(), LOST);
        assert_eq!(work.judged(), LOST);
        // The same with the name field picked before, and looked at in between.
        let work = Work::new(false, true);
        work.picks("name");
        assert_eq!(work.judged(), Ok("given".into()));
        work.acts(&key(&["tab"]));
        assert_eq!(work.judged(), LOST);
        // A list of keys that only move on is the same as a single Tab.
        let work = Work::new(false, true);
        assert!(work.judged().is_ok());
        work.acts(&key(&["down", "down"]));
        assert_eq!(work.judged(), LOST);
        // The active window tells: there it is as it was.
        let work = Work::new(true, true);
        assert!(work.judged().is_ok());
        work.acts(&key(&["tab"]));
        assert_eq!(work.judged(), Ok("name".into()));
        // What a hidden window tells is believed again once it was the active one.
        let mut work = Work::new(false, true);
        assert!(work.judged().is_ok());
        work.acts(&key(&["tab"]));
        assert_eq!(work.judged(), LOST);
        work.has_keyboard = true;
        assert_eq!(work.judged(), Ok("name".into()));
        work.has_keyboard = false;
        assert_eq!(work.judged(), Ok("name".into()));
    }

    #[test]
    fn a_picked_field_is_sure_until_something_is_sent() {
        let work = Work::new(false, true);
        let node = work.picks("address");
        assert_eq!(work.judged(), Ok("given".into()));
        // It gets the focus once more before the text.
        assert_eq!(
            work.keys.last(&work.page).unwrap().given.unwrap().node,
            node
        );
        // Neither time nor an approval takes that away.
        work.keys.answered();
        assert_eq!(work.judged(), Ok("given".into()));
        // Any key does, and text: a page moves on when a field is full. It is meant still.
        for action in [key(&["ctrl+a"]), key(&["backspace"]), text("123456")] {
            work.picks("address");
            assert_eq!(work.judged(), Ok("given".into()));
            work.acts(&action);
            assert_eq!(work.judged(), LOST, "{action:?}");
            assert_eq!(work.doubted(), Some(node.clone()));
        }
        // After a Tab it isn't.
        work.acts(&key(&["tab"]));
        assert_eq!(work.judged(), LOST);
        assert_eq!(work.doubted(), None);
        // Picked again, it is sure again.
        work.picks("name");
        assert_eq!(work.judged(), Ok("given".into()));
        // Working in another window meanwhile changes nothing here.
        work.acts_in(&work.other, &key(&["tab"]));
        work.acts_in(&work.other, &text("abc"));
        assert_eq!(work.judged(), Ok("given".into()));
        // Nor does picking a field there, though another click might.
        work.clicks_in(&work.other);
        work.keys
            .given_with(&work.other, &info("note", "entry", &[]).node, true, None);
        assert_eq!(work.judged(), Ok("given".into()));
        work.clicks_in(&work.other);
        assert_eq!(work.judged(), LOST);
        // To another request it was never picked.
        let work = Work::new(false, true);
        work.picks("name");
        assert_eq!(work.judged_in(&work.page, Some(2)), LOST);
        assert_eq!(work.judged(), Ok("given".into()));
    }

    #[test]
    fn a_field_in_firefoxs_inactive_window_is_never_sure() {
        // A page with an outer field, and a frame with ordinary fields and a password.
        let work = Work::firefox(false, true);
        assert_eq!(work.judged(), LOST);
        assert_eq!(work.doubted(), None);
        assert!(work.turned_back(), "a pick says which field is meant");
        let table: [(&[&str], &str); 4] = [
            // Typed in the frame, then the outer field.
            (&["second"], "outer"),
            // The password picked in between, and nothing typed in it.
            (&["second", "password"], "outer"),
            // Only a field in the frame.
            (&[], "second"),
            // One with a script that moves the focus on when the first key comes.
            (&[], "moving"),
        ];
        for (before, field) in table {
            let work = Work::firefox(false, true);
            for other in before {
                work.picks(other);
                assert_eq!(work.judged(), LOST);
                if *other != "password" {
                    work.acts(&text("abc"));
                }
            }
            let node = work.picks(field);
            assert_eq!(work.judged(), LOST, "{field}");
            // The person is asked at once, and the card names the field.
            assert!(!work.turned_back());
            assert_eq!(work.doubted(), Some(node.clone()));
            let aimed = work.keys.aimed(&work.page).unwrap();
            assert_eq!(
                aimed.node, node,
                "it gets the focus again, and is looked at"
            );
            // More text is as unsure, for the same field.
            work.keys.answered();
            work.acts(&text("outer"));
            assert_eq!(work.judged(), LOST);
            assert_eq!(work.doubted(), Some(node));
            // What didn't arrive there leaves nothing known, and the next pick is as any other.
            work.keys.astray(&work.page);
            assert_eq!(work.judged(), LOST);
            assert_eq!(work.doubted(), None);
            let node = work.picks(field);
            assert_eq!(work.judged(), LOST);
            assert_eq!(work.doubted(), Some(node));
        }
        // Nor does a click by the pointer, or what it said while it was active, make it sure.
        work.clicks_in(&work.page);
        assert_eq!(work.judged(), LOST);
        let mut work = Work::firefox(true, true);
        assert_eq!(work.judged(), Ok("name".into()));
        work.has_keyboard = false;
        assert_eq!(work.judged(), LOST);
        // The same steps in the active window: it tells.
        let work = Work::firefox(true, true);
        work.acts(&key(&["tab"]));
        assert_eq!(work.judged(), Ok("name".into()));
        assert!(!work.turned_back());
    }

    #[test]
    fn without_a_password_field_firefoxs_picked_field_is_asked_nothing_about() {
        let work = Work::firefox(false, false);
        let node = work.picks("search");
        assert_eq!(work.judged(), Ok("given".into()));
        assert_eq!(work.doubted(), None);
        assert_eq!(work.keys.aimed(&work.page).unwrap().node, node);
        work.acts(&text("arch"));
        // It gets the focus again before more text, which a page may have moved on.
        assert_eq!(work.judged(), Ok("given".into()));
        let read = work.keys.last(&work.page).unwrap();
        assert_eq!(read.given.unwrap().node, node);
        assert!(!read.moved_on);
        // The text got lost: what has the focus isn't known until a field is picked again.
        work.keys.astray(&work.page);
        assert!(work.judged().is_ok());
        assert!(work.keys.moved_on(&work.page));
        assert!(work.keys.aimed(&work.page).is_none());
        work.picks("search");
        assert!(work.judged().is_ok());
        assert!(!work.keys.moved_on(&work.page));
    }

    #[test]
    fn a_pick_proves_only_a_focus_that_changed() {
        let node = info("name", "entry", &[]).node;
        // The field said it was focused before the pick, and says it after.
        let pick = |work: &Work| {
            work.clicks_in(&work.page);
            work.keys.given_with(&work.page, &node, false, None);
        };
        // Nothing was sent there: what it says of itself counts as it did.
        let mut work = Work::new(false, true);
        assert_eq!(work.judged(), Ok("name".into()));
        pick(&work);
        assert_eq!(lock(&work.keys.done)[&work.page.address].sent, None);
        // After a Tab it may be from before.
        let tabbed = Work::new(false, true);
        tabbed.acts(&key(&["tab"]));
        pick(&tabbed);
        assert_eq!(tabbed.judged(), LOST);
        assert_eq!(tabbed.doubted(), Some(node.clone()));
        // Nor does it prove anything where the window doesn't tell.
        work.told.tells = false;
        assert_eq!(work.judged(), LOST);
    }

    #[test]
    fn keys_that_stay_dont_turn_back_again_and_again() {
        let work = Work::new(false, true);
        let mut told = 0;
        for _ in 0..4 {
            work.picks("name");
            assert!(work.judged().is_ok());
            work.acts(&key(&["ctrl+a"]));
            assert_eq!(work.judged(), LOST);
            told += usize::from(work.turned_back());
        }
        assert_eq!(told, 1);
    }

    #[test]
    fn typed_text_is_looked_for_after_its_first_character_and_before_enter() {
        assert_eq!(looks("outer", true), [1, 5]);
        assert_eq!(looks("a", true), [1]);
        assert_eq!(looks("arch linux\n", true), [1, 10]);
        // Enter closes the page of a field of one line, and may send a message.
        assert_eq!(looks("ab\ncd", true), [1, 2]);
        assert_eq!(looks("ab\ncd\n", false), [1, 5]);
        assert_eq!(looks("\nab", false), [2, 3]);
        assert!(looks("\n", true).is_empty());
        assert!(looks("", false).is_empty());
    }

    #[test]
    fn the_same_text_typed_over_itself_arrives_and_text_gone_elsewhere_does_not() {
        let field = |text: &str, selection: Option<(i32, i32)>| Filled {
            text: text.into(),
            selection,
            selected: selected(text, selection, text.chars().count()),
            secret: false,
        };
        let all = field("hello", Some((0, 5)));
        // After its first letter the field holds that alone, and at the end the same as before.
        let one = field("h", None);
        assert_eq!(arrived(&all, None, &one, 1), 1);
        let last = (one.clone(), 1);
        assert_eq!(arrived(&all, Some(&last), &field("hello", None), 5), 5);
        // The rest went elsewhere.
        assert_eq!(arrived(&all, Some(&last), &one, 5), 1);
        // All of it did: the text stays, whether its selection does or not.
        assert_eq!(arrived(&all, None, &all, 1), 0);
        assert_eq!(arrived(&all, None, &field("hello", None), 1), 0);
        // Where the selection couldn't be told, nothing tells it from text gone elsewhere.
        let mut untold = field("h", None);
        untold.selected = Some(1);
        assert_eq!(arrived(&untold, None, &one, 1), 0);
        // One letter over the same one.
        assert_eq!(arrived(&field("h", Some((0, 1))), None, &one, 1), 1);
        // An address bar completes the letter to what it held.
        let completed = field("hello", Some((1, 5)));
        assert!(arrived(&all, None, &completed, 1) >= 1);
        let last = (completed.clone(), 1);
        assert_eq!(arrived(&all, Some(&last), &completed, 5), 1);
        assert_eq!(arrived(&all, Some(&last), &field("hello", None), 5), 5);
    }

    /// The name field of Qt's file dialog behind: the file `a`, selected in its list, comes back whenever
    /// what it holds is the name of another.
    struct Name {
        holds: std::cell::RefCell<String>,
        selected: std::cell::Cell<bool>,
        others: &'static [&'static str],
    }

    impl Name {
        fn types(&self, text: &str) -> (Option<Short>, bool) {
            let watch = Watch {
                active: false,
                password: false,
            };
            let mut arriving = Arriving::new(Box::new(self), true, true, text, watch).unwrap();
            arriving.patience = Duration::from_millis(30);
            arriving.may_put_back();
            for (i, c) in text.chars().enumerate() {
                {
                    let mut holds = self.holds.borrow_mut();
                    if self.selected.take() {
                        holds.clear();
                    }
                    holds.push(c);
                    if self.others.contains(&holds.as_str()) {
                        *holds = "a".into();
                    }
                }
                if !arriving.go_on(i + 1) {
                    break;
                }
            }
            (arriving.short, arriving.put_back)
        }
    }

    impl Shows for &Name {
        fn filled(&self) -> Option<Filled> {
            let text = self.holds.borrow().clone();
            let length = text.chars().count();
            let selection = (self.selected.get()).then(|| (0, i32::try_from(length).unwrap()));
            Some(Filled {
                selected: selected(&text, selection, length),
                text,
                selection,
                secret: false,
            })
        }

        fn lost(&self) -> bool {
            false
        }
    }

    #[test]
    fn a_name_that_the_file_dialog_puts_back_is_noticed() {
        let types = |text, others| {
            let name = Name {
                holds: std::cell::RefCell::new("a".into()),
                selected: std::cell::Cell::new(true),
                others,
            };
            name.types(text)
        };
        assert_eq!(types("new", &[]), (None, false));
        // The first character is a folder, as of a path.
        let short = |typed, there| {
            let moved = false;
            let there = Some(there);
            Some(Short {
                typed,
                there,
                moved,
            })
        };
        assert_eq!(types("/new", &["/"]), (short(1, 0), true));
        // One on the way is: as much is there in the end, but not the text.
        assert_eq!(types("new.txt", &["new"]), (short(7, 0), true));
        // What it held is in the new one.
        assert_eq!(types("bar", &[]), (None, false));
    }

    #[test]
    fn a_completed_address_isnt_put_back() {
        let held = |text: &str, selection: Option<(i32, i32)>| Filled {
            text: text.into(),
            selection,
            selected: selected(text, selection, text.chars().count()),
            secret: false,
        };
        let all = held("hello", Some((0, 5)));
        assert!(!puts_back(&all, &held("hello", Some((1, 5))), "h"));
        assert!(puts_back(&all, &held("hello", None), "x"));
        assert!(!puts_back(&all, &held("hello you", None), "hello you"));
        // Only a part of it was to go, so the rest stays.
        assert!(!puts_back(
            &held("hello", Some((0, 2))),
            &held("hello", None),
            "x"
        ));
    }

    /// A page with the field that text is for, and another, a password's, that it may move the focus
    /// to.
    #[derive(Default)]
    struct Page {
        holds: std::cell::RefCell<String>,
        /// All of it is selected.
        selected: std::cell::Cell<bool>,
        /// What came into the other field.
        astray: std::cell::RefCell<String>,
        moved: std::cell::Cell<bool>,
        /// After how many characters in the field it moves the focus on, and whether only once the
        /// next one is on its way.
        moves: Option<(usize, bool)>,
        came: std::cell::Cell<usize>,
        /// It says what has the focus.
        active: bool,
        /// It says what is selected.
        tells: bool,
        /// It is a password's field too.
        secret: bool,
        /// Nothing can be read of it.
        unread: bool,
        /// How many characters it takes.
        most: Option<usize>,
    }

    impl Page {
        fn holding(text: &str, active: bool) -> Page {
            let page = Page {
                active,
                tells: active,
                ..Page::default()
            };
            page.selected.set(!text.is_empty());
            *page.holds.borrow_mut() = text.into();
            page
        }

        fn key(&self, c: char) {
            if self.moves == Some((self.came.get(), true)) {
                self.moved.set(true);
            }
            if self.moved.get() {
                self.astray.borrow_mut().push(c);
                return;
            }
            self.came.set(self.came.get() + 1);
            let mut holds = self.holds.borrow_mut();
            if self.selected.take() {
                holds.clear();
            }
            if self.most.is_none_or(|most| holds.chars().count() < most) {
                holds.push(c);
            }
            if self.moves == Some((self.came.get(), false)) {
                self.moved.set(true);
            }
        }

        /// Types `text` as the desktop does. `password`: the window has a password field.
        fn types(&self, text: &str, password: bool) -> Result<bool, Short> {
            let watch = Watch {
                active: self.active,
                password,
            };
            let replaced = self.selected.get();
            let mut arriving = Arriving::new(Box::new(self), true, replaced, text, watch).unwrap();
            arriving.patience = Duration::from_millis(30);
            for (i, c) in text.chars().enumerate() {
                self.key(c);
                if !arriving.go_on(i + 1) {
                    return Err(arriving.short.unwrap());
                }
            }
            Ok(arriving.same)
        }
    }

    impl Shows for &Page {
        fn filled(&self) -> Option<Filled> {
            let text = self.holds.borrow().clone();
            let length = text.chars().count();
            let all = (0, i32::try_from(length).unwrap());
            let selection = (self.selected.get() && self.tells).then_some(all);
            if self.unread {
                return None;
            }
            assert!(!self.secret || !text.contains('•'));
            Some(if self.secret {
                Filled::hidden(length, selection)
            } else {
                Filled {
                    selected: selected(&text, selection, length),
                    text,
                    selection,
                    secret: false,
                }
            })
        }

        fn lost(&self) -> bool {
            self.active && self.moved.get()
        }
    }

    #[test]
    fn beside_a_password_field_text_stops_where_the_focus_moves_on() {
        for (active, secret, unread) in [
            (true, false, false),
            (true, true, false),
            (true, false, true),
            (false, false, false),
            (false, true, false),
        ] {
            for held in ["", "Ada"] {
                for after in 1..5 {
                    for late in [false, true] {
                        // The last one gone doesn't show where nothing can be read.
                        if unread && late && after == 4 {
                            continue;
                        }
                        let page = Page {
                            moves: Some((after, late)),
                            secret,
                            unread,
                            ..Page::holding(held, active)
                        };
                        let short = page.types("hello", true).unwrap_err();
                        let astray = page.astray.borrow().chars().count();
                        // Told at once, unless it moved while the next was typed.
                        assert_eq!(astray, usize::from(late || !active));
                        assert_eq!(short.moved, active);
                        assert_eq!(short.typed, after + astray);
                        if !unread {
                            assert_eq!(short.there, Some(after), "{held:?} {active}");
                            assert_eq!(*page.holds.borrow(), "hello"[..after]);
                        }
                    }
                }
                // After the last one it may go on, but not before Enter is pressed.
                let on = |text: &str| {
                    let page = Page {
                        moves: Some((5, false)),
                        secret,
                        unread,
                        ..Page::holding(held, active)
                    };
                    let done = page.types(text, true);
                    assert!(page.astray.borrow().is_empty() || !active);
                    done
                };
                assert_eq!(on("hello"), Ok(false));
                if active {
                    assert!(on("hello\n").unwrap_err().moved);
                }
            }
        }
    }

    #[test]
    fn without_a_password_field_only_the_first_and_the_last_are_looked_for() {
        let page = Page {
            moves: Some((1, false)),
            ..Page::holding("", false)
        };
        let short = page.types("hello", false).unwrap_err();
        assert_eq!((short.typed, short.there), (5, Some(1)));
        assert_eq!(*page.astray.borrow(), "ello");
        // One that takes no more is as it was told before.
        let full = |password| {
            let page = Page {
                most: Some(3),
                ..Page::holding("", false)
            };
            page.types("hello", password).unwrap_err()
        };
        assert_eq!((full(false).typed, full(false).there), (5, Some(3)));
        assert_eq!((full(true).typed, full(true).there), (4, Some(3)));
        assert!(!full(true).moved);
    }

    #[test]
    fn a_letter_over_the_same_one_is_right_where_the_selection_isnt_told() {
        // Firefox, in a window that isn't the active one.
        for password in [false, true] {
            for (held, text, same) in [
                ("h", "h", true),
                ("h", "hello", false),
                ("hello", "hello", false),
                ("he", "hello", false),
                ("", "h", false),
                ("x", "h", false),
            ] {
                let page = Page::holding(held, false);
                assert_eq!(page.types(text, password), Ok(same), "{text} over {held}");
                assert_eq!(*page.holds.borrow(), text);
            }
            // Gone elsewhere, as soon as that shows.
            let page = Page {
                moves: Some((0, true)),
                ..Page::holding("h", false)
            };
            let short = page.types("hello", password).unwrap_err();
            assert_eq!(short.there, Some(0));
            let astray = page.astray.borrow().chars().count();
            assert_eq!(astray, if password { 2 } else { 5 });
            // Where the selection is told, it shows with the first.
            let page = Page {
                tells: true,
                moves: Some((0, true)),
                ..Page::holding("h", false)
            };
            assert!(page.types("hello", password).is_err());
            assert_eq!(*page.astray.borrow(), "h");
        }
    }

    #[test]
    fn another_control_took_the_focus_only_in_the_same_window_and_since() {
        let node = |name: &str| info(name, "entry", &[]).node;
        let began = Instant::now();
        let focus = |name: &str, frame: Option<&str>, at| Focus {
            node: node(name),
            frame: frame.map(node),
            at,
        };
        let frame = node("window");
        let taken = |latest: Focus| taken(&latest, &node("one"), Some(&frame), began);
        let now = Some(Instant::now());
        assert!(taken(focus("password", Some("window"), now)));
        assert!(taken(focus("password", None, now)));
        assert!(!taken(focus("one", Some("window"), now)));
        // The user, in another window of the same application.
        assert!(!taken(focus("password", Some("other"), now)));
        let before = began.checked_sub(Duration::from_millis(1));
        assert!(!taken(focus("password", Some("window"), before)));
    }

    #[test]
    fn what_arrived_is_told_by_the_fields_length() {
        let field = |text: &str, selection: Option<(i32, i32)>| Filled {
            text: text.into(),
            selection,
            selected: selected(text, selection, text.chars().count()),
            secret: false,
        };
        // At the first look, after so many characters.
        let first = |before: &Filled, now: &Filled, typed| arrived(before, None, now, typed);
        let empty = field("", None);
        // As seen in a test: into the password field, or the field before.
        assert_eq!(first(&empty, &empty, 1), 0);
        assert_eq!(first(&empty, &field("oute", None), 1), 4);
        assert_eq!(first(&empty, &field("outer", None), 1), 5);
        // Added to what is there.
        let held = field("Ada", None);
        assert_eq!(first(&held, &held, 1), 0);
        assert_eq!(first(&held, &field("Ada L", None), 1), 2);
        // Put in place of what is selected, which stays when nothing comes.
        let all = field("Ada", Some((0, 3)));
        assert_eq!(first(&all, &all, 1), 0);
        assert_eq!(first(&all, &field("B", None), 1), 1);
        let one = field("A", Some((0, 1)));
        assert_eq!(first(&one, &one, 1), 0);
        assert_eq!(first(&one, &field("A", None), 1), 1);
        let part = field("Ada", Some((1, 3)));
        assert_eq!(first(&part, &field("Al", None), 1), 1);
        // Only shorter: the page emptied it.
        assert_eq!(first(&held, &empty, 1), 0);
        // A browser completes the address.
        assert!(first(&empty, &field("example.com", Some((1, 11))), 1) >= 1);
        // An editor's paragraphs count as selected only all together.
        assert_eq!(selected("\u{fffc}\u{fffc}", Some((0, 2)), 40), Some(40));
        assert_eq!(selected("\u{fffc}\u{fffc}", Some((0, 1)), 40), None);
        assert_eq!(selected("ab\u{fffc}", Some((0, 2)), 40), Some(2));
    }

    #[test]
    fn only_the_first_text_takes_the_place_of_what_a_field_holds() {
        // Active or not, whatever its toolkit tells; one the agent picks, or that has the focus.
        for (has_keyboard, firefox) in [(true, false), (true, true), (false, false), (false, true)]
        {
            let work = || {
                if firefox {
                    Work::firefox(has_keyboard, false)
                } else {
                    Work::new(has_keyboard, false)
                }
            };
            for picks in [true, false] {
                let work = work();
                if picks {
                    work.picks("name");
                }
                assert!(work.replaces());
                // Sent in parts.
                for part in ["abc", "def", "ghi"] {
                    work.acts(&text(part));
                    assert!(!work.replaces(), "{has_keyboard} {firefox} {picks} {part}");
                }
                // All of it selected, by the agent's own key.
                work.acts(&key(&["ctrl+a"]));
                assert!(work.replaces());
                // Keys that place the caret or edit, before any text too.
                for keys in [
                    &["end"][..],
                    &["home"],
                    &["backspace"],
                    &["ctrl+a", "delete"],
                ] {
                    work.acts(&key(&["ctrl+a"]));
                    work.acts(&key(keys));
                    assert!(!work.replaces(), "{keys:?}");
                }
                // What leaves the text and the caret alone changes nothing.
                for keys in [&["ctrl+c"][..], &["pagedown"], &["escape"]] {
                    assert_eq!(edited_by(&key(keys)), None, "{keys:?}");
                }
                // To another request the field is new.
                assert!(!work.keys.newly_entered(&work.page, ASKED, &work.node()));
                assert!(work.keys.newly_entered(&work.page, Some(2), &work.node()));
                // Picked again, it is entered anew.
                work.picks("name");
                assert!(work.replaces());
            }
        }
        // What was sent is done with.
        assert_eq!(edited_by(&text("arch linux\n")), Some(false));
        assert_eq!(edited_by(&key(&["enter"])), Some(false));
        assert_eq!(edited_by(&key(&["end", "tab"])), Some(false));
        assert_eq!(edited_by(&key(&["tab", "a"])), Some(true));
        // A document's text is never replaced.
        let document = info("text", "text box", &[States::EDITABLE, States::MULTI_LINE]);
        let entry = info("text", "text box", &[States::EDITABLE]);
        let work = Work::new(true, false);
        assert!(!work.keys.replaces(&work.page, ASKED, &document));
        assert!(work.keys.replaces(&work.page, ASKED, &entry));
    }

    #[test]
    fn an_arrow_in_a_picked_field_leaves_it_meant() {
        for work in [Work::new(false, false), Work::firefox(false, false)] {
            let node = work.picks("name");
            assert!(work.judged().is_ok());
            work.acts(&text("abc"));
            assert!(work.judged().is_ok());
            work.acts(&key(&["left", "left"]));
            assert!(work.judged().is_ok());
            assert!(!work.keys.moved_on(&work.page));
            assert_eq!(work.keys.aimed(&work.page).unwrap().node, node);
            assert!(!work.replaces());
            // With a Tab it goes on.
            work.acts(&key(&["left", "tab"]));
            assert!(work.judged().is_ok());
            assert!(work.keys.moved_on(&work.page));
        }
    }

    #[test]
    fn a_click_in_the_field_enters_it_and_one_beside_it_doesnt() {
        let work = Work::new(true, false);
        let mut field = info("name", "entry", &[States::EDITABLE]);
        field.extents = Some(Extents {
            x: 10,
            y: 10,
            width: 200,
            height: 30,
        });
        let abc = text("abc");
        let open = [work.page.clone()];
        let click = |x, y| {
            work.keys.edits(&work.page, ASKED, Some(&field), &abc);
            let at = Point {
                x: work.page.at[0] + x,
                y: work.page.at[1] + y,
            };
            work.keys.clicking(Some(&work.page), &open, ASKED, Some(at));
            work.keys.replaces(&work.page, ASKED, &field)
        };
        assert!(click(50, 20));
        assert!(!click(50, 300));
        // Where it was isn't known, or which it was.
        field.extents = None;
        let click = |field: Option<&Info>| {
            work.keys.edits(&work.page, ASKED, field, &abc);
            let at = Some(Point {
                x: work.page.at[0] + 5,
                y: work.page.at[1] + 5,
            });
            work.keys.clicking(Some(&work.page), &open, ASKED, at);
            work.keys
                .newly_entered(&work.page, ASKED, &info("x", "entry", &[]).node)
        };
        assert!(click(None));
        // Text for a field that wasn't known may be in any: none is replaced.
        work.keys.edits(&work.page, ASKED, None, &abc);
        assert!(!work.keys.replaces(&work.page, ASKED, &field));
        assert!(work.keys.replaces(&work.other, ASKED, &field));
    }

    #[test]
    fn a_field_the_agent_had_to_pick_again_keeps_what_it_typed() {
        let work = Work::new(false, true);
        work.picks("name");
        assert!(work.judged().is_ok());
        work.acts(&text("abc"));
        assert_eq!(work.judged(), LOST);
        assert!(work.turned_back());
        work.picks("name");
        assert_eq!(work.judged(), Ok("given".into()));
        assert!(!work.replaces());
        // Another field instead is a new one, and so is this one after it.
        work.picks("address");
        assert!(work.replaces());
        work.picks("name");
        assert!(work.replaces());
    }

    /// Each kind of action there is, but for clicks.
    fn others() -> Vec<(Action, bool)> {
        let at = Point { x: 1, y: 1 };
        let tool = Action::Tool {
            skill: "mail".into(),
            tool: "open".into(),
            params: Default::default(),
        };
        let open = Action::Open {
            url: "https://example.com/login".into(),
        };
        let launch = Action::Launch {
            query: "firefox".into(),
            settle: true,
        };
        let focus = Action::Focus {
            window: "0x2".into(),
        };
        let close = Action::Close {
            window: "0x2".into(),
        };
        let set = Action::Set {
            setting: "theme".into(),
            value: "dark".into(),
        };
        // With whether what had the focus in each window has it still.
        vec![
            (open, false),
            (launch, false),
            (tool, false),
            (key(&["enter"]), false),
            (key(&["ctrl+t"]), false),
            (key(&["tab", "enter"]), false),
            (key(&["no such key"]), false),
            (text("firefox example.com\n"), false),
            (close, false),
            (focus, true),
            (Action::Workspace { number: 2 }, true),
            (Action::Arrange(skyarch_tools::Arrange::default()), true),
            (set, true),
            (Action::Revert, true),
            (Action::Upgrade, true),
            (Action::Move { at }, true),
            (key(&["pagedown"]), true),
        ]
    }

    #[test]
    fn what_may_open_something_ends_what_was_known_in_every_window() {
        for (action, stays) in others() {
            // Picked, or only seen to have the focus: a new tab may take it with no event.
            let picked = Work::new(false, true);
            picked.picks("name");
            let seen = Work::new(false, true);
            for (work, known) in [(picked, "given"), (seen, "name")] {
                assert_eq!(work.judged(), Ok(known.into()));
                // Done in another window, or while no window is worked in.
                work.acts_in(&work.other, &action);
                let expected = if stays { Ok(known.into()) } else { LOST };
                assert_eq!(work.judged(), expected, "{action:?}");
                let open = [work.page.clone()];
                work.keys.acting(None, &open, ASKED, &action);
                if !stays {
                    assert_eq!(work.judged(), LOST, "{action:?}");
                    assert!(work.keys.last(&work.page).unwrap().given.is_none());
                }
            }
        }
        // A window that opens then is a new one, and says what has the focus in it.
        let work = Work::new(false, true);
        let open = [work.other.clone()];
        let launch = &others()[1].0;
        work.keys.acting(Some(&work.other), &open, ASKED, launch);
        assert_eq!(work.judged(), Ok("name".into()));
        // Without a password field the control is known, but not that it has the focus still.
        let work = Work::new(false, false);
        work.picks("search");
        work.acts(&others()[0].0);
        assert!(work.judged().is_ok());
        assert!(work.keys.moved_on(&work.page));
        assert!(work.turned_back());
    }

    #[test]
    fn a_control_of_another_tab_gets_nothing() {
        let window = info("window", "frame", &[]).node;
        for picked in [true, false] {
            let mut work = Work::new(false, true);
            work.told.whole.push((window.clone(), sign_in()));
            if picked {
                work.picks("name");
            }
            assert!(work.judged().is_ok());
            // The person goes to another tab there, and on to another window.
            work.told.elsewhere.set(true);
            assert_eq!(work.judged(), LOST);
            assert!(work.turned_back());
            assert_eq!(work.judged(), LOST);
            assert!(!work.turned_back(), "the person is asked");
            // Back again.
            work.told.elsewhere.set(false);
            assert!(work.judged().is_ok());
        }
        // The active window says itself what has the focus.
        let work = Work::new(true, true);
        work.told.elsewhere.set(true);
        assert_eq!(work.judged(), Ok("name".into()));
    }

    #[test]
    fn without_a_password_field_text_leaves_the_field_known_and_a_tab_doesnt() {
        let work = Work::new(false, false);
        work.picks("search");
        assert_eq!(work.judged(), Ok("given".into()));
        work.acts(&text("arch linux"));
        // Enter there is judged on the search field.
        assert_eq!(work.judged(), Ok("given".into()));
        assert!(!work.keys.moved_on(&work.page));
        work.acts(&key(&["tab"]));
        assert!(work.judged().is_ok());
        assert!(work.keys.moved_on(&work.page));
        // So nothing is typed for, or selected in, the field from before.
        assert!(work.keys.judged(&work.page).is_none());
        let work = Work::new(true, false);
        assert!(work.judged().is_ok());
        work.acts(&key(&["tab"]));
        assert!(work.judged().is_ok());
        assert!(!work.keys.moved_on(&work.page));
    }

    #[test]
    fn a_click_is_proof_only_for_a_moment() {
        let name = info("name", "entry", &[States::EDITABLE]);
        let told = |clicked: &Clicked| {
            let mut found = focus_on(&name);
            found.0.at = Some(clicked.at);
            role(Told::new(Some(found), Some(true)).reach_after(false, Some(clicked), true))
        };
        let clicked = click(Instant::now(), None);
        assert_eq!(told(&clicked), Ok("entry".into()));
        // The person was asked since.
        let asked = Clicked {
            asked: true,
            ..clicked.clone()
        };
        assert_eq!(told(&asked), Err(Unsure::MaybePassword));
        let typed = Clicked {
            typed: true,
            ..clicked
        };
        assert_eq!(told(&typed), Err(Unsure::MaybePassword));
        if let Some(at) = Instant::now().checked_sub(CLICK_LANDS) {
            assert_eq!(told(&click(at, None)), Err(Unsure::MaybePassword));
        }
    }

    /// The agent clicks with the pointer in the name field of `work`, which can't be given the focus
    /// (GTK 4), and that takes it.
    fn points(work: &mut Work) {
        work.clicks_in(&work.page);
        work.told.latest[0].1.0.at = Some(Instant::now());
    }

    /// The last click in `work` was longer ago than what it changed may take to show.
    fn click_is_over(work: &Work) {
        let mut done = lock(&work.keys.done);
        let clicked = done.get_mut(&work.page.address).unwrap().clicked.as_mut();
        clicked.unwrap().at -= CLICK_LANDS;
    }

    #[test]
    fn a_clicked_field_of_the_active_window_stays_known_after_text_and_keys() {
        for first in [text("abc"), key(&["end"]), key(&["backspace"]), key(&["a"])] {
            let mut work = Work::new(true, true);
            points(&mut work);
            assert_eq!(work.judged(), Ok("name".into()));
            work.acts(&first);
            // At once, and not only when the click is long ago.
            for next in [text("def"), key(&["backspace"]), key(&["end"]), text("g")] {
                assert_eq!(work.judged(), Ok("name".into()), "{first:?}, {next:?}");
                work.acts(&next);
            }
            // Name, Tab, password: the window says where the Tab went.
            work.acts(&key(&["tab"]));
            assert_eq!(work.judged(), Ok("name".into()));
            // Not once the user is in another window: then it says nothing.
            points(&mut work);
            assert!(work.judged().is_ok());
            work.acts(&first);
            work.has_keyboard = false;
            assert_eq!(work.judged(), LOST);
        }
        // Without the focus, the field is no more known than it was.
        let mut work = Work::new(true, true);
        points(&mut work);
        assert!(work.judged().is_ok());
        work.acts(&text("abc"));
        work.told.latest[0].1.1.states = States(1 << States::EDITABLE);
        work.told.whole = vec![(info("window", "frame", &[]).node, sign_in())];
        assert_eq!(work.judged(), LOST);
    }

    #[test]
    fn a_click_that_gave_nothing_the_focus_leaves_it_unknown_until_it_is_over() {
        // The name field says that it has the focus, maybe from before the click.
        let work = Work::new(true, true);
        assert!(work.keys.landing(&work.page, ASKED).is_none());
        work.clicks_in(&work.page);
        assert_eq!(work.judged(), LOST);
        // Nobody is asked about a field that is known a moment later, for which the approval
        // wouldn't be.
        let left = work.keys.landing(&work.page, ASKED).unwrap();
        assert!(left > Duration::ZERO && left <= CLICK_LANDS);
        assert_eq!(work.keys.landing(&work.page, Some(2)), None);
        // Nor does text sent there tell more of it.
        work.acts(&text("abc"));
        assert_eq!(work.judged(), LOST);
        assert!(work.keys.landing(&work.page, ASKED).is_some());
        click_is_over(&work);
        work.keys.read_again();
        assert_eq!(work.judged(), Ok("name".into()));
        assert_eq!(work.keys.landing(&work.page, ASKED), None);
        // The person's answer changes nothing of that.
        work.keys.answered();
        assert_eq!(work.judged(), Ok("name".into()));
        // In a window that isn't the active one, waiting tells nothing.
        let work = Work::new(false, true);
        work.clicks_in(&work.page);
        assert_eq!(work.judged(), LOST);
        assert_eq!(work.keys.landing(&work.page, ASKED), None);
    }

    #[test]
    fn a_clicked_field_is_clicked_again_after_the_answer() {
        let mut work = Work::new(false, true);
        let open = [work.page.clone(), work.other.clone()];
        let at = Point { x: 30, y: 40 };
        work.keys.clicking(Some(&work.page), &open, ASKED, Some(at));
        work.told.latest[0].1.0.at = Some(Instant::now());
        assert_eq!(work.judged(), Ok("name".into()));
        // The answer took its time, and the window tells nothing of a focus that moved on.
        work.keys.answered();
        assert_eq!(work.judged(), LOST);
        assert_eq!(work.keys.clicked_on(&work.page, ASKED), Some(at));
        assert_eq!(work.keys.clicked_on(&work.page, Some(2)), None);
        // Clicked again, only what is reported from then on counts.
        work.keys.clicks_again(&work.page);
        assert_eq!(work.judged(), LOST);
        work.told.latest[0].1.0.at = Some(Instant::now());
        work.keys.read_again();
        assert_eq!(work.judged(), Ok("name".into()));
        // The window may have moved meanwhile.
        let mut moved = work.page.clone();
        moved.at = [100, 200];
        let there = Some(Point { x: 130, y: 240 });
        assert_eq!(work.keys.clicked_on(&moved, ASKED), there);
        // Not where something was sent since: the caret is somewhere in the text.
        work.acts(&text("abc"));
        assert_eq!(work.keys.clicked_on(&work.page, ASKED), None);
        // Nor where the focus can be given.
        work.picks("name");
        assert_eq!(work.keys.clicked_on(&work.page, ASKED), None);
    }

    #[test]
    fn the_text_in_an_entry_is_a_part_of_it() {
        let node = |name: &str| info(name, "entry", &[]).node;
        // GTK 4: the text in the entry, in a box, in the window.
        let parent = |of: &Node| {
            let above = [("text", "entry"), ("entry", "box"), ("box", "window")];
            let (_, up) = above.iter().find(|(name, _)| node(name) == *of)?;
            Some(node(up))
        };
        // The text says that it takes the focus, not that it takes text.
        let entry = |states: &[u32]| info("entry", "text box", states);
        let chain = [
            info("text", "none", &[States::FOCUSABLE]),
            entry(&[States::EDITABLE]),
        ];
        let hit = nearest_usable(chain, |_| None).unwrap();
        assert_eq!(hit.node, node("text"));
        let takes = |found: &str, field: &Info| takes_click(&node(found), field, parent);
        assert!(takes("text", &entry(&[States::EDITABLE, States::ENABLED])));
        assert!(!takes("other", &entry(&[States::EDITABLE])));
        assert!(!takes("text", &entry(&[])));
        assert!(!takes("text", &entry(&[States::EDITABLE, States::DEFUNCT])));
        assert!(is_part_of(&node("text"), &node("entry"), parent));
        assert!(is_part_of(&node("entry"), &node("entry"), parent));
        assert!(!is_part_of(&node("other"), &node("entry"), parent));
        assert!(!is_part_of(&node("entry"), &node("text"), parent));
        assert!(!is_part_of(&node("text"), &node("window"), parent));
    }

    #[test]
    fn what_chooses_the_focus_is_told_from_what_goes_to_it() {
        for keys in ["tab", "shift+tab", "enter", "ctrl+l", "down", "no such key"] {
            assert!(chooses_focus(&key(&["end", keys])), "{keys}");
        }
        for keys in ["end", "ctrl+a", "backspace", "x"] {
            assert!(!chooses_focus(&key(&[keys])), "{keys}");
        }
        assert!(!chooses_focus(&text("a\tb")));
        assert!(chooses_focus(&Action::Open { url: "x".into() }));
        assert!(!chooses_focus(&Action::Revert));
    }

    #[test]
    fn a_field_to_pick_is_asked_for_once() {
        let work = Work::new(false, true);
        assert!(work.judged().is_ok());
        assert!(!work.turned_back());
        work.acts(&key(&["tab"]));
        assert_eq!(work.judged(), LOST);
        assert!(work.turned_back());
        // The same again, or anything else there: the person is asked.
        assert!(!work.turned_back());
        // Also after a pick in between that didn't give the focus.
        for _ in 0..3 {
            work.clicks_in(&work.page);
            assert_eq!(work.judged(), LOST);
            assert!(!work.turned_back());
        }
        // Or after the person's yes, as the control isn't known yet.
        work.acts(&text("abc"));
        assert_eq!(work.judged(), LOST);
        assert!(!work.turned_back());
        // A pick that takes is not enough, but what is done with it.
        work.picks("name");
        assert_eq!(work.judged(), Ok("given".into()));
        work.acts(&text("abc"));
        assert_eq!(work.judged(), LOST);
        assert!(work.turned_back());
        // The active window tells: picking wouldn't tell more.
        let work = Work::new(true, true);
        assert!(work.judged().is_ok());
        assert!(!work.turned_back());
    }

    #[test]
    fn what_other_chats_do_doesnt_turn_back_twice() {
        let work = Work::new(false, true);
        let open = [work.page.clone(), work.other.clone()];
        work.acts(&key(&["tab"]));
        assert_eq!(work.judged(), LOST);
        assert!(work.turned_back());
        for _ in 0..3 {
            // Another chat works in its own window: known there, pressed, and turned back.
            let theirs = Some(2);
            work.keys.clicking(Some(&work.other), &open, theirs, None);
            work.keys
                .given_with(&work.other, &info("note", "entry", &[]).node, true, None);
            assert!(work.judged_in(&work.other, theirs).is_ok());
            work.keys
                .acting(Some(&work.other), &open, theirs, &key(&["tab"]));
            assert_eq!(work.judged_in(&work.other, theirs), LOST);
            work.keys.turn_back(&work.other, theirs);
            assert_eq!(work.judged(), LOST);
            assert!(!work.turned_back());
        }
        // A chat that comes to the window later is told once too.
        assert_eq!(work.judged_in(&work.page, Some(3)), LOST);
        assert!(work.keys.turn_back(&work.page, Some(3)));
    }

    #[test]
    fn text_a_field_refused_leaves_the_next_where_it_would_have_gone() {
        let work = Work::new(true, false);
        work.picks("name");
        let refused = || {
            let before = work.keys.edited(&work.page);
            work.acts(&text("ł"));
            assert!(!work.replaces());
            work.keys.not_edited(&work.page, before);
        };
        refused();
        assert!(work.replaces());
        work.acts(&text("b"));
        refused();
        assert!(!work.replaces());
    }

    #[test]
    fn a_control_that_doesnt_take_the_focus_again_is_asked_about() {
        let work = Work::new(false, true);
        let node = work.picks("name");
        assert!(work.judged().is_ok());
        // Right before the text the window gave the focus to another one.
        work.keys.lost(&work.page, ASKED, &node);
        assert_eq!(work.judged(), LOST);
        assert!(!work.turned_back());
        // Picked again, it isn't believed again.
        work.picks("name");
        assert_eq!(work.judged(), LOST);
        assert!(!work.turned_back());
        // Another one may take it.
        work.picks("address");
        assert_eq!(work.judged(), Ok("given".into()));
    }

    #[test]
    fn text_the_person_typed_in_a_picked_field_is_told_of_once() {
        let work = Work::new(false, true);
        let node = info("name", "entry", &[]).node;
        let pick = |held: &str| {
            work.clicks_in(&work.page);
            let held = work.keys.held_as(held);
            work.keys.given_with(&work.page, &node, true, Some(held));
        };
        let changed = |by, now: &str| {
            let now = || Some(work.keys.held_as(now));
            work.keys.changed(&work.page, by, &node, now)
        };
        pick("Ada");
        assert!(!changed(ASKED, "Ada"));
        // Of the same length too.
        assert!(changed(ASKED, "Bob"));
        assert!(!changed(ASKED, "Bob"), "it goes on then");
        assert!(!changed(ASKED, "Bobby"));
        // Another field, or one whose text can't be read, isn't known to have changed.
        let other = info("address", "entry", &[]).node;
        let now = || Some(work.keys.held_as("x"));
        assert!(!work.keys.changed(&work.page, ASKED, &other, now));
        assert!(!work.keys.changed(&work.page, ASKED, &node, || None));
        assert!(!changed(Some(2), "x"), "another request didn't pick it");
        // What the agent's own keys delete isn't the person's doing.
        let work = Work::new(false, true);
        work.clicks_in(&work.page);
        let held = work.keys.held_as("Ada");
        work.keys.given_with(&work.page, &node, true, Some(held));
        assert_eq!(work.judged(), Ok("given".into()));
        work.acts(&key(&["backspace"]));
        let now = || Some(work.keys.held_as("Ad"));
        assert!(!work.keys.changed(&work.page, ASKED, &node, now));
    }

    /// GTK 3's entry: the caret, and the other end of what is selected.
    struct Entry {
        at: std::cell::Cell<(i32, i32)>,
        /// Whether it can be set.
        takes: bool,
    }

    impl Marks for Entry {
        fn marked(&self) -> Option<Marked> {
            let (caret, bound) = self.at.get();
            Some(Marked {
                selection: (caret != bound).then(|| (caret.min(bound), caret.max(bound))),
                caret,
            })
        }

        fn select(&self, from: i32, to: i32) {
            if self.takes {
                self.at.set((to, from));
            }
        }

        fn set_caret(&self, at: i32) {
            self.select(at, at);
        }
    }

    #[test]
    fn the_focus_given_again_leaves_the_selection_as_it_was() {
        // "hello", with nothing selected, the last letter by Shift+Left, the first two by
        // Shift+Right, and all of it.
        for before in [(3, 3), (4, 5), (2, 0), (5, 0), (0, 5)] {
            let entry = Entry {
                at: before.into(),
                takes: true,
            };
            let marked = entry.marked().unwrap();
            // As it was already.
            assert_eq!(mark_again(&entry, marked), Ok(()));
            // Given the focus, it selects all.
            entry.at.set((5, 0));
            assert_eq!(mark_again(&entry, marked), Ok(()));
            assert_eq!(entry.at.get(), before);
        }
        let stuck = Entry {
            at: (5, 0).into(),
            takes: false,
        };
        let one = Marked {
            selection: Some((4, 5)),
            caret: 4,
        };
        assert!(mark_again(&stuck, one).is_err());
    }

    #[test]
    fn a_field_that_shows_a_mask_holds_a_password() {
        for masked in ["●●", "••••••", "***", "✱✱"] {
            assert!(is_masked(masked), "{masked}");
        }
        for text in ["", "*", "●", "●•", "** important", "--", "aa", "*a"] {
            assert!(!is_masked(text), "{text}");
        }
    }

    #[test]
    fn a_menu_bars_entry_is_listed_and_the_menu_itself_isnt() {
        let file = info("File", "menu", &[]);
        assert!(opens_menu(&file, || Some("click".into())));
        // The menu it opens, or a page's own.
        assert!(!opens_menu(&file, || None));
        let unnamed = Info {
            name: String::new(),
            ..file.clone()
        };
        assert!(!opens_menu(&unnamed, || Some("click".into())));
        assert!(!opens_menu(&info("Open", "label", &[]), || Some(
            "click".into()
        )));
    }

    #[test]
    fn keys_that_may_come_before_others_dont_move_the_focus() {
        let sends = |action: &Action, in_text| match Touches::of(action, in_text) {
            Touches::Here(sends) => sends,
            Touches::Anything => Sends::Moves,
            Touches::Nothing => panic!("{action:?} sends something"),
        };
        for stays in ["backspace", "delete", "end", "shift+left", "ctrl+v"] {
            assert_eq!(sends(&key(&[stays]), true), Sends::Stays, "{stays}");
        }
        for moves in [
            "tab", "enter", "escape", "left", "down", "f6", "ctrl+l", "alt+d",
        ] {
            assert_eq!(sends(&key(&[moves]), true), Sends::Moves, "{moves}");
        }
        assert_eq!(sends(&key(&["a"]), true), Sends::Text);
        // On a page a letter is a shortcut.
        assert_eq!(sends(&key(&["a"]), false), Sends::Moves);
        assert_eq!(sends(&key(&["pagedown"]), false), Sends::Stays);
        assert_eq!(sends(&key(&["end", "enter"]), true), Sends::Moves);
        assert_eq!(sends(&text("abc"), true), Sends::Text);
        assert_eq!(sends(&text("abc\n"), true), Sends::Moves);
        // Only what goes to the next control surely leaves the other windows alone.
        assert_eq!(
            Touches::of(&key(&["shift+tab", "down"]), true),
            Touches::Here(Sends::Moves)
        );
        assert_eq!(Touches::of(&key(&["alt+d"]), true), Touches::Anything);
        assert_eq!(
            Touches::of(&text("a\tb"), true),
            Touches::Here(Sends::Moves)
        );
    }

    #[test]
    fn an_unknown_field_says_what_it_may_be() {
        let window = info("window", "frame", &[]).node;
        let unknown =
            |walk: Walk| role(Told::silent(&window, walk).reach(false, None)).unwrap_err();
        assert_eq!(unknown(sign_in()), Unsure::MaybePassword);
        assert_eq!(unknown(search()), Unsure::Untold);
        // Read in part: what is missing may be a password field.
        let cut = Walk {
            truncated: true,
            ..search()
        };
        assert_eq!(unknown(cut), Unsure::MaybePassword);
        let gap = Walk {
            unread: 1,
            ..search()
        };
        assert_eq!(unknown(gap), Unsure::MaybePassword);
        let silent = Walk {
            unread: 1,
            ..walk(&[])
        };
        assert_eq!(unknown(silent), Unsure::MaybePassword);
        // A page its browser hasn't filled in yet.
        let loading = walk(&[
            (0, info("window", "frame", &[])),
            (1, info("page", "document web", &[])),
            (1, info("search", "entry", &[States::EDITABLE])),
        ]);
        assert_eq!(unknown(loading), Unsure::MaybePassword);
        // Electron's window without a tree.
        let bare = walk(&[(0, info("window", "frame", &[]))]);
        assert_eq!(unknown(bare), Unsure::NoTree);
    }

    #[test]
    fn windows_that_cant_be_told_apart_are_unknown() {
        // The same page twice, at the same size, neither active: the user is in a terminal.
        let twins = [
            seen("Sign in — Mozilla Firefox", [1253, 1120], false),
            seen("Sign in — Mozilla Firefox", [1253, 1120], false),
        ];
        let agents = window("Sign in — Mozilla Firefox", [1253, 1120], 2);
        assert_eq!(which(&twins, &agents, &[]), Which::Several);
        let windows = [
            info("first", "frame", &[]).node,
            info("second", "frame", &[]).node,
        ];
        let unknown = |first: Walk, second: Walk| {
            let mut told = Told::silent(&windows[0], first);
            told.whole.push((windows[1].clone(), second));
            role(super::reach(
                &told,
                &Frame::Untold,
                &windows,
                false,
                None,
                false,
            ))
            .unwrap_err()
        };
        assert_eq!(unknown(sign_in(), sign_in()), Unsure::MaybePassword);
        // A password field in either counts.
        assert_eq!(unknown(search(), sign_in()), Unsure::MaybePassword);
        assert_eq!(unknown(search(), search()), Unsure::Untold);
        // One that isn't in the tree may hold anything, whatever the others do.
        let told = Told::new(None, Some(false));
        let absent = |windows| {
            role(super::reach(
                &told,
                &Frame::Absent,
                windows,
                true,
                None,
                false,
            ))
        };
        assert_eq!(absent(&windows), Err(Unsure::MaybePassword));
        assert_eq!(absent(&[]), Err(Unsure::NoTree));
        assert_eq!(told.read.get(), 0);
    }

    #[test]
    fn the_innermost_focused_control_is_the_one() {
        let focused = |path: &str, role: &str| info(path, role, &[States::FOCUSED]);
        let name = |walk: &Walk| focused_in(walk).map(|i| i.name.clone());
        let nested = walk(&[
            (0, focused("window", "frame")),
            (1, focused("page", "document web")),
            (2, focused("link", "link")),
        ]);
        assert_eq!(name(&nested).as_deref(), Some("link"));
        // Two that aren't inside each other: neither.
        let apart = walk(&[
            (0, info("window", "frame", &[])),
            (1, focused("bar", "entry")),
            (1, focused("page", "document web")),
            (2, info("text", "static", &[])),
        ]);
        assert_eq!(name(&apart), None);
        // Of a page read in part, what is focused may be further in; a text field is the end.
        let cut = Walk {
            truncated: true,
            ..nested
        };
        assert_eq!(name(&cut), None);
        let mut field = cut;
        field.nodes[2].states = States(1 << States::EDITABLE | 1 << States::FOCUSED);
        assert_eq!(name(&field).as_deref(), Some("link"));
        // The window's own focus is no control's.
        assert_eq!(name(&walk(&[(0, focused("window", "frame"))])), None);
    }

    #[test]
    fn a_tab_or_an_item_is_focused_only_while_what_holds_it_is() {
        // FeatherPad as it is worked in, and its save dialog: the current tab and folder say they are
        // focused, and the field that is beside them.
        let focused = |path: &str, role: &str| info(path, role, &[States::FOCUSED]);
        let editor = |text: &[u32], tabs: &[u32]| {
            walk(&[
                (0, info("window", "frame", &[])),
                (1, info("tabs", "page tab list", tabs)),
                (2, focused("Untitled", "page tab")),
                (1, info("page", "panel", &[])),
                (2, info("text", "text", text)),
            ])
        };
        let name = |mut walk: Walk, qt: bool| {
            believe(&mut walk.nodes, || qt);
            focused_in(&walk).map(|i| i.name.clone())
        };
        let field = [States::EDITABLE, States::FOCUSED];
        assert_eq!(name(editor(&field, &[]), false), None);
        assert_eq!(name(editor(&field, &[]), true).as_deref(), Some("text"));
        // Not the active window: nothing has it, and the tab doesn't either.
        assert_eq!(name(editor(&[States::EDITABLE], &[]), true), None);
        // The tabs have it: so does the tab. Another toolkit's word is taken for it.
        let tabs = || editor(&[States::EDITABLE], &[States::FOCUSED]);
        assert_eq!(name(tabs(), true).as_deref(), Some("Untitled"));
        let tab = editor(&[States::EDITABLE], &[]);
        assert_eq!(name(tab, false).as_deref(), Some("Untitled"));
        // A tree's items are all right below it, however deep they are shown.
        let mut dialog = walk(&[
            (0, info("window", "dialog", &[])),
            (1, focused("Files", "tree")),
            (2, info("Documents", "tree item", &[])),
            (2, focused("Downloads", "tree item")),
        ]);
        assert_eq!(name(dialog.clone(), true).as_deref(), Some("Downloads"));
        dialog.nodes[1] = info("Files", "tree", &[]);
        dialog.nodes[1].depth = 1;
        assert_eq!(name(dialog, true), None);
    }

    #[test]
    fn a_control_that_gave_no_answer_is_not_used_again() {
        let late = || {
            let timeout = std::io::Error::from(std::io::ErrorKind::TimedOut);
            Err(skyarch_a11y::Error::from(zbus::Error::from(timeout)))
        };
        let answered = |answer| answered("press", answer, None);
        assert_eq!(
            answered(Ok(Some(true))),
            Ok(Activated::Action("press".into()))
        );
        assert!(matches!(answered(Ok(Some(false))), Err(NotUsed::Click(_))));
        assert!(matches!(answered(late()), Err(NotUsed::Unknown(_))));
        // A window it opened is the answer: it was done.
        let opened = super::answered("press", Ok(None), Some("Save As".into())).unwrap();
        assert_eq!(opened.opened(), Some("Save As"));
        assert_eq!(opened.describe(), "action press");
        assert!(!opened.focused());
        // The controls inside it: none is tried after one that may have acted.
        let mut told = 0;
        let mut answers = vec![Ok(Some(false)), late(), Ok(Some(true))].into_iter();
        let outcome = first_told(std::iter::from_fn(|| {
            told += 1;
            Some(answered(answers.next()?))
        }));
        assert!(matches!(outcome, Some(Err(NotUsed::Unknown(_)))));
        assert_eq!(told, 2);
        let refused = [Ok(Some(false)), Ok(Some(false))].map(answered);
        assert_eq!(first_told(refused.into_iter()), None);
    }

    #[test]
    fn a_control_line_says_what_is_on() {
        let control = Control {
            node: Node::new(":1.7", "/org/a11y/atspi/accessible/1").unwrap(),
            role: "toggle button".into(),
            name: "Workspace 2".into(),
            focused: false,
            editable: false,
            disabled: false,
            on: vec!["pressed"],
            rect: [0, 0, 28, 26],
            menu: None,
            astray: false,
            rough: false,
        };
        assert_eq!(
            control.line(3),
            "[3] toggle button \"Workspace 2\" (pressed)"
        );
    }

    #[test]
    fn a_disabled_control_is_listed_as_one() {
        use skyarch_a11y::States as S;
        let line = |role: &str, states: &[u32]| {
            Control::of(&info("Save", role, states), [0, 0, 80, 30]).line(1)
        };
        // GTK 4 says only that a control takes input, or nothing.
        assert_eq!(
            line("push button", &[S::SENSITIVE, S::FOCUSABLE]),
            "[1] push button \"Save\""
        );
        assert_eq!(
            line("push button", &[S::FOCUSABLE]),
            "[1] push button \"Save\" (disabled)"
        );
        assert_eq!(
            line("entry", &[S::EDITABLE]),
            "[1] entry \"Save\" (editable) (disabled)"
        );
        // Chromium's field that is only to be read can still be used to copy from.
        assert_eq!(
            line("entry", &[S::READ_ONLY, S::FOCUSABLE]),
            "[1] entry \"Save\""
        );
        // A button isn't, whatever it says of its value.
        assert!(line("push button", &[S::READ_ONLY]).ends_with("(disabled)"));
    }

    #[test]
    fn text_is_one_clean_line() {
        assert_eq!(
            clean("  Fewer trackers,\n faster \u{fffc} browsing.  "),
            "Fewer trackers, faster browsing."
        );
        assert_eq!(clean("\u{fffc}\u{fffc}"), "");
        let long = "word ".repeat(100);
        assert_eq!(clean(&long).chars().count(), LINE_BUDGET + 1);
    }

    /// An object as read, with its state bits.
    fn info(path: &str, role: &str, states: &[u32]) -> Info {
        Info {
            node: Node::new(":1.7", &format!("/org/a11y/atspi/accessible/{path}")).unwrap(),
            role: role.into(),
            name: path.into(),
            states: skyarch_a11y::States(states.iter().map(|bit| 1u64 << bit).sum()),
            extents: None,
            depth: 0,
        }
    }

    #[test]
    fn where_to_type_names_the_fields_that_take_text() {
        // Nodes as they are walked, by depth, and those of them that are in the list.
        let read = |nodes: &[(usize, &str, &str, &[u32])]| {
            let walked: Vec<Info> = nodes
                .iter()
                .map(|(depth, path, role, states)| Info {
                    depth: *depth,
                    ..info(path, role, states)
                })
                .collect();
            let listed = walked.iter().filter(|i| i.role != "filler");
            Controls {
                list: listed.map(|i| Control::of(i, [0, 0, 9, 9])).collect(),
                text: Vec::new(),
                more_text: false,
                nodes: walked.len(),
                took: Duration::ZERO,
                to_type: None,
                truncated: false,
                walked,
            }
        };
        let to_type = |controls: &Controls| controls.where_to_type(100, |n| n.path.ends_with("m"));
        let one: &[u32] = &[States::EDITABLE, States::ENABLED, States::SENSITIVE];
        let lines: &[u32] = &[
            States::EDITABLE,
            States::ENABLED,
            States::SENSITIVE,
            States::MULTI_LINE,
        ];
        let on: &[u32] = &[States::ENABLED, States::SENSITIVE];
        let ends = |controls: &Controls, with: &str| {
            let told = to_type(controls).unwrap();
            assert!(told.ends_with(with), "{told}");
        };

        ends(
            &read(&[(1, "b", "push button", on), (1, "a", "text", lines)]),
            "then type: [2] (several lines) is the only one.",
        );
        // An editor with its search bar: the combo box and its entry are one.
        let editor: [(usize, &str, &str, &[u32]); 5] = [
            (1, "a", "text", lines),
            (1, "f", "filler", on),
            (2, "c", "combo box", one),
            (3, "e", "text", one),
            (2, "b", "push button", on),
        ];
        ends(&read(&editor), "then type: [1] (several lines) or [3].");
        // A page's text whose paragraphs can be edited too is one field.
        ends(
            &read(&[
                (1, "d", "section", lines),
                (2, "p", "paragraph", one),
                (2, "q", "paragraph", one),
            ]),
            "[1] (several lines) is the only one.",
        );
        // Neither a password field nor one that hides its text is named, nor what can't be used.
        let sign_in: [(usize, &str, &str, &[u32]); 3] = [
            (1, "u", "entry", one),
            (1, "p", PASSWORD, one),
            (1, "g", "entry", &[States::EDITABLE]),
        ];
        ends(
            &read(&sign_in),
            "[1] is the only one that isn't for a password.",
        );
        ends(
            &read(&[(1, "u", "entry", one), (1, "m", "entry", one)]),
            "[1] is the only one that isn't for a password.",
        );
        assert_eq!(to_type(&read(&sign_in[1..])), None);
        assert_eq!(to_type(&read(&[(1, "b", "push button", on)])), None);
        // Only a field that is the only one, no password field beside it, can be the one that is meant.
        let hides = |node: &Node| node.path.ends_with('m');
        for (nodes, one, none) in [
            (&editor[..1], true, false),
            (&editor[1..], true, false),
            (&editor[..], false, false),
            (&sign_in[..], false, false),
            (&sign_in[1..], false, false),
            (&[(1, "m", "entry", one)][..], false, false),
            (&[(1, "b", "push button", on)][..], false, true),
        ] {
            let mut form = read(nodes);
            assert_eq!(
                (form.has_one_field(hides), form.has_no_field()),
                (one, none),
                "{nodes:?}"
            );
            form.truncated = true;
            assert!(!form.has_one_field(hides) && !form.has_no_field());
        }
        // Of many none is named.
        let names = ["1", "2", "3", "4", "5", "6", "7"];
        let form: Vec<_> = names.iter().map(|n| (1, *n, "entry", one)).collect();
        ends(&read(&form), "it is for, then type.");
        // Nor when one of them isn't shown: the one shown isn't the only one.
        for (shown, with) in [
            (1, "it is for, then type."),
            (2, "it is for, then type."),
            (3, "then type: [1], [2] or [3]."),
        ] {
            let told = read(&form[..3]).where_to_type(shown, |_| false).unwrap();
            assert!(told.ends_with(with), "{shown}: {told}");
        }
        // One that can't be used now, or that is part of a field shown, is no other field.
        let last = |nodes: &[(usize, &str, &str, &[u32])]| read(nodes).where_to_type(1, |_| false);
        for nodes in [
            [
                (1, "a", "text", lines),
                (1, "g", "entry", &[States::EDITABLE]),
            ],
            [(1, "d", "section", lines), (2, "p", "paragraph", one)],
        ] {
            let told = last(&nodes).unwrap();
            assert!(told.ends_with("is the only one."), "{told}");
        }
        assert_eq!(
            last(&[(1, "b", "push button", on), (1, "a", "text", lines)]),
            None
        );
    }

    #[test]
    fn a_dialog_with_the_users_folders_picks_files() {
        let read = |nodes: &[(&str, &str)]| -> Vec<Info> {
            let nodes = nodes.iter();
            nodes.map(|(name, role)| info(name, role, &[])).collect()
        };
        let folders = ["Downloads".to_owned(), "anna".to_owned()];
        for (nodes, files) in [
            // GTK's says so.
            (vec![("Open", "file chooser")], true),
            // Qt's is a dialog, with the home folder at the side, or a folder in the list.
            (vec![("Save", "dialog"), ("anna", "list item")], true),
            (vec![("Save", "dialog"), ("Downloads", "tree item")], true),
            // Pages of settings, a file manager, and a button by that name.
            (vec![("Options", "dialog"), ("Fonts", "tree item")], false),
            (vec![("Files", "frame"), ("Downloads", "list item")], false),
            (vec![("Go", "dialog"), ("Downloads", "push button")], false),
            (vec![], false),
        ] {
            assert_eq!(picks_files(&read(&nodes), &folders), files, "{nodes:?}");
        }
    }

    #[test]
    fn a_point_is_taken_into_window_coordinates() {
        let window: Window = serde_json::from_value(serde_json::json!({
            "address": "0x1", "mapped": true, "hidden": false, "at": [1280, 40],
            "size": [1260, 1100], "workspace": { "id": 1, "name": "1" }, "floating": false,
            "monitor": 0, "class": "firefox", "title": "t", "initialClass": "firefox",
            "initialTitle": "t", "pid": 1, "xwayland": false, "fullscreen": 0,
            "focusHistoryID": 1,
        }))
        .unwrap();
        let at = |x, y| Point { x, y };
        assert_eq!(window_point(&window, at(1300, 60)), Some((20, 20)));
        assert_eq!(window_point(&window, at(1280, 40)), Some((0, 0)));
        assert_eq!(window_point(&window, at(2539, 1139)), Some((1259, 1099)));
        // Beside it, or on its far edge: another window's.
        assert_eq!(window_point(&window, at(1279, 60)), None);
        assert_eq!(window_point(&window, at(2540, 60)), None);
        assert_eq!(window_point(&window, at(1300, 1140)), None);
    }

    #[test]
    fn an_answer_is_checked_against_the_point() {
        let e = |x, y, width, height| Extents {
            x,
            y,
            width,
            height,
        };
        assert!(covers(Some(e(10, 10, 80, 30)), 50, 20));
        assert!(!covers(Some(e(10, 10, 80, 30)), 90, 20));
        assert!(!covers(Some(e(1290, 50, 80, 30)), 20, 20));
        // Nothing to go by.
        assert!(covers(None, 20, 20));
        assert!(covers(Some(e(0, 0, 0, 0)), 20, 20));
    }

    #[test]
    fn a_click_uses_the_nearest_control_up_from_the_point() {
        use skyarch_a11y::States as S;
        let no_actions = |_: &Info| None;
        let pick = |chain: Vec<Info>, actions: &dyn Fn(&Info) -> Option<String>| {
            nearest_usable(chain, actions).map(|i| i.name)
        };
        // GTK 4: the label in a button, then the button.
        let button = vec![
            info("label", "label", &[S::ENABLED]),
            info("button", "push button", &[S::ENABLED, S::FOCUSABLE]),
            info("box", "panel", &[S::ENABLED]),
        ];
        assert_eq!(pick(button, &no_actions).as_deref(), Some("button"));
        // Firefox's toolbar button: not focusable, but a button.
        let toolbar = vec![
            info("reload", "push button", &[S::ENABLED]),
            info("toolbar", "tool bar", &[S::ENABLED]),
        ];
        assert_eq!(pick(toolbar, &no_actions).as_deref(), Some("reload"));
        // A text field takes the click itself, though not focusable as read.
        let field = vec![info("entry", "entry", &[S::ENABLED, S::EDITABLE])];
        assert_eq!(pick(field, &no_actions).as_deref(), Some("entry"));
        // Text on a page: its paragraph and the page are focusable or there, but press nothing.
        let page = vec![
            info("text", "static", &[S::ENABLED]),
            info("p", "paragraph", &[S::ENABLED]),
            info("page", "document web", &[S::ENABLED, S::FOCUSABLE]),
        ];
        assert_eq!(pick(page.clone(), &no_actions), None);
        // The same text in a clickable element: Gecko gives it `clickAncestor`.
        let clickable = |i: &Info| (i.name == "text").then(|| "clickAncestor".to_owned());
        assert_eq!(pick(page, &clickable).as_deref(), Some("text"));
        // A label whose first action only copies is not used.
        let copies = |_: &Info| Some("clipboard.copy".to_owned());
        let label = vec![info("label", "label", &[S::ENABLED])];
        assert_eq!(pick(label, &copies), None);
        // An item whose first action only expands it (Qt) isn't used by that action.
        let toggles = |_: &Info| Some("Toggle".to_owned());
        let item = vec![info("item", "tree item", &[S::ENABLED])];
        assert_eq!(pick(item, &toggles), None);
        // A contenteditable page is used: it takes the text.
        let editor = vec![info("doc", "document web", &[S::ENABLED, S::EDITABLE])];
        assert_eq!(pick(editor, &no_actions).as_deref(), Some("doc"));
    }

    #[test]
    fn a_part_that_only_scrolls_gets_the_click_itself() {
        use skyarch_a11y::States as S;
        let pick = |action: &str, states: &[u32]| {
            let part = vec![info("part", "section", states)];
            nearest_usable(part, |_| Some(action.to_owned())).map(|i| i.name)
        };
        let on = [S::ENABLED, S::FOCUSABLE];
        assert_eq!(pick("doDefault", &on), None);
        // One that a click uses, and one that is typed in.
        assert_eq!(pick("click", &on).as_deref(), Some("part"));
        let typed = pick("doDefault", &[S::ENABLED, S::FOCUSABLE, S::EDITABLE]);
        assert_eq!(typed.as_deref(), Some("part"));
    }

    #[test]
    fn a_click_on_what_a_page_holds_doesnt_press_the_page() {
        use skyarch_a11y::States as S;
        // Firefox gives the frame around a page `click`, and a clickable section too.
        let clicks = |i: &Info| {
            ["internal frame", "section"]
                .contains(&i.role.as_str())
                .then(|| "click".to_owned())
        };
        let pick = |chain: Vec<Info>| nearest_usable(chain, clicks).map(|i| i.name);
        let around = || {
            vec![
                info("page", "document web", &[S::ENABLED, S::FOCUSABLE]),
                info("frame", "internal frame", &[S::ENABLED]),
            ]
        };
        let on = |what: Vec<Info>| what.into_iter().chain(around()).collect::<Vec<_>>();
        // Plain text, a canvas, and the empty page itself.
        assert_eq!(
            pick(on(vec![
                info("text", "static", &[S::ENABLED]),
                info("p", "paragraph", &[S::ENABLED]),
            ])),
            None
        );
        assert_eq!(
            pick(on(vec![info("canvas", "canvas", &[S::ENABLED])])),
            None
        );
        assert_eq!(pick(around()), None);
        // A canvas in a clickable section: the section would be told it was clicked itself.
        let section = info("section", "section", &[S::ENABLED]);
        assert_eq!(
            pick(on(vec![
                info("canvas", "canvas", &[S::ENABLED]),
                section.clone(),
            ])),
            None
        );
        // The section itself is what is at the point.
        assert_eq!(pick(on(vec![section])).as_deref(), Some("section"));
        // Text whose action presses its ancestor: a clickable section, but not the page.
        let text = info("text", "static", &[S::ENABLED]);
        let presses = |i: &Info| match i.role.as_str() {
            "static" => Some("clickAncestor".to_owned()),
            _ => clicks(i),
        };
        let pick_text = |chain: Vec<Info>| nearest_usable(chain, presses).map(|i| i.name);
        assert_eq!(pick_text(on(vec![text.clone()])), None);
        assert_eq!(
            pick_text(on(vec![text, info("section", "section", &[S::ENABLED])])).as_deref(),
            Some("text")
        );
        // A link around text is still used.
        let link = vec![
            info("text", "static", &[S::ENABLED]),
            info("link", "link", &[S::ENABLED, S::FOCUSABLE]),
        ];
        assert_eq!(pick(on(link)).as_deref(), Some("link"));
    }

    #[test]
    fn a_tree_being_filled_in_is_looked_at_again() {
        // Firefox after a page loads: nothing, a button without actions, the button.
        let looks = ["nothing", "no actions", "button"];
        let after = |waits: usize| {
            let (mut looked, mut waited) = (0, 0);
            let found = look_until_filled(
                || {
                    looked += 1;
                    let found = looks[(looked - 1).min(2)];
                    (found, found != "button")
                },
                || {
                    waited += 1;
                    waited <= waits
                },
            );
            (found, looked)
        };
        assert_eq!(after(8), ("button", 3));
        // Time is up: what was found last.
        assert_eq!(after(1), ("no actions", 2));
        // A tree that is there is looked at once.
        let mut looked = 0;
        let look = || {
            looked += 1;
            ("button", false)
        };
        assert_eq!(look_until_filled(look, || panic!("waited")), "button");
        assert_eq!(looked, 1);
    }

    #[test]
    fn actions_are_asked_only_where_needed() {
        use skyarch_a11y::States as S;
        let asked = std::cell::Cell::new(0);
        let chain = vec![
            info("label", "label", &[S::ENABLED]),
            info("button", "push button", &[S::ENABLED, S::FOCUSABLE]),
        ];
        let found = nearest_usable(chain, |_| {
            asked.set(asked.get() + 1);
            None
        });
        assert_eq!(found.map(|i| i.name).as_deref(), Some("button"));
        assert_eq!(asked.get(), 1, "only the label's actions are read");
    }

    #[test]
    fn a_field_of_one_line_is_told_apart_from_a_document() {
        let info = |role: &str, states: &[u32]| Info {
            node: Node::new(":1.1", "/org/a11y/atspi/accessible/1").unwrap(),
            role: role.into(),
            name: String::new(),
            states: States(states.iter().fold(0, |all, bit| all | 1 << bit)),
            extents: None,
            depth: 1,
        };
        let editable = States::EDITABLE;
        // Firefox's entry; Qt's "File name:"; GTK 4's search entry.
        assert!(one_line(&info("entry", &[editable, States::SINGLE_LINE])));
        assert!(one_line(&info("text", &[editable])));
        // Qt's and GTK 4's document; an editable section of a page; a label.
        assert!(!one_line(&info("text", &[editable, States::MULTI_LINE])));
        assert!(!one_line(&info("section", &[editable])));
        assert!(!one_line(&info("text", &[])));
    }

    #[test]
    fn what_stands_by_a_place_is_its_row_and_its_dialog() {
        let info = |role: &str, name: &str, [x, y, width, height]: [i32; 4], depth| Info {
            node: Node::new(":1.1", "/org/a11y/atspi/accessible/1").unwrap(),
            role: role.into(),
            name: name.into(),
            states: States(0),
            extents: Some(Extents {
                x,
                y,
                width,
                height,
            }),
            depth,
        };
        let by_it = |walked: &[Info], y, strict| -> Vec<String> {
            let at = Point { x: 700, y };
            by(walked, at, strict)
                .iter()
                .map(|i| i.name.clone())
                .collect()
        };
        let names = |walked: &[Info], y| by_it(walked, y, false);
        // A list of files, each with its button.
        let mut list = vec![
            info("frame", "Files", [0, 0, 800, 600], 0),
            info("list", "Documents", [0, 40, 800, 520], 1),
            info("label", "notes.txt", [10, 100, 200, 30], 2),
            info("button", "Delete", [680, 100, 60, 30], 2),
            info("label", "taxes.pdf", [10, 200, 200, 30], 2),
            info("button", "Delete", [680, 200, 60, 30], 2),
        ];
        assert_eq!(names(&list, 115), ["notes.txt", "Delete"]);
        assert_eq!(names(&list, 215), ["taxes.pdf", "Delete"]);
        // What is typed in a field is not told.
        list[2].states = States(1 << States::EDITABLE);
        assert_eq!(names(&list, 115), ["Delete"]);
        // A dialog's question counts however far above its button it is.
        let dialog = [
            info("frame", "Files", [0, 0, 800, 600], 0),
            info("label", "12 items", [10, 560, 90, 20], 1),
            info("dialog", "", [200, 100, 560, 400], 1),
            info("label", "Delete 3 files for good?", [220, 120, 400, 30], 2),
            info("button", "Delete", [660, 440, 80, 40], 2),
            info("label", "Elsewhere", [10, 100, 90, 20], 1),
        ];
        assert_eq!(names(&dialog, 460), ["Delete 3 files for good?", "Delete"]);
        // A mailbox with its unread count beside the list: another pane, that changes on its own.
        // The row is what holds the subject with the button, however far apart they are.
        let mail = [
            info("frame", "Mail", [0, 0, 800, 600], 0),
            info("panel", "", [0, 0, 150, 600], 1),
            info("label", "Inbox (4)", [10, 105, 100, 20], 2),
            info("list", "Messages", [160, 0, 640, 600], 1),
            info("list item", "", [160, 90, 640, 60], 2),
            info("label", "Invoice", [170, 95, 90, 20], 3),
            info("panel", "", [660, 95, 130, 40], 3),
            info("button", "Reply", [670, 100, 50, 30], 4),
            info("label", "Reply", [675, 105, 40, 20], 5),
            info("button", "Archive", [730, 100, 50, 30], 4),
            info("list item", "", [160, 150, 640, 60], 2),
            info("label", "Lunch?", [170, 130, 90, 20], 3),
        ];
        let row = ["", "Invoice", "", "Reply", "Reply", "Archive"];
        assert_eq!(names(&mail, 115), row);
        // Where a key press is needed, all that is as high up in the window counts too.
        let strict = by_it(&mail, 115, true);
        assert!(strict.contains(&"Inbox (4)".into()) && strict.contains(&"Lunch?".into()));
    }

    #[test]
    fn a_button_that_the_tree_has_as_text_is_known_by_its_words() {
        const EDITABLE: &[u32] = &[States::EDITABLE];
        let mut place = window("Shop", [800, 600], 0);
        place.at = [50, 20];
        let walked: Vec<Info> = [
            (0, "document web", "Shop", [0, 0, 800, 600], &[][..]),
            (1, "static", "Delete account", [100, 100, 120, 30], &[]),
            (
                1,
                "paragraph",
                "How to delete an old account of yours",
                [100, 200, 300, 30],
                &[],
            ),
            (1, "section", "Pay", [0, 300, 800, 300], &[]),
            (1, "entry", "delete me", [100, 140, 120, 30], EDITABLE),
        ]
        .into_iter()
        .map(placed)
        .collect();
        let at = |x, y, margin| labels_at(&walked, &place, Point { x, y }, margin);
        assert_eq!(at(160, 130, 0), ["Delete account"]);
        // As far off as the agent's aim may be.
        assert!(at(145, 130, 0).is_empty());
        assert_eq!(at(145, 130, 10), ["Delete account"]);
        // A sentence, a part of the page and what somebody typed are no buttons.
        assert!(at(200, 230, 0).is_empty());
        assert!(at(200, 400, 0).is_empty());
        assert!(at(200, 175, 0).is_empty());
    }

    #[test]
    fn a_yes_belongs_to_the_innermost_dialog_around_it() {
        let walked: Vec<Info> = [
            (0, "frame", "Files", [0, 0, 800, 600], &[][..]),
            (1, "label", "Delete", [10, 10, 80, 20], &[]),
            (1, "dialog", "", [200, 100, 400, 300], &[]),
            (2, "label", "Sort by name?", [220, 120, 300, 30], &[]),
            (2, "button", "OK", [500, 340, 80, 40], &[]),
            (1, "label", "12 items", [10, 560, 90, 20], &[]),
        ]
        .into_iter()
        .map(placed)
        .collect();
        assert_eq!(dialog_at(&walked, Point { x: 540, y: 360 }), Some(3..5));
        assert_eq!(dialog_at(&walked, Point { x: 20, y: 15 }), None);
    }

    /// A node of a window as it is read: its depth, role, name, place and states.
    type Placed<'a> = (usize, &'a str, &'a str, [i32; 4], &'a [u32]);

    fn placed(node: Placed) -> Info {
        let (depth, role, name, [x, y, width, height], states) = node;
        let path: String = format!("{role}{name}{x}{y}")
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect();
        Info {
            role: role.into(),
            name: name.into(),
            depth,
            extents: Some(Extents {
                x,
                y,
                width,
                height,
            }),
            ..info(&path, role, states)
        }
    }

    /// skyarch's Settings, on the page Appearance: a sidebar of tabs of which only the one shown takes the
    /// focus, and the pages that were never shown with what was in GTK's memory for a size.
    fn settings() -> Vec<Info> {
        use skyarch_a11y::States as S;
        const SHOWN: u32 = S::SHOWING;
        let page = [212, 47, 700, 600];
        [
            (0, "frame", "Settings", [0, 0, 912, 647], &[SHOWN][..]),
            (1, "generic", "", [0, 46, 212, 601], &[SHOWN, S::FOCUSABLE]),
            (2, "tab list", "Settings", [0, 46, 200, 500], &[SHOWN]),
            (3, "tab", "Network", [0, 46, 180, 34], &[SHOWN]),
            (3, "tab", "Bluetooth", [0, 82, 180, 34], &[SHOWN]),
            (3, "tab", "Display", [0, 118, 180, 34], &[SHOWN]),
            (
                3,
                "tab",
                "Appearance",
                [0, 154, 180, 34],
                &[SHOWN, S::SELECTED, S::FOCUSABLE],
            ),
            (1, "group", "", page, &[SHOWN]),
            (2, "tab panel", "Network", page, &[SHOWN]),
            (3, "generic", "", page, &[SHOWN, S::FOCUSABLE]),
            (
                4,
                "switch",
                "Wi-Fi",
                [600, 90, 36, 20],
                &[SHOWN, S::FOCUSABLE],
            ),
            (
                2,
                "tab panel",
                "Bluetooth",
                [0, 0, 2058970448, 32728],
                &[SHOWN],
            ),
            (3, "button", "Pair", [0, 0, 90, 30], &[SHOWN, S::FOCUSABLE]),
            (2, "tab panel", "Display", [0, 0, 60, 40], &[SHOWN]),
            (3, "button", "Apply", [0, 0, 90, 30], &[SHOWN, S::FOCUSABLE]),
            (2, "tab panel", "Appearance", page, &[SHOWN]),
            (3, "generic", "", page, &[SHOWN, S::FOCUSABLE]),
            (4, "label", "Less motion", [240, 90, 90, 20], &[SHOWN]),
            (
                4,
                "switch",
                "Less motion",
                [600, 90, 36, 20],
                &[SHOWN, S::FOCUSABLE],
            ),
        ]
        .map(placed)
        .to_vec()
    }

    fn listed(walked: &[Info], action: Option<&str>) -> Vec<String> {
        let acts = |i| acts_as_a_whole(walked, i, || action.map(str::to_owned));
        let list = (0..walked.len()).filter(|&i| clickable(&walked[i]) || acts(i));
        list.map(|i| format!("{} {}", walked[i].role, walked[i].name))
            .collect()
    }

    #[test]
    fn a_window_with_tabs_lists_them_all_and_nothing_of_the_pages_behind() {
        let mut walked = settings();
        leave_out_hidden(&mut walked);
        let shown = [
            "tab Network",
            "tab Bluetooth",
            "tab Display",
            "tab Appearance",
            "switch Less motion",
        ];
        assert_eq!(listed(&walked, None), shown);
        // Nothing else is gone: the boxes hold controls, so an action of theirs makes them none.
        assert_eq!(walked.len(), 12);
        assert_eq!(listed(&walked, Some("click")), shown);
    }

    #[test]
    fn a_page_is_left_out_only_when_another_is_known_to_be_shown() {
        use skyarch_a11y::States as S;
        let left = |walked: &[Info]| {
            let mut walked = walked.to_vec();
            leave_out_hidden(&mut walked);
            let pages = walked.iter().filter(|n| n.role == PAGE);
            pages.map(|n| n.name.clone()).collect::<Vec<_>>()
        };
        let both = ["Network", "Appearance"];
        assert_eq!(left(&settings()), ["Appearance"]);
        // No tab, or two of them, are selected.
        let select = |names: &[&str]| {
            let mut walked = settings();
            for tab in walked.iter_mut().filter(|n| n.role == TAB) {
                let on = u64::from(names.contains(&tab.name.as_str()));
                tab.states = States(1 << S::SHOWING | on << S::SELECTED);
            }
            walked
        };
        assert_eq!(left(&select(&[])), both);
        assert_eq!(left(&select(&["Network", "Display"])), both);
        assert_eq!(left(&select(&["Network"])), ["Network"]);
        // The tab that is selected has no page here, or a page has no tab: they are another stack's.
        assert_eq!(left(&select(&["Display"])), both);
        let mut other = settings();
        other.retain(|n| n.role != TAB || n.name != "Network");
        assert_eq!(left(&other), both);
        // Two stacks with pages of the same names, each with its own row of tabs or both with one: which
        // belongs to which isn't told.
        let page = [212, 47, 700, 600];
        let row = |first: &[u32], second: &[u32]| {
            [
                (1, "tab list", "", [0, 46, 200, 500], &[][..]),
                (2, "tab", "Day", [0, 46, 180, 34], first),
                (2, "tab", "Night", [0, 82, 180, 34], second),
            ]
            .map(placed)
        };
        let stack = [
            (1, "group", "", page, &[][..]),
            (2, "tab panel", "Day", page, &[]),
            (2, "tab panel", "Night", page, &[]),
        ]
        .map(placed);
        let (day, night) = (row(&[S::SELECTED], &[]), row(&[], &[S::SELECTED]));
        let frame = [placed((0, "frame", "", [0, 0, 912, 647], &[]))];
        assert_eq!(left(&[&frame[..], &night, &stack].concat()), ["Night"]);
        let two = ["Day", "Night", "Day", "Night"];
        let each = [&frame[..], &day, &stack, &night, &stack].concat();
        assert_eq!(left(&each), two);
        assert_eq!(left(&[&frame[..], &day, &stack, &stack].concat()), two);
        // A stack at the window's corner has its pages there.
        let corner = [0, 0, 800, 600];
        let mut walked = [
            (0, "frame", "Notes", corner, &[S::SHOWING][..]),
            (1, "group", "", corner, &[S::SHOWING]),
            (2, "tab panel", "All", corner, &[S::SHOWING]),
            (3, "button", "New", [8, 8, 60, 30], &[S::SHOWING]),
        ]
        .map(placed)
        .to_vec();
        leave_out_hidden(&mut walked);
        assert_eq!(walked.len(), 4);
    }

    #[test]
    fn a_box_without_a_name_is_a_control_only_when_it_acts_as_one() {
        use skyarch_a11y::States as S;
        let at = [10, 10, 200, 40];
        let boxed = |name, inside: &'static str| {
            [
                (0, "generic", name, at, &[S::FOCUSABLE][..]),
                (1, inside, "Open", at, &[]),
            ]
            .map(placed)
        };
        assert!(listed(&boxed("", "label"), None).is_empty());
        assert!(listed(&boxed("", "label"), Some("menu.popup")).is_empty());
        assert_eq!(listed(&boxed("", "label"), Some("click")), ["generic "]);
        assert_eq!(listed(&boxed("", "button"), Some("click")), ["button Open"]);
        assert_eq!(listed(&boxed("Map", "label"), None), ["generic Map"]);
        // Tabs are listed by their role, whatever they say of the focus: Qt's and GTK 3's too.
        for role in ["tab", "page tab"] {
            assert!(clickable(&placed((3, role, "Files", at, &[]))));
        }
        // What only stands around them isn't.
        for role in ["tab list", "tab panel", "page tab list", "label", "image"] {
            assert!(!clickable(&placed((3, role, "Files", at, &[]))));
        }
    }

    /// The window whose nodes are these, with the controls in it, its places as rough as GTK 4's.
    fn roughly(nodes: &[Placed]) -> Controls {
        let usable = [States::ENABLED, States::SENSITIVE];
        let walked: Vec<Info> = nodes
            .iter()
            .map(|&(depth, role, name, rect, states)| {
                placed((depth, role, name, rect, &[&usable, states].concat()))
            })
            .collect();
        let list = walked.iter().filter(|info| clickable(info)).map(|info| {
            let e = info.extents.unwrap();
            Control {
                rough: true,
                ..Control::of(info, [e.x, e.y, e.width, e.height])
            }
        });
        Controls {
            list: list.collect(),
            text: Vec::new(),
            more_text: false,
            nodes: walked.len(),
            took: Duration::ZERO,
            to_type: None,
            truncated: false,
            walked,
        }
    }

    /// What may be pressed in place of the control `name`, by a click with the pointer.
    fn instead(read: &Controls, name: &str) -> Option<String> {
        let control = read.list.iter().find(|c| c.name == name).unwrap();
        may_press(read, control, |_, _| false).map(|c| format!("{} {}", c.role, c.name))
    }

    #[test]
    fn a_click_with_the_pointer_isnt_made_where_another_control_may_be() {
        // As Settings tells them, 33 pixels left and 30 up of where they are drawn.
        const FIELD: Placed = (
            2,
            "text box",
            "Name",
            [1500, 812, 162, 34],
            &[States::EDITABLE],
        );
        let beside = |role: &str, rect: [i32; 4], states: &[u32]| {
            let states = [&[States::FOCUSABLE], states].concat();
            instead(&roughly(&[FIELD, (2, role, "Dock", rect, &states)]), "Name")
        };
        // Drawn some way down, the one above is where the field is told to be.
        let above = [1570, 782, 36, 20];
        assert_eq!(beside("switch", above, &[]).unwrap(), "switch Dock");
        // Too far above, below, and beside it.
        for rect in [
            [1570, 740, 36, 20],
            [1570, 850, 36, 20],
            [1680, 812, 36, 34],
            [1400, 812, 80, 34],
        ] {
            assert_eq!(beside("switch", rect, &[]), None, "{rect:?}");
        }
        // Another field takes a click without harm.
        assert_eq!(beside("text box", above, &[States::EDITABLE]), None);
        // By their places the button lies in the field, or the field in it, though neither is in the other: they
        // may be drawn apart. A part of the field, and what holds it, are where it is.
        for rect in [[1590, 816, 24, 24], [1400, 800, 300, 60]] {
            assert!(beside("button", rect, &[]).is_some(), "{rect:?}");
        }
        let part = (
            3,
            "button",
            "Clear",
            [1590, 816, 24, 24],
            &[States::FOCUSABLE][..],
        );
        assert_eq!(instead(&roughly(&[FIELD, part]), "Name"), None);
        let holder = (
            1,
            "button",
            "Row",
            [1400, 800, 300, 60],
            &[States::FOCUSABLE][..],
        );
        assert_eq!(instead(&roughly(&[holder, FIELD]), "Name"), None);
        // Where places are exact nothing else is there.
        let mut exact = roughly(&[FIELD, (2, "switch", "Dock", above, &[])]);
        exact.list.iter_mut().for_each(|c| c.rough = false);
        assert_eq!(instead(&exact, "Name"), None);
    }

    #[test]
    fn a_window_with_things_deep_in_it_is_read_whole_where_places_are_rough() {
        let window: Window = serde_json::from_value(serde_json::json!({
            "address": "0x1", "mapped": true, "hidden": false, "at": [0, 0], "size": [800, 600],
            "workspace": { "id": 1, "name": "1" }, "floating": false, "monitor": 0,
            "class": "org.gnome.Calendar", "title": "Calendar", "initialClass": "",
            "initialTitle": "", "pid": 5, "xwayland": false, "fullscreen": 0, "focusHistoryID": 0,
        }))
        .unwrap();
        // Boxes in each other, and a label in the innermost.
        let node = |depth: usize| {
            let path = format!("/org/a11y/atspi/accessible/{depth}");
            Node::new(":1.1", &path).unwrap()
        };
        let read = |deepest: usize, exact: bool| {
            skyarch_a11y::walk(
                &node(0),
                limits(&window, exact, 1),
                |node, depth| {
                    let role = if depth == deepest { "label" } else { "generic" };
                    Ok(Info {
                        node: node.clone(),
                        ..placed((depth, role, "", [0, 0, 800, 600], &[States::SHOWING]))
                    })
                },
                |at| {
                    let next = (1..=deepest).find(|&depth| *at == node(depth - 1));
                    Ok(next.map(node).into_iter().collect())
                },
            )
        };
        let deep = read(60, false);
        assert!(!deep.truncated);
        assert_eq!(deep.nodes.last().unwrap().role, "label");
        // Elsewhere it is cut short as before, and so is what lies deeper still.
        assert!(read(60, true).truncated && !read(39, true).truncated);
        assert!(read(120, false).truncated);
        let (once, patient) = (limits(&window, false, 1), limits(&window, false, PATIENT));
        assert!(patient.nodes > once.nodes && patient.time > once.time);
    }

    #[test]
    fn what_didnt_answer_is_read_again_in_the_time_that_is_left() {
        let limits = Limits {
            time: Duration::from_millis(1500),
            ..Limits::default()
        };
        // Each reading: how long it took, whether it was cut short, and how much didn't answer.
        let read = |readings: &[(u64, bool, usize)]| {
            let given = std::cell::RefCell::new(Vec::new());
            let walk = read_through(limits, |limits| {
                let mut given = given.borrow_mut();
                let (took, truncated, unread) = readings[given.len()];
                given.push(limits.time.as_millis());
                Walk {
                    nodes: Vec::new(),
                    calls: given.len(),
                    took: Duration::from_millis(took),
                    truncated,
                    unread,
                }
            });
            // Which of them counts, and whether as cut short.
            (given.into_inner(), walk.calls, walk.truncated)
        };
        assert_eq!(read(&[(200, false, 0)]), (vec![1500], 1, false));
        assert_eq!(read(&[(1500, true, 2)]), (vec![1500], 1, true));
        let twice = vec![1500, 1300];
        assert_eq!(
            read(&[(200, false, 1), (200, false, 0)]),
            (twice.clone(), 2, false)
        );
        assert_eq!(
            read(&[(200, false, 1), (200, false, 1)]),
            (twice.clone(), 2, true)
        );
        // The first has more than one that ran out of time.
        assert_eq!(read(&[(200, false, 1), (1300, true, 0)]), (twice, 1, true));
        assert_eq!(
            read(&[(1600, false, 1), (0, true, 0)]),
            (vec![1500, 0], 1, true)
        );
    }

    #[test]
    fn the_fields_of_a_form_made_of_rows_can_be_clicked() {
        const TAKES: &[u32] = &[States::FOCUSABLE];
        const TEXT: &[u32] = &[States::FOCUSABLE, States::EDITABLE];
        // An event, as libadwaita has it: rows that take the focus, some with a field in them.
        let form = roughly(&[
            (0, "frame", "Event", [0, 0, 480, 400], &[]),
            (1, "list", "", [12, 50, 440, 260], &[]),
            (2, "list item", "Row of the title", [0, 0, 440, 50], TAKES),
            (3, "text box", "Title", [12, 8, 400, 34], TEXT),
            (2, "list item", "Row of the place", [0, 50, 440, 50], TAKES),
            (3, "text box", "Location", [12, 58, 400, 34], TEXT),
            (2, "list item", "Calendar", [0, 100, 440, 50], TAKES),
            (3, "label", "Personal", [12, 108, 400, 34], &[]),
            (2, "list item", "Row of notes", [0, 150, 440, 50], TAKES),
            (3, "text box", "Notes", [12, 158, 400, 34], TEXT),
            (2, "list item", "All day", [0, 200, 440, 50], TAKES),
            (3, "switch", "Lasts all day", [390, 215, 36, 20], TAKES),
            (2, "list item", "Row of guests", [0, 250, 440, 50], TAKES),
            (3, "text box", "Guests", [12, 258, 400, 34], TEXT),
        ]);
        for field in ["Title", "Location", "Notes"] {
            assert_eq!(instead(&form, field), None, "{field}");
        }
        // A click anywhere on a row with a switch may turn that.
        assert_eq!(instead(&form, "Guests").unwrap(), "list item All day");
        // A row that does something itself, which is asked only of one without a control.
        let notes = form.list.iter().find(|c| c.name == "Notes").unwrap();
        let personal = |_: &Control, all: &[Info]| all.iter().any(|info| info.name == "Personal");
        let found = may_press(&form, notes, personal).unwrap();
        assert_eq!(found.name, "Calendar");
    }

    #[test]
    fn a_click_that_nothing_is_told_of_may_have_landed_beside_the_field() {
        let node = |id: u32| {
            let path = format!("/org/a11y/atspi/accessible/{id}");
            Node::new(":1.1", &path).unwrap()
        };
        let field = |id, focused: bool| Info {
            node: node(id),
            role: "text box".into(),
            name: format!("Field {id}"),
            states: States(1 << States::EDITABLE | u64::from(focused) << States::FOCUSED),
            extents: None,
            depth: 1,
        };
        let window = |focused: u32| {
            Some(Walk {
                nodes: vec![field(1, focused == 1), field(2, focused == 2)],
                calls: 0,
                took: Duration::ZERO,
                truncated: false,
                unread: 0,
            })
        };
        // The click is for the second field; `focused` has the focus after it.
        let after = |took: Option<Info>, has_keyboard: bool, focused: u32| {
            let landed = landed(
                took,
                has_keyboard,
                |at| *at == node(2),
                || Some(field(2, focused == 2)),
                || window(focused),
            );
            match landed {
                Landed::InField => "in the field".to_owned(),
                Landed::Beside(info) => info.name,
                Landed::Unknown => "unknown".to_owned(),
            }
        };
        assert_eq!(after(Some(field(1, true)), true, 1), "Field 1");
        assert_eq!(after(Some(field(2, true)), true, 2), "in the field");
        // It had the focus before, so nothing was told: the field's own state decides, or the other's.
        assert_eq!(after(None, true, 2), "in the field");
        assert_eq!(after(None, true, 1), "Field 1");
        assert_eq!(after(None, true, 0), "unknown");
        // Another window than the active one may say what was so before.
        for focused in 0..=2 {
            assert_eq!(after(None, false, focused), "unknown");
        }
    }

    #[test]
    fn a_page_or_a_window_is_no_control() {
        let info = |role: &str, states: &[u32]| Info {
            node: Node::new(":1.1", "/org/a11y/atspi/accessible/1").unwrap(),
            role: role.into(),
            name: "Recipes".into(),
            states: States(states.iter().fold(0, |all, bit| all | 1 << bit)),
            extents: None,
            depth: 1,
        };
        assert!(!clickable(&info("document web", &[States::FOCUSABLE])));
        assert!(!clickable(&info("frame", &[States::FOCUSABLE])));
        assert!(clickable(&info(
            "document web",
            &[States::FOCUSABLE, States::EDITABLE]
        )));
        assert!(clickable(&info("list item", &[States::FOCUSABLE])));
        assert!(clickable(&info("link", &[])));
    }

    #[test]
    fn an_items_toggle_is_not_a_click_on_it() {
        assert!(!activates_as("tree item", "Toggle"));
        assert!(!activates_as("list item", "toggle"));
        assert!(activates_as("tree item", "Press"));
        assert!(activates_as("check box", "Toggle"));
        assert!(activates_as("toggle button", "toggle"));
    }

    #[test]
    fn only_actions_that_activate_are_taken() {
        for name in [
            "click",
            "Press",
            "Show Menu",
            "doDefault",
            "clickAncestor",
            "jump",
        ] {
            assert!(activates(name), "{name}");
        }
        for name in [
            "buffer.delete-line",
            "clipboard.copy",
            "showContextMenu",
            "Set Focus",
            "",
        ] {
            assert!(!activates(name), "{name}");
        }
    }
}
