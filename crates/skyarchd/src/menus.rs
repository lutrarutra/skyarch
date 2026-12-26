//! Menus and other popups of applications, opened or not.
//!
//! Most toolkits open a menu with a grab (`xdg_popup.grab`): Hyprland then gives it the keyboard and
//! the pointer, whoever has them. The agent opens menus over the accessibility bus in windows that
//! aren't in front, so what the person types would go into such a menu. The Hyprland that skyarch
//! brings grants a grab only where the window has the keyboard already, and says so
//! ([`skyarch_hypr::Version::popup_grabs_need_focus`]). On any other one the agent opens nothing that
//! grabs in a window behind: it reads the menu's items from the accessibility tree and uses them there
//! ([`items`], Qt and GTK 3 have them without the menu open), or is told that the window has to be in
//! front.
//!
//! An item is known by its node and by the entries that lead to it ([`Place`]). That is how it is found
//! again after the person was asked about it, as the menu is shut meanwhile: the same item in the same
//! menus, never another one of that name.
//!
//! Which menus the agent opened is noted here ([`Menus`]). Whether one is open is asked of its entry
//! ([`is_open`]). A Qt application also says itself which menu it shows, one without an entry too, and
//! `popups.rs` knows whose that is.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use skyarch_a11y::{A11y, Extents, Info, Limits, Node, States};
use skyarch_hypr::{Address, Instance, Window};
use skyarch_wayland::{KeyCombo, Modifiers};

use crate::controls::{self, Control, MAX_ANCESTORS};

/// What is asked of an accessibility tree here.
pub trait Tree {
    fn info(&self, node: &Node) -> Option<Info>;
    fn children(&self, node: &Node) -> Vec<Node>;
    /// The same, `None` where it doesn't answer.
    fn children_told(&self, node: &Node) -> Option<Vec<Node>> {
        Some(self.children(node))
    }
    fn parent(&self, node: &Node) -> Option<Node>;
    /// The names of its actions.
    fn actions(&self, node: &Node) -> Vec<String>;
    fn toolkit(&self, node: &Node) -> Option<String>;
    fn toolkit_version(&self, node: &Node) -> Option<String>;
}

impl Tree for A11y {
    fn info(&self, node: &Node) -> Option<Info> {
        A11y::info(self, node, 0).ok()
    }

    fn children(&self, node: &Node) -> Vec<Node> {
        A11y::children(self, node).unwrap_or_default()
    }

    fn children_told(&self, node: &Node) -> Option<Vec<Node>> {
        A11y::children(self, node).ok()
    }

    fn parent(&self, node: &Node) -> Option<Node> {
        A11y::parent(self, node).ok().flatten()
    }

    fn actions(&self, node: &Node) -> Vec<String> {
        let actions = A11y::actions(self, node).unwrap_or_default();
        actions.into_iter().map(|a| a.name).collect()
    }

    fn toolkit(&self, node: &Node) -> Option<String> {
        A11y::toolkit(self, node)
    }

    fn toolkit_version(&self, node: &Node) -> Option<String> {
        A11y::toolkit_version(self, node)
    }
}

/// A tree that is asked for each thing once.
struct Once<'a, T> {
    tree: &'a T,
    infos: Known<Option<Info>>,
    children: Known<Vec<Node>>,
    parents: Known<Option<Node>>,
    actions: Known<Vec<String>>,
    toolkits: Known<Option<String>>,
}

type Known<V> = RefCell<HashMap<Node, V>>;

impl<'a, T: Tree> Once<'a, T> {
    fn new(tree: &'a T) -> Once<'a, T> {
        Once {
            tree,
            infos: RefCell::default(),
            children: RefCell::default(),
            parents: RefCell::default(),
            actions: RefCell::default(),
            toolkits: RefCell::default(),
        }
    }
}

fn once<V: Clone>(known: &Known<V>, node: &Node, ask: impl FnOnce() -> V) -> V {
    if let Some(value) = known.borrow().get(node) {
        return value.clone();
    }
    let value = ask();
    known.borrow_mut().insert(node.clone(), value.clone());
    value
}

impl<T: Tree> Tree for Once<'_, T> {
    fn info(&self, node: &Node) -> Option<Info> {
        once(&self.infos, node, || self.tree.info(node))
    }

    fn children(&self, node: &Node) -> Vec<Node> {
        once(&self.children, node, || self.tree.children(node))
    }

    fn parent(&self, node: &Node) -> Option<Node> {
        once(&self.parents, node, || self.tree.parent(node))
    }

    fn actions(&self, node: &Node) -> Vec<String> {
        once(&self.actions, node, || self.tree.actions(node))
    }

    fn toolkit(&self, node: &Node) -> Option<String> {
        once(&self.toolkits, node, || self.tree.toolkit(node))
    }

    fn toolkit_version(&self, node: &Node) -> Option<String> {
        self.tree.toolkit_version(node)
    }
}

/// Roles of a menu's items. GTK 3 calls one that opens a menu itself a `menu`.
pub const ITEMS: [&str; 4] = ["menu item", "check menu item", "radio menu item", "menu"];
/// Roles of what holds a menu's items.
const POPUP: &str = "popup menu";
/// Roles above a control that is in no menu: those of windows, which GTK 4 has under their application.
const NO_MENU: [&str; 7] = [
    "menu bar",
    "frame",
    "window",
    "dialog",
    "alert",
    "alert dialog",
    "application",
];
/// Role of what GTK 4 has a menu's pages in: the menu itself and those that open in its place, of which it
/// shows one. The bus has it by GTK's own name for the role, not AT-SPI's.
const PAGES: &str = "group";
/// Roles of the list that a combo box opens.
const LISTS: [&str; 7] = [
    "menu",
    "window",
    "list",
    "list box",
    "tree",
    "tree table",
    "table",
];
/// The toolkit whose buttons are `checked` for themselves, whatever their menu.
const QT: &str = "Qt";
/// Qt's action that opens a menu or a list, and closes it when it is open.
const SHOW_MENU: &str = "show menu";
/// Toolkits whose popups don't grab: Gecko's never do on Wayland, and Chromium's only when it is started
/// with a switch for it.
const NO_GRAB: [&str; 2] = ["Gecko", "Chromium"];

/// The most menus in each other.
const DEEPEST: usize = 8;
/// The most items read of a menu.
const MOST: usize = 200;
/// How long a menu may take to open or to close.
const SOON: Duration = Duration::from_millis(500);
const OPENS_WITHIN: Duration = Duration::from_secs(1);

/// What opens a menu: an entry of a menu bar, an item with a menu of its own, a button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub node: Node,
    pub role: String,
    pub name: String,
}

impl Entry {
    pub fn of(control: &Control) -> Entry {
        Entry {
            node: control.node.clone(),
            role: control.role.clone(),
            name: control.name.clone(),
        }
    }

    fn is(&self, tree: &impl Tree, info: &Info) -> bool {
        self.role == info.role
            && !info.states.has(States::DEFUNCT)
            && (self.name == info.name || self.name == own_name(tree, info))
    }
}

/// How an item of a menu is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Used {
    /// Where it is: its menu is open.
    Open,
    /// With its menu shut.
    Shut,
    /// Its menu is shut, and can't be read or used so: it is opened again for that.
    Reopened,
}

/// Where an item is: the entries that lead to it, the one the window shows first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub entries: Vec<Entry>,
    pub used: Used,
    /// Which one of its name and role it is in the menu, from 1, where there are several.
    nth: Option<usize>,
}

impl Place {
    fn new(entries: Vec<Entry>, used: Used) -> Place {
        Place {
            entries,
            used,
            nth: None,
        }
    }

    /// For the end of the item's description: ` in the menu "File" > "Export"`.
    pub fn told(&self) -> String {
        let names = self.entries.iter().map(|entry| match entry.name.trim() {
            "" => entry.role.clone(),
            name => format!("{name:?}"),
        });
        let names: Vec<String> = names.collect();
        let nth = self.nth.map(|n| format!(", number {n} of that name"));
        format!(
            " in the menu {}{}",
            names.join(" > "),
            nth.unwrap_or_default()
        )
    }
}

/// The name of the entry `info` as it is while its menu is shut: GTK 4 names a menu button after all that is
/// in it, its open menu too, which has the button's name itself.
fn own_name(tree: &impl Tree, info: &Info) -> String {
    if info.role.contains("button") {
        let below = tree.children(&info.node);
        let menus = below.iter().filter_map(|child| tree.info(child));
        let mut names = menus.filter(|i| i.role == "menu").map(|i| i.name);
        if let Some(name) = names.find(|name| info.name == format!("{name} {name}")) {
            return name;
        }
    }
    info.name.clone()
}

/// Whether using `control` opens a menu, a list or another popup, as far as its application tells.
pub fn opens(tree: &impl Tree, control: &Control) -> bool {
    !control.editable && opens_popup(tree, &control.node, &control.role)
}

fn opens_popup(tree: &impl Tree, node: &Node, role: &str) -> bool {
    if matches!(role, "menu" | "combo box" | "push button menu") {
        return true;
    }
    let says = |node: &Node| {
        tree.info(node)
            .is_some_and(|info| info.states.has(States::HAS_POPUP))
    };
    if says(node)
        || tree
            .actions(node)
            .iter()
            .any(|a| a.eq_ignore_ascii_case(SHOW_MENU))
    {
        return true;
    }
    // GTK 4 says it of the toggle button in its menu button; GTK 3 has the menu itself in there.
    let menu = |node: &Node| {
        tree.info(node)
            .is_some_and(|info| ITEMS.contains(&info.role.as_str()))
    };
    role.contains("button")
        && tree
            .children(node)
            .iter()
            .any(|child| says(child) || menu(child))
}

/// Whether using `control`, or an unknown one, may open a menu that nothing tells of before: GTK 3 says it of
/// no button, and has only some of the menus under theirs.
pub fn may_open_unsaid(control: Option<&Control>) -> bool {
    control.is_none_or(|control| {
        let role = control.role.as_str();
        role.contains("button") && !role.contains("check") && !role.contains("radio")
    })
}

/// The version of GTK that the application `node` is of is made with: 3 calls itself `gtk`, and 4 `GTK`.
fn gtk(tree: &impl Tree, node: &Node) -> Option<u32> {
    let toolkit = tree.toolkit(node)?;
    if !toolkit.eq_ignore_ascii_case("GTK") {
        return None;
    }
    tree.toolkit_version(node)?.split('.').next()?.parse().ok()
}

/// Whether the application `node` is of tells what has the focus in a window that isn't the active one only
/// while the keyboard is on it, as GTK 4 does.
pub fn tells_with_keyboard(tree: &impl Tree, node: &Node) -> bool {
    gtk(tree, node).is_some_and(|gtk| gtk == 4)
}

/// Whether the application `node` is of tells that too when the keyboard is put on such a window, but takes the
/// focus through the tree and often is sure without: GTK 3, which tells once each time, as GTK 4 does. Qt makes a
/// window its active one only when the keyboard has left again (`QWaylandDisplay::handleWaylandSync`), and tells
/// nothing.
pub fn tells_if_asked(tree: &impl Tree, node: &Node) -> bool {
    gtk(tree, node).is_some_and(|gtk| gtk == 3)
}

/// Whether the application `node` is of tells exactly where its controls are. GTK 4 doesn't: it adds up where
/// each thing is in what holds it, but counts that from inside the holder's border and padding, which it leaves
/// out (`gtk_widget_accessible_get_bounds`), and where the page of a stack is it counts twice. How much that
/// is the tree doesn't tell, and it is another sum for each control. One that doesn't say what it is made with
/// may be so.
pub fn exact_places(tree: &impl Tree, node: &Node) -> bool {
    tree.toolkit(node).is_some_and(|toolkit| {
        !toolkit.eq_ignore_ascii_case("GTK") || gtk(tree, node).is_some_and(|gtk| gtk < 4)
    })
}

/// Whether the popups of the application `node` is of take the keyboard. One that doesn't say what it is
/// made with may.
pub fn grabs(tree: &impl Tree, node: &Node) -> bool {
    tree.toolkit(node)
        .is_none_or(|toolkit| !NO_GRAB.contains(&toolkit.as_str()))
}

/// The same of the application that `window` is of; `None` when it has no accessibility tree.
pub fn grabs_in(bus: &A11y, window: &Window) -> Option<bool> {
    Some(grabs(bus, &root(bus, window)?))
}

/// Whether the places that the application `node` is of gives of what is in its popups are in the window, as
/// those of all else are. GTK 3 gives them in the popup itself, and doesn't say where that is. Whether another
/// toolkit does as these isn't known.
pub fn places_popups(tree: &impl Tree, node: &Node) -> bool {
    match tree.toolkit(node).as_deref() {
        Some("Qt" | "Gecko" | "Chromium") => true,
        _ => gtk(tree, node) == Some(4),
    }
}

/// Where a node of a window is: in the window itself, on a page, whose menus are its own, or in a popup that
/// hangs at this place.
#[derive(Debug, Clone, Copy, PartialEq)]
enum In {
    Window,
    Page,
    Popup(Option<Extents>),
}

/// What of a window is taken for a popup, but for its menus.
#[derive(Debug, Clone, Copy)]
struct Kinds {
    /// The lists of its combo boxes.
    lists: bool,
    /// What the window itself holds for something in it.
    popovers: bool,
}

/// Where each of `walked` is, a window as read from its top down.
fn lie(tree: &impl Tree, walked: &[Info], kinds: Kinds) -> Vec<In> {
    let mut is = vec![In::Window; walked.len()];
    // The nodes that the one at hand is in, from the window on.
    let mut holders: Vec<usize> = vec![0];
    for i in 1..walked.len() {
        let info = &walked[i];
        while holders.len() > 1
            && holders
                .last()
                .is_some_and(|&h| walked[h].depth >= info.depth)
        {
            holders.pop();
        }
        let above = *holders.last().expect("the window stays");
        let role = info.role.as_str();
        let of = walked[above].role.as_str();
        let menu = (role == POPUP || ITEMS.contains(&role)) && of != "menu bar";
        let list = kinds.lists && of == "combo box" && LISTS.contains(&role);
        is[i] = match is[above] {
            In::Window if role.starts_with("document") => In::Page,
            In::Window if menu || list => In::Popup(walked[above].extents),
            In::Window if above == 0 && kinds.popovers => match tree.parent(&info.node) {
                Some(at) if at != walked[0].node => {
                    In::Popup(tree.info(&at).and_then(|info| info.extents))
                }
                _ => In::Window,
            },
            above => above,
        };
        holders.push(i);
    }
    is
}

/// Which of `walked`, a window as read from its top down, are in a popup that the application gives no true
/// place of ([`places_popups`]): their extents become those of what the popup hangs at.
pub fn astray(tree: &impl Tree, walked: &mut [Info]) -> Vec<bool> {
    let kinds = Kinds {
        lists: true,
        // The window holds GTK 3's popovers, which say what they belong to.
        popovers: true,
    };
    let is = match walked.first() {
        Some(frame) if !places_popups(tree, &frame.node) => lie(tree, walked, kinds),
        _ => vec![In::Window; walked.len()],
    };
    for (info, is) in walked.iter_mut().zip(&is) {
        if let In::Popup(at) = is {
            // One without a size isn't shown.
            let shown = info.extents.is_none_or(|e| e.width > 0 && e.height > 0);
            info.extents = at.filter(|_| shown);
        }
    }
    is.iter().map(|is| matches!(is, In::Popup(_))).collect()
}

/// Whether each key for a window of the application `node` is of goes to a menu or another popup that is open
/// in any other window of it. GTK 3 gives them to what holds its grab, wherever that is (`gtk_main_do_event`).
/// Qt does the same, which `popups.rs` sees to.
pub fn shares_keys(tree: &impl Tree, node: &Node) -> bool {
    gtk(tree, node) == Some(3)
}

/// Whether `popup`, one of those [`apart`], is a menu: the other is a list of an entry's completions.
pub fn is_menu(tree: &impl Tree, popup: &Node) -> bool {
    let of_menu = |node: &Node| {
        tree.info(node)
            .is_some_and(|info| info.role == POPUP || ITEMS.contains(&info.role.as_str()))
    };
    of_menu(popup) || tree.children(popup).iter().any(of_menu)
}

/// Whether `entry` opens a menu, and not a list or a small form: something in there is an item.
pub fn opens_menu(tree: &impl Tree, entry: &Entry) -> bool {
    ITEMS.contains(&entry.role.as_str())
        || tree
            .children(&entry.node)
            .iter()
            .any(|child| is_menu(tree, child))
}

/// The item that `info` is of an open menu, if it is the one that is highlighted there: what Enter uses. GTK 3
/// has it selected, the others focused.
pub fn highlighted(tree: &impl Tree, info: &Info) -> bool {
    let on = info.states.has(States::FOCUSED) || info.states.has(States::SELECTED);
    on && info.states.has(States::SHOWING)
        && !info.states.has(States::DEFUNCT)
        && !info.name.trim().is_empty()
        && in_popup(tree, &Control::of(info, [0; 4]))
}

/// The popups that the application at `root` shows apart from its windows: GTK 3 has a context menu and the
/// list of an entry's completions there, each in a window that is no frame and no dialog. What lies under
/// them is all that the window's own tree tells of the place. Qt's are told by `popups.rs`.
pub fn apart(tree: &impl Tree, root: &Node) -> Vec<Node> {
    if places_popups(tree, root) {
        return Vec::new();
    }
    let mut shown = tree.children(root);
    shown.retain(|node| {
        tree.info(node).is_some_and(|info| {
            let popup =
                info.role == "window" || info.role == POPUP || ITEMS.contains(&info.role.as_str());
            popup && info.states.has(States::SHOWING) && !info.states.has(States::DEFUNCT)
        })
    });
    shown
}

/// The items of the context menus among the popups `apart` from the application's windows. Where they are
/// isn't known: `window` stands for it.
pub fn context_items(tree: &impl Tree, window: &Window, apart: &[Node]) -> Vec<Control> {
    let mut items = Vec::new();
    let mut inside: Vec<Node> = apart.iter().rev().cloned().collect();
    while let Some(node) = inside.pop() {
        if items.len() >= MOST {
            break;
        }
        let Some(info) = tree.info(&node).filter(|i| i.states.has(States::SHOWING)) else {
            continue;
        };
        let sized = info.extents.is_some_and(|e| e.width > 0 && e.height > 0);
        // The menu itself has the role of an entry, and no name.
        if ITEMS.contains(&info.role.as_str()) && sized && !info.name.trim().is_empty() {
            let [x, y] = window.at;
            let [width, height] = window.size;
            items.push(Control {
                astray: true,
                ..Control::of(&info, [x, y, width, height])
            });
        }
        inside.extend(tree.children(&node).into_iter().rev());
    }
    items
}

/// Roles of what holds rows and cells of GTK 3's lists. Nothing in there opens a popup of its own, and there may
/// be thousands.
const GTK3_ROWS: [&str; 2] = ["table", "tree table"];

/// Whether one of the application's own popups is open in `frame`, a window of it, as far as that tells:
/// `None` when it couldn't be read, or not all of it.
pub fn popup_in(bus: &A11y, window: &Window, frame: &Node) -> Option<bool> {
    let places = places_popups(bus, frame);
    let exact = exact_places(bus, frame);
    let patience = match places && exact {
        true => 1,
        false => controls::PATIENT,
    };
    let limits = Limits {
        closed: match shares_keys(bus, frame) {
            true => &GTK3_ROWS,
            false => &[],
        },
        ..controls::limits(window, exact, patience)
    };
    // Where places are only rough, one that doesn't answer may be the popup.
    let walk = match exact {
        true => bus.walk(frame, limits),
        false => controls::read_through(limits, |limits| bus.walk(frame, limits)),
    };
    let kinds = Kinds {
        lists: !places || gtk(bus, frame) == Some(4),
        popovers: !places,
    };
    shows_popup(bus, &walk.nodes, walk.truncated, kinds)
}

fn shows_popup(tree: &impl Tree, walked: &[Info], cut_short: bool, kinds: Kinds) -> Option<bool> {
    let is = lie(tree, walked, kinds);
    let open = is.iter().any(|is| matches!(is, In::Popup(_)));
    (open || (!cut_short && !walked.is_empty())).then_some(open)
}

/// Whether a popup is or may be open in `window` that its application gives no true place of ([`astray`],
/// [`apart`]), so that a place there may be another thing's than the tree says. One that can't be read to
/// its end may have one.
pub fn hides_places(bus: &A11y, hyprland: &Instance, window: &Window) -> bool {
    let Some(root) = root(bus, window).filter(|root| !places_popups(bus, root)) else {
        return false;
    };
    if !apart(bus, &root).is_empty() {
        return true;
    }
    let frame = controls::frame(bus, hyprland, window);
    frame.is_some_and(|frame| popup_in(bus, window, &frame) != Some(false))
}

/// Whether a popup of the application's own is or may be open over `window`, wherever it is.
pub fn covers(bus: &A11y, hyprland: &Instance, window: &Window) -> bool {
    if hides_places(bus, hyprland, window) {
        return true;
    }
    let frame = controls::frame(bus, hyprland, window);
    frame
        .is_some_and(|frame| may_cover(popup_in(bus, window, &frame), || exact_places(bus, &frame)))
}

/// Whether a popup is or may be open in `window` while its application tells only roughly where things are
/// ([`exact_places`]).
pub fn hides_rough_places(bus: &A11y, hyprland: &Instance, window: &Window) -> bool {
    controls::frame(bus, hyprland, window).is_some_and(|frame| {
        !exact_places(bus, &frame) && popup_in(bus, window, &frame) != Some(false)
    })
}

/// Whether a popup counts as open, `open` as [`popup_in`] has it. Where places are `exact`, what is in one is
/// told where it is, so one that wasn't read does no harm; where they aren't, nothing would tell of it.
fn may_cover(open: Option<bool>, exact: impl FnOnce() -> bool) -> bool {
    open.unwrap_or_else(|| !exact())
}

/// The application that `window` is of, in the accessibility tree.
pub fn root(bus: &A11y, window: &Window) -> Option<Node> {
    let apps = bus.applications().ok()?;
    let app = skyarch_a11y::owner(&apps, u32::try_from(window.pid).ok()?)?;
    Some(app.root.clone())
}

/// The first of `entries` whose popup is open and takes the keyboard.
pub fn takes_keys<'a>(tree: &impl Tree, entries: &'a [Entry]) -> Option<&'a Entry> {
    entries
        .iter()
        .find(|entry| is_open(tree, entry) && grabs(tree, &entry.node))
}

/// Whether one of `combos` opens a menu wherever it is pressed: the menu key and its other name, a menu
/// bar's key, and Alt with a letter, which goes to the shell in a `terminal`.
pub fn opened_by_keys(combos: &[KeyCombo], terminal: impl Fn() -> bool) -> bool {
    let named = |combo: &KeyCombo, name: &str| name.parse::<KeyCombo>().is_ok_and(|k| k == *combo);
    combos.iter().any(|combo| {
        let letter = combo.modifiers == Modifiers::ALT
            && ('a'..='z').any(|c| named(combo, &format!("alt+{c}")))
            && !terminal();
        letter
            || ["menu", "shift+f10", "f10"]
                .iter()
                .any(|name| named(combo, name))
    })
}

/// Whether one of `combos` opens the popup of the control that has the focus.
pub fn opened_from_focus(combos: &[KeyCombo]) -> bool {
    ["enter", "space", "alt+down", "alt+up", "f4"]
        .iter()
        .filter_map(|name| name.parse::<KeyCombo>().ok())
        .any(|key| combos.contains(&key))
}

/// Whether `combo` can open a menu in a window: a `terminal`, or one where the control with the focus has a
/// popup (`from_focus`).
pub fn can_open(combo: KeyCombo, terminal: bool, from_focus: bool) -> bool {
    opened_by_keys(&[combo], || terminal) || (from_focus && opened_from_focus(&[combo]))
}

/// The nodes of the items in the menu `entry` opens, and of what is between them, whether it is open
/// or not. Qt has the menu under its entry; GTK 3 leaves it out.
fn inside(tree: &impl Tree, entry: &Node) -> Vec<Node> {
    let mut all = Vec::new();
    for child in tree.children(entry) {
        let holds = tree.info(&child).is_some_and(|info| {
            info.role == POPUP || (ITEMS.contains(&info.role.as_str()) && info.name.is_empty())
        });
        if holds {
            all.extend(tree.children(&child));
        } else {
            all.push(child);
        }
    }
    all
}

/// Whether a menu that holds `info` shows it once it is open. While it is shut, Qt says of every item
/// that it isn't visible, but gives a place in the menu only to those it would show; GTK 3 keeps saying
/// which are visible.
fn in_menu(info: &Info) -> bool {
    !info.states.has(States::DEFUNCT)
        && (info.states.has(States::VISIBLE)
            || info.extents.is_some_and(|e| e.width > 0 && e.height > 0))
}

/// The items of the menu that `entries` lead to, read without opening it. Empty where the application
/// doesn't have them then (GTK 4, or a menu that is filled as it opens), or an entry is gone.
pub fn items(tree: &impl Tree, window: &Window, entries: &[Entry]) -> Vec<Control> {
    let (Some(last), Some(at)) = (entries.last(), stands(tree, window, entries)) else {
        return Vec::new();
    };
    let found = shown_of(tree, &inside(tree, &last.node));
    found
        .iter()
        .map(|info| {
            let place = Place {
                nth: nth(&found, &info.node),
                ..Place::new(entries.to_vec(), Used::Shut)
            };
            at.item(info, place)
        })
        .collect()
}

/// The items among `nodes` that their menu shows once it is open.
fn shown_of(tree: &impl Tree, nodes: &[Node]) -> Vec<Info> {
    let infos = nodes.iter().filter_map(|node| tree.info(node));
    infos
        .filter(|info| {
            ITEMS.contains(&info.role.as_str()) && !info.name.trim().is_empty() && in_menu(info)
        })
        .take(MOST)
        .collect()
}

/// Which one of its role and name `node` is among `items`, from 1, where there are several.
fn nth(items: &[Info], node: &Node) -> Option<usize> {
    let at = items.iter().position(|info| info.node == *node)?;
    let alike = |other: &&Info| other.role == items[at].role && other.name == items[at].name;
    let several = items.iter().filter(alike).count() > 1;
    several.then(|| 1 + items[..at].iter().filter(alike).count())
}

/// The entries that lead to an item, as they are now.
struct Stands {
    /// Where the first one is, in layout coordinates.
    rect: [i32; 4],
    /// One of them can't be used, so neither can what is in it.
    disabled: bool,
}

impl Stands {
    fn item(&self, info: &Info, place: Place) -> Control {
        let mut control = Control::of(info, self.rect);
        control.disabled |= self.disabled;
        control.menu = Some(place);
        control
    }
}

/// How `entries` stand now; `None` when one of them is gone, is another one, or leads elsewhere.
fn stands(tree: &impl Tree, window: &Window, entries: &[Entry]) -> Option<Stands> {
    let mut stands: Option<Stands> = None;
    let mut before: Option<&Entry> = None;
    for entry in entries {
        let info = tree.info(&entry.node).filter(|info| entry.is(tree, info))?;
        match (&mut stands, before) {
            (Some(stands), Some(before)) => {
                if !in_menu(&info) || !inside(tree, &before.node).contains(&entry.node) {
                    return None;
                }
                stands.disabled |= controls::disabled(&info);
            }
            _ => {
                if !(info.states.has(States::SHOWING) || info.states.has(States::VISIBLE)) {
                    return None;
                }
                let e = info.extents.filter(|e| e.width > 0 && e.height > 0)?;
                stands = Some(Stands {
                    rect: [window.at[0] + e.x, window.at[1] + e.y, e.width, e.height],
                    disabled: controls::disabled(&info),
                });
            }
        }
        before = Some(entry);
    }
    stands
}

/// `control`, an item at `place` of a shut menu, as it is now: `None` when it, or the way to it, is gone.
/// Of one whose menu has to be opened for it only the first entry can be read; it is looked at when it is.
pub fn again(
    tree: &impl Tree,
    window: &Window,
    control: &Control,
    place: &Place,
) -> Option<Control> {
    if place.used == Used::Reopened {
        let first = stands(tree, window, place.entries.get(..1)?)?;
        return Some(Control {
            rect: first.rect,
            disabled: control.disabled || first.disabled,
            ..control.clone()
        });
    }
    let at = stands(tree, window, &place.entries)?;
    let last = place.entries.last()?;
    if !inside(tree, &last.node).contains(&control.node) {
        return None;
    }
    let info = tree.info(&control.node).filter(in_menu)?;
    Some(at.item(&info, place.clone()))
}

/// Whether `control` is an item of a menu, by its role.
pub fn is_item(control: &Control) -> bool {
    ITEMS.contains(&control.role.as_str())
}

/// Whether `control` is an item of a menu that opened, not an entry of a menu bar.
pub fn in_popup(tree: &impl Tree, control: &Control) -> bool {
    is_item(control)
        && tree
            .parent(&control.node)
            .and_then(|above| tree.info(&above))
            .is_none_or(|above| above.role != "menu bar")
}

/// Whether `node` is in what one of `entries` opened, which the tree has under its entry.
pub fn holds(tree: &impl Tree, entries: &[Entry], node: &Node) -> bool {
    let mut above = tree.parent(node);
    for _ in 0..MAX_ANCESTORS {
        let Some(node) = above else {
            return false;
        };
        if entries.iter().any(|entry| entry.node == node) {
            return true;
        }
        above = tree.parent(&node);
    }
    false
}

/// Whether a plain letter pressed in the text field `node` may use an item of a menu instead: GTK 4 has its
/// menus' items take their underlined letters without Alt, also from a field beside them
/// (`gtk_popover_menu_init`). Which letters those are the tree doesn't say. What isn't answered may be so:
/// the application may hang just now, and take the letters later.
pub fn letters_use_items(tree: &impl Tree, node: &Node) -> bool {
    let other = |toolkit: String| !toolkit.eq_ignore_ascii_case("GTK");
    if tree.toolkit(node).is_some_and(other) || gtk(tree, node).is_some_and(|gtk| gtk != 4) {
        return false;
    }
    let mut at = node.clone();
    for _ in 0..MAX_ANCESTORS {
        let Some(info) = tree.parent(&at).and_then(|above| tree.info(&above)) else {
            return true;
        };
        match info.role.as_str() {
            "menu" | POPUP => return may_have_item(tree, &info.node),
            role if NO_MENU.contains(&role) => return false,
            _ => at = info.node,
        }
    }
    true
}

/// Whether an item is somewhere under `menu`, or that is too much to read or isn't answered.
fn may_have_item(tree: &impl Tree, menu: &Node) -> bool {
    let mut left = vec![menu.clone()];
    let mut read = 0;
    while let Some(node) = left.pop() {
        let Some(children) = tree.children_told(&node) else {
            return true;
        };
        for child in &children {
            read += 1;
            let item = |info: Info| ITEMS.contains(&info.role.as_str());
            if read > MOST || tree.info(child).is_none_or(item) {
                return true;
            }
        }
        left.extend(children);
    }
    false
}

/// Tells of the items among `list` that are in open menus where they are ([`placed`]): two may have a name.
pub fn name_menus(tree: &impl Tree, list: &mut [Control], opened: &[Entry]) {
    let tree = Once::new(tree);
    for item in list.iter_mut().filter(|item| in_popup(&tree, item)) {
        if let Some(placed) = placed(&tree, item, opened.to_vec()) {
            *item = placed;
        }
    }
}

/// `item`, one of an open menu, with the way to it: from what the tree has above it, else the menus that
/// were `opened` for it. `None` where neither tells, or the popups of its application stay open and take
/// nothing (a page's menus aren't built like those of the toolkits either).
pub fn placed(tree: &impl Tree, item: &Control, opened: Vec<Entry>) -> Option<Control> {
    if item.menu.is_some() || !is_item(item) || !grabs(tree, &item.node) {
        return None;
    }
    let mut entries = above(tree, &item.node, &opened);
    if entries.is_empty() {
        let holds = |entry: &Entry| inside(tree, &entry.node).contains(&item.node);
        entries = opened.last().is_some_and(holds).then_some(opened)?;
    }
    // GTK 4 has more between the entry and its items.
    let within = |nodes: &Vec<Node>| nodes.contains(&item.node);
    let menu = inside(tree, &entries.last()?.node);
    let menu = Some(menu).filter(within).or_else(|| {
        let around = tree.parent(&item.node)?;
        Some(tree.children(&around)).filter(within)
    });
    let nth = menu.and_then(|menu| nth(&shown_of(tree, &menu), &item.node));
    Some(Control {
        menu: Some(Place {
            nth,
            ..Place::new(entries, Used::Open)
        }),
        ..item.clone()
    })
}

/// `item`, of a menu that was open and is shut now, as it is used from here on: with the menu shut where
/// that can be done, else with the menu opened again.
pub fn shut(tree: &impl Tree, window: &Window, item: &Control, place: &Place) -> Control {
    let with = |used| Place {
        used,
        ..place.clone()
    };
    // What has a menu of its own shows it only in an open one.
    let now = again(tree, window, item, &with(Used::Shut))
        .filter(|now| now.name == item.name && !opens(tree, item));
    now.unwrap_or_else(|| Control {
        menu: Some(with(Used::Reopened)),
        ..item.clone()
    })
}

/// The entries that lead to the item `node`, from what the tree has above it, and of a menu that opened in
/// the place of another (GTK 4) from those that were `opened` for it; empty where that doesn't tell.
fn above(tree: &impl Tree, node: &Node, opened: &[Entry]) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    let mut below = node.clone();
    let mut passed = Vec::new();
    for _ in 0..MAX_ANCESTORS {
        let Some(info) = tree.parent(&below).and_then(|node| tree.info(&node)) else {
            break;
        };
        let role = info.role.as_str();
        if matches!(role, "menu bar" | "frame" | "window" | "dialog") || entries.len() == DEEPEST {
            break;
        }
        // The page is the last one, not passed yet; what it holds is one box.
        if role == PAGES
            && let Some(title) = passed.last().and_then(|page| title_in(tree, page))
            && !passed.contains(&title.node)
        {
            // The tree doesn't say which page the item is on that opened this one.
            let item = opened.iter().rev().find(|e| {
                e.name == title.name
                    && e.node != title.node
                    && pages(tree, &e.node).as_ref() == Some(&info.node)
            });
            entries.push(title);
            if let Some(item) = item {
                below = item.node.clone();
                passed.clear();
                continue;
            }
        }
        let holds = role == POPUP || (role == "menu" && info.name.trim().is_empty());
        if !holds && opens_popup(tree, &info.node, role) {
            // GTK 4 has a button in its menu button, which opens the same menu, and gives that the name of
            // its entry.
            let same = |e: &Entry| match e.role.as_str() {
                "menu" => role != "menu",
                other => other.contains("button") && role.contains("button"),
            };
            if entries.last().is_some_and(|e| e.node == below && same(e)) {
                entries.pop();
            }
            entries.push(Entry {
                node: info.node.clone(),
                role: info.role.clone(),
                name: own_name(tree, &info),
            });
        }
        passed.push(std::mem::replace(&mut below, info.node));
    }
    entries.reverse();
    entries
}

/// What opened the page of a GTK 4 menu whose box is `page`: the box begins with an item that has the name of
/// that one and leads back. A menu's first page has none.
fn title_in(tree: &impl Tree, page: &Node) -> Option<Entry> {
    let mut held = tree.children(page).into_iter();
    let info = held.find_map(|node| {
        tree.info(&node)
            .filter(|info| ITEMS.contains(&info.role.as_str()))
    })?;
    info.states.has(States::HAS_POPUP).then_some(Entry {
        node: info.node,
        role: info.role,
        name: info.name,
    })
}

/// What holds the pages of the GTK 4 menu that the item `node` is in.
fn pages(tree: &impl Tree, node: &Node) -> Option<Node> {
    let mut node = node.clone();
    for _ in 0..MAX_ANCESTORS {
        let info = tree.parent(&node).and_then(|above| tree.info(&above))?;
        match info.role.as_str() {
            PAGES => return Some(info.node),
            "menu" | "menu bar" | "frame" | "window" | "dialog" => return None,
            _ => node = info.node,
        }
    }
    None
}

/// Whether the menu of the item `node`, which says that it is expanded, is open. One of GTK 4 stays expanded
/// when the menu it is in shuts, and isn't there any more once its own opened in the place of that.
fn expanded(tree: &impl Tree, node: &Node) -> bool {
    let shown = present(tree, node);
    let Some(pages) = pages(tree, node) else {
        return shown;
    };
    // Only a page's title is right in its box ([`title_in`]).
    let above = |node: Node| tree.parent(&node);
    let title = above(node.clone()).and_then(above).and_then(above) == Some(pages.clone());
    match title {
        true => shown,
        false => !shown && present(tree, &pages),
    }
}

/// Whether the tree has `node` in its window. GTK 4 says of everything that it is showing, but leaves what
/// is hidden out of what holds it.
fn present(tree: &impl Tree, node: &Node) -> bool {
    let mut node = node.clone();
    for _ in 0..MAX_ANCESTORS {
        let Some(above) = tree.parent(&node) else {
            return true;
        };
        if !tree.children(&above).contains(&node) {
            return false;
        }
        if tree
            .info(&above)
            .is_none_or(|info| matches!(info.role.as_str(), "frame" | "window" | "dialog"))
        {
            return true;
        }
        node = above;
    }
    true
}

/// Whether the popup `entry` opens is open now.
pub fn is_open(tree: &impl Tree, entry: &Entry) -> bool {
    let Some(info) = tree.info(&entry.node) else {
        return false;
    };
    // GTK's menu button is a checked one while its menu is open. Qt's may be a tool that is on, and is
    // pressed while its menu is open.
    let qt = info.states.has(States::CHECKED)
        && tree
            .toolkit(&entry.node)
            .is_some_and(|toolkit| toolkit.eq_ignore_ascii_case(QT));
    let on = |info: &Info| {
        let checked = info.states.has(States::CHECKED) && !qt;
        checked || info.states.has(States::EXPANDED) || info.states.has(States::PRESSED)
    };
    // A check item's own mark says nothing of a menu.
    if info.states.has(States::EXPANDED)
        && (!ITEMS.contains(&info.role.as_str()) || expanded(tree, &entry.node))
    {
        return true;
    }
    if info.role.contains("button") && on(&info) {
        return true;
    }
    tree.children(&entry.node)
        .iter()
        .filter_map(|child| tree.info(child))
        .any(|child| {
            let role = child.role.as_str();
            let menu = role == POPUP || ITEMS.contains(&role);
            (role.contains("button") && on(&child)) || (menu && child.states.has(States::SHOWING))
        })
}

/// Whether using `entry` again closes its popup: Qt's own action does, and a button that stays pressed
/// while it is open.
fn toggles(tree: &impl Tree, entry: &Entry) -> bool {
    let shows = |a: &String| a.eq_ignore_ascii_case(SHOW_MENU);
    entry.role.contains("button") || tree.actions(&entry.node).iter().any(shows)
}

/// Closes the popup `entry` opened, if it is open: with `press`, which uses the entry, where that closes
/// it, and with `escape`, which sends the window that key. Escape only goes out while the popup is seen to
/// be open, as it would do something else in the window without it. Whether it is closed.
pub fn close(
    tree: &impl Tree,
    entry: &Entry,
    press: impl FnOnce(),
    mut escape: impl FnMut(),
    mut wait: impl FnMut(Duration),
) -> bool {
    const STEP: Duration = Duration::from_millis(25);
    let mut closed = |tree: &_| {
        let steps = SOON.as_millis() / STEP.as_millis();
        for _ in 0..steps {
            if !is_open(tree, entry) {
                return true;
            }
            wait(STEP);
        }
        !is_open(tree, entry)
    };
    if !is_open(tree, entry) {
        return true;
    }
    if toggles(tree, entry) {
        press();
        if closed(tree) {
            return true;
        }
    }
    // One may close only a menu in it.
    for _ in 0..3 {
        escape();
        if closed(tree) {
            return true;
        }
    }
    false
}

/// Opens the menus that lead to `item` again and finds it: `list` reads the window's controls, `press`
/// uses one, and `wait` says whether to go on. The item is the only one of its role and name that came with
/// the last menu, and as it was. The error says why it can't be used.
pub fn reopen(
    tree: &impl Tree,
    window: &Window,
    item: &Control,
    place: &Place,
    list: impl Fn() -> Vec<Control>,
    press: impl Fn(&Control) -> Result<(), String>,
    wait: impl Fn(Duration) -> bool,
) -> Result<Control, String> {
    let gone = |what: String| format!("{what} is no longer there");
    let usable = |control: &Control| match control.disabled {
        true => Err(controls::why_disabled(control)),
        false => Ok(()),
    };
    let (first, rest) = place.entries.split_first().ok_or("it is in no menu")?;
    let found = stands(tree, window, std::slice::from_ref(first)).zip(tree.info(&first.node));
    let (at, info) = found.ok_or_else(|| gone(format!("{} {:?}", first.role, first.name)))?;
    let entry = Control::of(&info, at.rect);
    usable(&entry)?;
    let nodes = |list: &[Control]| -> Vec<Node> { list.iter().map(|c| c.node.clone()).collect() };
    let mut before = nodes(&list());
    press(&entry)?;
    let wanted = rest
        .iter()
        .map(|e| (&e.role, &e.name, true))
        .chain([(&item.role, &item.name, false)]);
    for (role, name, leads_on) in wanted {
        let until = Instant::now() + OPENS_WITHIN;
        let mut seen = Vec::new();
        let (found, now) = loop {
            let now = list();
            // Only what came with the menu: another control may have the name.
            let fits =
                |c: &&Control| c.role == *role && c.name == *name && !before.contains(&c.node);
            let found: Vec<Control> = now.iter().filter(fits).cloned().collect();
            // Twice the same: a menu that is still being filled may get another one of the name.
            let is = nodes(&found);
            let filled = !is.is_empty() && is == seen;
            seen = is;
            if filled || Instant::now() >= until || !wait(Duration::from_millis(50)) {
                break (found, now);
            }
        };
        let control = match found.as_slice() {
            [] => return Err(gone(format!("{role} {name:?}"))),
            [one] => one,
            _ => return Err(format!("there are several {role} {name:?} in the menu now")),
        };
        usable(control)?;
        if leads_on {
            press(control)?;
            before = nodes(&now);
        } else if control.on != item.on {
            return Err(format!("{} isn't as it was", item.describe()));
        } else {
            return Ok(Control {
                menu: Some(Place {
                    used: Used::Open,
                    ..place.clone()
                }),
                ..control.clone()
            });
        }
    }
    unreachable!("the item itself comes last")
}

/// A popup that a request opened, its window and its entry.
type Opened = (Option<u32>, Address, Entry);

/// Such a window where a menu may stand open that no entry leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Loose {
    by: Option<u32>,
    window: Address,
    /// One was seen open.
    seen: bool,
    /// When it was noted.
    at: Instant,
    /// Opened with a key. Hyprland knows by itself of one that a click of the agent's opened.
    by_key: bool,
    /// Something that looks like a popup stood in the window before, and says nothing of a menu.
    stood: bool,
}

/// What the agent did with menus.
#[derive(Debug, Clone, Default)]
pub struct Menus {
    /// The menu whose items a request reads without opening it, latest first in its window.
    read: Vec<(Option<u32>, Address, Vec<Entry>)>,
    /// The popups a request opened, the outermost first, and when.
    opened: Vec<(Opened, Instant)>,
    /// The windows where a request may have opened a menu that belongs to no entry: with a right click, or
    /// a key.
    loose: Vec<Loose>,
    /// The requests whose last action opened a menu.
    last: HashSet<Option<u32>>,
}

impl Menus {
    /// `request` reads the menu that `entries` lead to in `window`, and no other.
    pub fn reads(&mut self, request: Option<u32>, window: Address, entries: Vec<Entry>) {
        self.read_no_more(request);
        self.read.push((request, window, entries));
    }

    pub fn read_no_more(&mut self, request: Option<u32>) {
        self.read.retain(|(by, ..)| *by != request);
    }

    /// The menu `request` reads in `window`.
    pub fn read_in(&self, request: Option<u32>, window: Address) -> Option<&[Entry]> {
        self.read
            .iter()
            .find(|(by, at, _)| *by == request && *at == window)
            .map(|(.., entries)| entries.as_slice())
    }

    /// `request` opened the popup of `entry` in `window`.
    pub fn opened(&mut self, request: Option<u32>, window: Address, entry: Entry) {
        self.opened
            .retain(|((by, _, was), _)| *by != request || was.node != entry.node);
        self.opened.push(((request, window, entry), Instant::now()));
    }

    /// Forgets the popups that have shut by themselves, as far as `is_open` and, for those no entry leads
    /// to, `loose_open` tell (`None` when it can't): one that the person opens there later is theirs. One
    /// may take a moment until `now` to open; what no entry leads to and wasn't seen by then
    /// ([`Menus::seen`]) never did.
    pub fn forget_shut(
        &mut self,
        now: Instant,
        is_open: impl Fn(&Entry) -> bool,
        loose_open: impl Fn(Address) -> Option<bool>,
    ) {
        self.opened.retain(|((.., entry), at)| {
            now.saturating_duration_since(*at) < OPENS_WITHIN || is_open(entry)
        });
        self.loose.retain_mut(|loose| {
            let Some(open) = loose_open(loose.window) else {
                return true;
            };
            let waits = now.saturating_duration_since(loose.at) < OPENS_WITHIN;
            loose.seen |= open && waits;
            match loose.seen {
                true => open,
                false => waits,
            }
        });
    }

    /// The menu that `request` may have opened in `window` without an entry was seen open.
    pub fn seen(&mut self, request: Option<u32>, window: Address) {
        let its = |loose: &&mut Loose| loose.by == request && loose.window == window;
        for loose in self.loose.iter_mut().filter(its) {
            loose.seen = true;
        }
    }

    /// An item in the menus of `entries` was used, and they have shut for it.
    pub fn used_up(&mut self, entries: &[Entry]) {
        self.opened
            .retain(|((.., entry), _)| !entries.iter().any(|e| e.node == entry.node));
    }

    /// The same of a menu in `window` that no entry leads to.
    pub fn used_up_loose(&mut self, window: Address) {
        self.loose.retain(|loose| loose.window != window);
    }

    /// Whether nothing is noted that may be open.
    pub fn none_open(&self) -> bool {
        self.opened.is_empty() && self.loose.is_empty()
    }

    /// The windows where requests opened something that may be open still.
    pub fn windows(&self) -> Vec<Address> {
        let opened = self.opened.iter().map(|((_, window, _), _)| *window);
        opened
            .chain(self.loose.iter().map(|loose| loose.window))
            .collect()
    }

    /// What requests opened in `windows`, the innermost first, and the windows of those with menus that no
    /// entry leads to; none of it is noted any more.
    pub fn take_in(&mut self, windows: &[Address]) -> (Vec<Opened>, Vec<Address>) {
        let opened = std::mem::take(&mut self.opened).into_iter();
        let (its, others): (Vec<_>, Vec<_>) =
            opened.partition(|((_, window, _), _)| windows.contains(window));
        self.opened = others;
        let its = its.into_iter().rev().map(|(opened, _)| opened).collect();
        let loose = self.loose.iter().map(|loose| loose.window);
        let loose = loose.filter(|window| windows.contains(window)).collect();
        self.loose.retain(|loose| !windows.contains(&loose.window));
        (its, loose)
    }

    /// `request` may have opened a menu in `window` that no entry of it leads to, with a key (`by_key`) or a
    /// click, where a popup already `stood`, or something like one.
    pub fn opened_loose(
        &mut self,
        request: Option<u32>,
        window: Address,
        by_key: bool,
        stood: bool,
    ) {
        let same = |loose: &&mut Loose| loose.by == request && loose.window == window;
        if let Some(loose) = self.loose.iter_mut().find(same) {
            // It may be another one than was seen.
            (loose.by_key, loose.seen, loose.at) = (by_key, false, Instant::now());
            loose.stood = stood;
            return;
        }
        self.loose.push(Loose {
            by: request,
            window,
            seen: false,
            at: Instant::now(),
            by_key,
            stood,
        });
    }

    /// The windows `request` may have opened such a menu in; none is noted any more.
    pub fn take_loose(&mut self, request: Option<u32>) -> Vec<Address> {
        let (its, others): (Vec<_>, Vec<_>) = std::mem::take(&mut self.loose)
            .into_iter()
            .partition(|loose| loose.by == request);
        self.loose = others;
        its.into_iter().map(|loose| loose.window).collect()
    }

    /// The windows `request` may have opened such a menu in.
    pub fn loose(&self, request: Option<u32>) -> Vec<Address> {
        let its = self.loose.iter().filter(|loose| loose.by == request);
        its.map(|loose| loose.window).collect()
    }

    /// Those that `request` opened in `windows` have shut.
    pub fn shut_loose(&mut self, request: Option<u32>, windows: &[Address]) {
        self.loose
            .retain(|loose| loose.by != request || !windows.contains(&loose.window));
    }

    /// `request` did something, which opens a menu or not.
    pub fn did(&mut self, request: Option<u32>, opens: bool) {
        match opens {
            true => self.last.insert(request),
            false => self.last.remove(&request),
        };
    }

    /// `request` is over; whether a menu it opened is the last thing it did.
    pub fn over(&mut self, request: Option<u32>) -> bool {
        self.read_no_more(request);
        self.last.remove(&request)
    }

    /// `request` is over, and what it opened stays noted, for no request, until it can be shut.
    pub fn outlast(&mut self, request: u32) {
        for ((by, ..), _) in &mut self.opened {
            *by = by.filter(|by| *by != request);
        }
        for loose in &mut self.loose {
            loose.by = loose.by.filter(|by| *by != request);
        }
    }

    /// What `request` opened in `window` is the person's now. It stays noted, for no request, where it is
    /// to be `followed` when they leave the window.
    pub fn leave(&mut self, request: Option<u32>, window: Address, followed: bool) {
        let is = |by: Option<u32>, at: Address| by == request && at == window;
        if followed {
            for ((by, at, _), _) in &mut self.opened {
                if is(*by, *at) {
                    *by = None;
                }
            }
            for loose in &mut self.loose {
                if is(loose.by, loose.window) {
                    loose.by = None;
                }
            }
        } else {
            self.opened.retain(|((by, at, _), _)| !is(*by, *at));
            self.loose.retain(|loose| !is(loose.by, loose.window));
        }
    }

    /// The entries of the popups `request` opened in `window`.
    pub fn open_in(&self, request: Option<u32>, window: Address) -> Vec<Entry> {
        self.opened
            .iter()
            .filter(|((by, at, _), _)| *by == request && *at == window)
            .map(|((.., entry), _)| entry.clone())
            .collect()
    }

    /// Whether a popup, or something like one, stood in `window` before a request opened its menu there.
    pub fn stood(&self, window: Address) -> bool {
        let its = |loose: &Loose| loose.window == window && loose.stood;
        self.loose.iter().any(its)
    }

    /// Whether `request` may have opened such a menu in `window` with a key.
    pub fn loose_by_key(&self, request: Option<u32>, window: Address) -> bool {
        let its = |loose: &Loose| loose.by == request && loose.window == window;
        self.loose.iter().any(|loose| its(loose) && loose.by_key)
    }

    /// The popups `request` opened, the innermost first; none is noted any more.
    pub fn take_opened(&mut self, request: Option<u32>) -> Vec<(Address, Entry)> {
        let (its, others): (Vec<_>, Vec<_>) = std::mem::take(&mut self.opened)
            .into_iter()
            .partition(|((by, ..), _)| *by == request);
        self.opened = others;
        its.into_iter()
            .rev()
            .map(|((_, at, entry), _)| (at, entry))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::HashSet;

    use super::*;

    /// How a toolkit shows the items of a menu that is shut.
    #[derive(Clone, Copy, PartialEq)]
    enum Kit {
        /// In place but not visible, in a popup menu under the entry.
        Qt,
        /// Visible but not showing, right under the entry.
        Gtk3,
        /// Not at all.
        Gtk4,
    }

    /// An application with the menus `File` (New, Save, `Export` with PDF, and `Image` with PNG in GTK 4) and
    /// `Edit`.
    struct App {
        kit: Kit,
        parts: HashMap<&'static str, (&'static str, &'static str)>,
        /// Parent and child.
        tree: RefCell<Vec<(&'static str, &'static str)>>,
        /// The entries whose menu is open.
        open: RefCell<HashSet<&'static str>>,
        off: RefCell<HashSet<&'static str>>,
        /// Those that are checked.
        on: RefCell<HashSet<&'static str>>,
        hidden: RefCell<HashSet<&'static str>>,
        names: RefCell<HashMap<&'static str, &'static str>>,
        done: RefCell<Vec<String>>,
        escapes: Cell<usize>,
        /// Its menus don't shut.
        stuck: Cell<bool>,
        made_with: Cell<Option<&'static str>>,
    }

    /// What opens a menu.
    const ENTRIES: [&str; 5] = ["file", "edit", "export", "image", "tool"];

    fn node(id: &str) -> Node {
        Node::new(":1.7", &format!("/{id}")).unwrap()
    }

    impl App {
        fn new(kit: Kit) -> App {
            let menu = if kit == Kit::Gtk3 {
                "menu"
            } else {
                "menu item"
            };
            let entry = if kit == Kit::Gtk4 { "button" } else { menu };
            let parts = [
                ("win", ("frame", "Letter")),
                ("bar", ("menu bar", "")),
                ("file", (entry, "File")),
                ("edit", (entry, "Edit")),
                ("filemenu", ("popup menu", "")),
                ("new", ("menu item", "New")),
                ("save", ("menu item", "Save")),
                ("export", (menu, "Export")),
                ("exportmenu", ("popup menu", "")),
                ("pdf", ("menu item", "PDF")),
                ("editmenu", ("popup menu", "")),
                ("save2", ("menu item", "Save")),
                ("popover", ("panel", "")),
                ("button", ("button", "Save")),
                ("tool", ("push button menu", "Bold")),
                ("toolmenu", ("popup menu", "")),
                // GTK 4's own.
                ("filetoggle", ("toggle button", "File")),
                ("fileof", ("menu", "File")),
                ("filepages", ("group", "")),
                ("mainpage", ("tab panel", "")),
                ("mainbox", ("generic", "")),
                ("mainitems", ("generic", "")),
                ("exportpage", ("tab panel", "")),
                ("exportbox", ("generic", "")),
                ("exporttitle", ("menu item", "Export")),
                ("exportitems", ("generic", "")),
                ("image", ("menu item", "Image")),
                ("imagepage", ("tab panel", "")),
                ("imagebox", ("generic", "")),
                ("imagetitle", ("menu item", "Image")),
                ("imageitems", ("generic", "")),
                ("png", ("menu item", "PNG")),
                ("editof", ("menu", "Edit")),
            ];
            let mut tree = vec![
                ("win", "bar"),
                ("win", "button"),
                ("win", "tool"),
                ("tool", "toolmenu"),
                ("bar", "file"),
                ("bar", "edit"),
            ];
            tree.extend(match kit {
                Kit::Gtk3 => vec![
                    ("file", "new"),
                    ("file", "save"),
                    ("file", "export"),
                    ("export", "pdf"),
                    ("edit", "save2"),
                ],
                Kit::Gtk4 => vec![
                    ("file", "filetoggle"),
                    ("file", "fileof"),
                    ("fileof", "filepages"),
                    ("filepages", "mainpage"),
                    ("mainpage", "mainbox"),
                    ("mainbox", "mainitems"),
                    ("mainitems", "new"),
                    ("mainitems", "save"),
                    ("mainitems", "export"),
                    ("filepages", "exportpage"),
                    ("exportpage", "exportbox"),
                    ("exportbox", "exporttitle"),
                    ("exportbox", "exportitems"),
                    ("exportitems", "pdf"),
                    ("exportitems", "image"),
                    ("filepages", "imagepage"),
                    ("imagepage", "imagebox"),
                    ("imagebox", "imagetitle"),
                    ("imagebox", "imageitems"),
                    ("imageitems", "png"),
                    ("edit", "editof"),
                    ("editof", "save2"),
                ],
                Kit::Qt => vec![
                    ("file", "filemenu"),
                    ("filemenu", "new"),
                    ("filemenu", "save"),
                    ("filemenu", "export"),
                    ("export", "exportmenu"),
                    ("exportmenu", "pdf"),
                    ("edit", "editmenu"),
                    ("editmenu", "save2"),
                ],
            });
            App {
                kit,
                parts: parts.into(),
                tree: RefCell::new(tree),
                open: RefCell::default(),
                off: RefCell::default(),
                on: RefCell::default(),
                hidden: RefCell::default(),
                names: RefCell::default(),
                done: RefCell::default(),
                escapes: Cell::default(),
                stuck: Cell::default(),
                made_with: Cell::default(),
            }
        }

        fn id(&self, node: &Node) -> Option<&'static str> {
            self.parts
                .keys()
                .copied()
                .find(|id| super::tests::node(id) == *node)
        }

        fn above(&self, id: &str) -> Option<&'static str> {
            let tree = self.tree.borrow();
            tree.iter().find(|(_, child)| *child == id).map(|(p, _)| *p)
        }

        /// The entry whose menu `id` is in.
        fn entry(&self, id: &str) -> Option<&'static str> {
            let mut above = self.above(id);
            while let Some(id) = above {
                match id {
                    "exportpage" => return Some("export"),
                    "imagepage" => return Some("image"),
                    _ if ENTRIES.contains(&id) => return Some(id),
                    _ => above = self.above(id),
                }
            }
            None
        }

        /// The page of a GTK 4 menu that `id` is on, or is.
        fn page(&self, id: &'static str) -> Option<&'static str> {
            let mut at = Some(id);
            while let Some(id) = at.filter(|id| !id.ends_with("page")) {
                at = self.above(id);
            }
            at
        }

        fn shows(&self, id: &'static str) -> bool {
            // GTK 4 has the button in its menu button, and a menu in another in its place.
            if id == "filetoggle" {
                return true;
            }
            let open = self.open.borrow();
            match self.entry(id) {
                None => true,
                Some("file" | "export" | "image") if self.kit == Kit::Gtk4 => {
                    let mut pages = ["image", "export"].iter().zip(["imagepage", "exportpage"]);
                    let shown = pages.find(|(entry, _)| open.contains(*entry));
                    let shown = shown.map_or("mainpage", |(_, page)| page);
                    open.contains("file") && self.page(id).is_none_or(|page| page == shown)
                }
                Some(entry) => open.contains(entry) && self.shows(entry),
            }
        }

        fn control(&self, id: &str) -> Control {
            Control::of(&self.info(&node(id)).unwrap(), [0, 0, 60, 20])
        }

        fn list(&self) -> Vec<Control> {
            let mut ids: Vec<_> = self.parts.keys().copied().collect();
            ids.sort_unstable();
            let holds = ["menu", "page", "pages", "box", "items", "of"];
            ids.retain(|id| !["win", "bar"].contains(id) && !holds.iter().any(|e| id.ends_with(e)));
            ids.retain(|id| self.above(id).is_some() && self.shows(id));
            ids.into_iter().map(|id| self.control(id)).collect()
        }

        fn press(&self, control: &Control) -> Result<(), String> {
            let id = self.id(&control.node).ok_or("gone")?;
            if self.off.borrow().contains(id) {
                return Ok(());
            }
            if let Some(entry) = id.strip_suffix("title") {
                self.open.borrow_mut().remove(entry);
            } else if opens(self, control) {
                let mut open = self.open.borrow_mut();
                if !open.insert(id) && self.kit != Kit::Gtk3 && !self.stuck.get() {
                    open.remove(id);
                    // It shows its first page the next time.
                    if self.kit == Kit::Gtk4 {
                        open.remove("export");
                        open.remove("image");
                    }
                }
            } else {
                self.done.borrow_mut().push(id.into());
            }
            Ok(())
        }

        fn escape(&self) {
            self.escapes.set(self.escapes.get() + 1);
            if self.stuck.get() {
                return;
            }
            let mut open = self.open.borrow_mut();
            if self.kit == Kit::Gtk4 || !open.remove("export") {
                open.clear();
            }
        }

        fn close(&self, id: &str) -> bool {
            let entry = Entry::of(&self.control(id));
            let press = || self.press(&self.control(id)).unwrap();
            super::close(self, &entry, press, || self.escape(), |_| ())
        }

        fn reopen(&self, item: &Control) -> Result<Control, String> {
            let place = item.menu.as_ref().unwrap();
            let press = |c: &Control| self.press(c);
            super::reopen(
                self,
                &window(),
                item,
                place,
                || self.list(),
                press,
                |_| true,
            )
        }
    }

    impl Tree for App {
        fn info(&self, node: &Node) -> Option<Info> {
            let id = self.id(node)?;
            self.above(id).or((id == "win").then_some(""))?;
            let (role, name) = self.parts[id];
            let shows = self.shows(id);
            let hidden = self.hidden.borrow().contains(id);
            // Only what was never shown has none of it.
            let in_file = self.entry(id).is_some_and(|e| e != "edit" && e != "tool");
            if self.kit == Kit::Gtk4 && !(shows || in_file && self.open.borrow().contains("file")) {
                return None;
            }
            let mut on = Vec::new();
            if self.on.borrow().contains(id) {
                on.push(if id.ends_with("title") {
                    States::EXPANDED
                } else {
                    States::CHECKED
                });
            }
            if !self.off.borrow().contains(id) {
                on.extend([States::ENABLED, States::SENSITIVE]);
            }
            if shows && !hidden {
                on.extend([States::SHOWING, States::VISIBLE]);
            } else if self.kit == Kit::Gtk3 && !hidden {
                on.push(States::VISIBLE);
            }
            let entry = Some(id.strip_suffix("title").unwrap_or(id));
            let entry = entry.filter(|id| ENTRIES.contains(id));
            let mut name = self
                .names
                .borrow()
                .get(id)
                .copied()
                .unwrap_or(name)
                .to_owned();
            if self.kit == Kit::Gtk4
                && let Some(entry) = entry
            {
                on.push(States::HAS_POPUP);
                if self.open.borrow().contains(entry) {
                    on.push(States::EXPANDED);
                    if ["file", "edit"].contains(&id) {
                        name = format!("{name} {name}");
                    }
                }
            }
            let placed = !hidden && (shows || self.kit == Kit::Qt);
            Some(Info {
                node: node.clone(),
                role: role.into(),
                name,
                states: States(on.iter().fold(0, |all, bit| all | 1 << bit)),
                extents: placed.then_some(Extents {
                    x: 10,
                    y: 5,
                    width: 60,
                    height: 20,
                }),
                depth: 0,
            })
        }

        fn children(&self, node: &Node) -> Vec<Node> {
            let Some(id) = self.id(node) else {
                return Vec::new();
            };
            let tree = self.tree.borrow();
            let below = tree.iter().filter(|(parent, _)| *parent == id);
            let below = below.map(|(_, child)| super::tests::node(child));
            let shown = |child: &Node| {
                let id = self.id(child).unwrap();
                // GTK 4 leaves out what is hidden itself, not what is on a hidden page.
                let hides = self.kit == Kit::Gtk4 && (id.ends_with("page") || id == "fileof");
                self.info(child).is_some() && (!hides || self.shows(id))
            };
            below.filter(shown).collect()
        }

        fn parent(&self, node: &Node) -> Option<Node> {
            self.above(self.id(node)?).map(super::tests::node)
        }

        fn actions(&self, node: &Node) -> Vec<String> {
            let id = self.id(node).unwrap();
            let entry = ENTRIES.contains(&id);
            let name = match self.kit {
                Kit::Qt if entry => "Show Menu",
                Kit::Qt => "Press",
                _ => "click",
            };
            vec![name.into()]
        }

        fn toolkit(&self, _: &Node) -> Option<String> {
            let kit = match self.kit {
                Kit::Qt => "Qt",
                Kit::Gtk3 => "gtk",
                Kit::Gtk4 => "GTK",
            };
            Some(self.made_with.get().unwrap_or(kit).into())
        }

        fn toolkit_version(&self, _: &Node) -> Option<String> {
            let version = if self.kit == Kit::Gtk4 {
                "4.24.2"
            } else {
                "3.24.52"
            };
            Some(version.into())
        }
    }

    fn window() -> Window {
        serde_json::from_value(serde_json::json!({
            "address": "0x1", "mapped": true, "hidden": false, "at": [100, 200],
            "size": [400, 300], "workspace": { "id": 1, "name": "1" }, "floating": false,
            "monitor": 0, "class": "featherpad", "title": "Letter",
            "initialClass": "", "initialTitle": "", "pid": 5, "xwayland": false,
            "fullscreen": 0, "focusHistoryID": 0,
        }))
        .unwrap()
    }

    fn entries(app: &App, ids: &[&str]) -> Vec<Entry> {
        ids.iter().map(|id| Entry::of(&app.control(id))).collect()
    }

    fn told(items: &[Control]) -> Vec<String> {
        items.iter().map(|item| item.line(1)).collect()
    }

    #[test]
    fn the_items_of_a_shut_menu_are_read_where_they_are_there() {
        for kit in [Kit::Qt, Kit::Gtk3] {
            let app = App::new(kit);
            assert!(opens(&app, &app.control("file")) && !opens(&app, &app.control("button")));
            let file = entries(&app, &["file"]);
            let items = items(&app, &window(), &file);
            let entry = if kit == Kit::Qt { "menu item" } else { "menu" };
            assert_eq!(
                told(&items),
                [
                    "[1] menu item \"New\" in the menu \"File\"".to_owned(),
                    "[1] menu item \"Save\" in the menu \"File\"".into(),
                    format!("[1] {entry} \"Export\" in the menu \"File\""),
                ]
            );
            // Told where the entry is, in the layout.
            assert_eq!(items[0].rect, [110, 205, 60, 20]);
            assert!(items.iter().all(Control::in_shut_menu));
            let deeper = super::items(&app, &window(), &entries(&app, &["file", "export"]));
            assert_eq!(
                told(&deeper),
                ["[1] menu item \"PDF\" in the menu \"File\" > \"Export\""]
            );
            assert!(app.open.borrow().is_empty() && app.done.borrow().is_empty());
        }
        let app = App::new(Kit::Gtk4);
        assert!(opens(&app, &app.control("file")));
        assert!(items(&app, &window(), &entries(&app, &["file"])).is_empty());
    }

    #[test]
    fn an_item_of_a_disabled_or_hidden_menu_cant_be_used() {
        for kit in [Kit::Qt, Kit::Gtk3] {
            let app = App::new(kit);
            let way = entries(&app, &["file", "export"]);
            let pdf = items(&app, &window(), &way).remove(0);
            app.off.borrow_mut().insert("export");
            let now = items(&app, &window(), &way);
            assert!(now[0].disabled, "its menu can't be opened");
            let now = again(&app, &window(), &pdf, pdf.menu.as_ref().unwrap());
            assert!(now.unwrap().disabled);
            app.off.borrow_mut().clear();
            app.hidden.borrow_mut().insert("export");
            assert!(items(&app, &window(), &way).is_empty());
            assert!(again(&app, &window(), &pdf, pdf.menu.as_ref().unwrap()).is_none());
            app.hidden.borrow_mut().clear();
            app.hidden.borrow_mut().insert("save");
            let file = items(&app, &window(), &way[..1]);
            assert!(file.iter().all(|item| item.name != "Save"));
        }
    }

    #[test]
    fn an_item_that_went_or_moved_to_another_menu_is_gone() {
        for kit in [Kit::Qt, Kit::Gtk3] {
            let app = App::new(kit);
            let save = items(&app, &window(), &entries(&app, &["file"])).remove(1);
            let place = save.menu.clone().unwrap();
            assert!(again(&app, &window(), &save, &place).is_some());
            // Another menu's own `Save` is another node, and doesn't stand in for it.
            app.tree.borrow_mut().retain(|(_, child)| *child != "save");
            assert!(again(&app, &window(), &save, &place).is_none());
            let to = if kit == Kit::Qt { "editmenu" } else { "edit" };
            app.tree.borrow_mut().push((to, "save"));
            assert!(again(&app, &window(), &save, &place).is_none());
            // An entry that became another one leads nowhere.
            let new = app.control("file");
            app.names.borrow_mut().insert("file", "Tools");
            assert!(items(&app, &window(), &[Entry::of(&new)]).is_empty());
        }
    }

    #[test]
    fn items_of_one_name_are_told_apart() {
        let app = App::new(Kit::Qt);
        app.names.borrow_mut().insert("new", "Save");
        let items = items(&app, &window(), &entries(&app, &["file"]));
        assert_eq!(
            items[0].describe(),
            "menu item \"Save\" in the menu \"File\", number 1 of that name"
        );
        assert_ne!(items[0].describe(), items[1].describe());
        // In an open menu too, and the same ones once it is shut.
        for kit in [Kit::Qt, Kit::Gtk3, Kit::Gtk4] {
            let app = App::new(kit);
            app.names.borrow_mut().insert("new", "Save");
            app.press(&app.control("file")).unwrap();
            let told = |id| {
                placed(&app, &app.control(id), Vec::new())
                    .unwrap()
                    .describe()
            };
            assert!(told("new").ends_with("number 1 of that name"));
            assert!(told("save").ends_with("number 2 of that name"));
            assert!(told("export").ends_with(" in the menu \"File\""));
        }
    }

    #[test]
    fn an_item_of_an_open_menu_is_used_after_that_is_shut() {
        for kit in [Kit::Qt, Kit::Gtk3, Kit::Gtk4] {
            let app = App::new(kit);
            assert!(!is_open(&app, &Entry::of(&app.control("file"))));
            app.press(&app.control("file")).unwrap();
            assert!(is_open(&app, &Entry::of(&app.control("file"))));
            assert!(in_popup(&app, &app.control("save")));
            assert!(!in_popup(&app, &app.control("file")));
            let file = entries(&app, &["file"]);
            assert!(holds(&app, &file, &node("save")) && !holds(&app, &file, &node("button")));
            assert!(placed(&app, &app.control("button"), Vec::new()).is_none());
            assert!(placed(&app, &app.control("file"), Vec::new()).is_none());
            let save = placed(&app, &app.control("save"), Vec::new()).unwrap();
            assert_eq!(save.describe(), "menu item \"Save\" in the menu \"File\"");
            assert!(!save.in_shut_menu());
            assert!(app.close("file") && app.open.borrow().is_empty());
            let place = save.menu.as_ref().unwrap();
            let used = shut(&app, &window(), &save, place);
            assert_eq!(used.describe(), save.describe());
            if kit != Kit::Gtk4 {
                assert_eq!(used.menu.as_ref().unwrap().used, Used::Shut);
                continue;
            }
            // Only with the menu open again.
            let place = used.menu.as_ref().unwrap();
            assert_eq!(place.used, Used::Reopened);
            assert!(again(&app, &window(), &used, place).is_some());
            let found = app.reopen(&used).unwrap();
            assert_eq!(found.node, node("save"));
            assert_eq!(found.describe(), save.describe());
            assert!(app.open.borrow().contains("file") && app.done.borrow().is_empty());
        }
    }

    #[test]
    fn a_menu_in_another_is_opened_from_the_first() {
        for kit in [Kit::Qt, Kit::Gtk3, Kit::Gtk4] {
            let app = App::new(kit);
            app.open.borrow_mut().extend(["file", "export"]);
            let opened = entries(&app, &["file", "export"]);
            let mut pdf = placed(&app, &app.control("pdf"), Vec::new()).unwrap();
            let way = &pdf.menu.as_ref().unwrap().entries;
            assert_eq!(
                pdf.describe(),
                "menu item \"PDF\" in the menu \"File\" > \"Export\""
            );
            // GTK 4 shows it in the place of the first, where it has a title.
            assert_eq!(way[0].node, node("file"));
            assert!(way.iter().all(|entry| is_open(&app, entry)));
            if kit != Kit::Gtk4 {
                assert_eq!(*way, opened);
            }
            assert!(app.close("export") && app.close("file"));
            pdf.menu.as_mut().unwrap().used = Used::Reopened;
            assert_eq!(app.reopen(&pdf).unwrap().node, node("pdf"));
            // What opens a menu is used in an open one only.
            let export = Control {
                menu: Some(Place::new(opened[..1].to_vec(), Used::Open)),
                ..app.control("export")
            };
            assert!(app.close("export") && app.close("file"));
            let used = shut(&app, &window(), &export, export.menu.as_ref().unwrap());
            assert_eq!(used.menu.unwrap().used, Used::Reopened);
        }
    }

    #[test]
    fn gtk_4_names_an_open_menu_button_twice() {
        let app = App::new(Kit::Gtk4);
        let shut = Entry::of(&app.control("file"));
        app.press(&app.control("file")).unwrap();
        assert_eq!(app.control("file").name, "File File");
        // One entry, not one for the button and one for its menu, and by its own name.
        let save = placed(&app, &app.control("save"), Vec::new()).unwrap();
        assert_eq!(save.menu.as_ref().unwrap().entries, [shut]);
        assert!(
            again(
                &app,
                &window(),
                &save,
                &Place {
                    used: Used::Reopened,
                    ..save.menu.clone().unwrap()
                }
            )
            .is_some()
        );
        // An item that opened a page of it stays expanded, and isn't shown itself while the page is.
        let export = Entry::of(&app.control("export"));
        app.press(&app.control("export")).unwrap();
        let title = Entry::of(&app.control("exporttitle"));
        assert!(is_open(&app, &title) && is_open(&app, &export));
        app.on.borrow_mut().insert("exporttitle");
        assert!(app.close("file"));
        app.press(&app.control("file")).unwrap();
        assert!(app.info(&title.node).is_some() && !is_open(&app, &title));
        assert!(!present(&app, &title.node) && present(&app, &node("save")));
    }

    #[test]
    fn every_level_of_a_menu_is_named() {
        let app = App::new(Kit::Gtk4);
        let mut opened = Vec::new();
        for id in ["file", "export", "image"] {
            opened.push(Entry::of(&app.control(id)));
            app.press(&app.control(id)).unwrap();
        }
        assert!(opened.iter().all(|entry| is_open(&app, entry)));
        let mut list = app.list();
        name_menus(&app, &mut list, &opened);
        let png = list.iter().find(|c| c.name == "PNG").unwrap();
        assert_eq!(
            png.describe(),
            "menu item \"PNG\" in the menu \"File\" > \"Export\" > \"Image\""
        );
        // The button that the menu hangs at isn't in it.
        assert!(list.iter().any(|c| c.describe() == "button \"Save\""));
        // Opened again, it is the same one.
        let mut png = png.clone();
        assert!(app.close("file"));
        png.menu.as_mut().unwrap().used = Used::Reopened;
        assert_eq!(app.reopen(&png).unwrap().name, "PNG");
        assert!(app.shows("png") && !app.shows("pdf"));
        // Of menus that the person opened, the tree tells the first and the last.
        let mut list = app.list();
        name_menus(&app, &mut list, &[]);
        let png = list.iter().find(|c| c.name == "PNG").unwrap();
        assert!(
            png.describe()
                .ends_with(" in the menu \"File\" > \"Image\"")
        );
    }

    #[test]
    fn what_is_in_a_popup_of_gtk3_has_no_place() {
        let frame = [0, 0, 400, 300];
        let read = |kit: Kit, nodes: &[(&str, usize, &str, [i32; 4])]| {
            let app = App::new(kit);
            // GTK 3's popovers are children of the window, and say that they belong to the button.
            app.tree.borrow_mut().push(("button", "popover"));
            let mut walked: Vec<Info> = nodes
                .iter()
                .map(|(id, depth, role, [x, y, width, height])| Info {
                    node: node(id),
                    role: (*role).into(),
                    name: String::new(),
                    states: States(0),
                    extents: Some(Extents {
                        x: *x,
                        y: *y,
                        width: *width,
                        height: *height,
                    }),
                    depth: *depth,
                })
                .collect();
            let astray = astray(&app, &mut walked);
            let places = walked.iter().map(|info| info.extents.map(|e| e.y));
            (astray, places.collect::<Vec<_>>())
        };
        let nodes = [
            ("win", 0, "frame", frame),
            ("bar", 1, "menu bar", [0, 2, 400, 27]),
            ("file", 2, "menu", [0, 3, 60, 25]),
            ("export", 3, "menu", [0, 54, 100, 27]),
            ("pdf", 4, "menu item", [0, 5, 100, 27]),
            ("edit", 2, "menu", [60, 4, 60, 25]),
            ("button", 1, "combo box", [0, 200, 100, 30]),
            ("new", 2, "text", [0, 201, 80, 30]),
            ("save", 2, "menu", [0, 0, 100, 60]),
            ("save2", 3, "menu item", [0, 1, 100, 27]),
        ];
        let (astray, places) = read(Kit::Gtk3, &nodes);
        let f = false;
        assert_eq!(astray, [f, f, f, true, true, f, f, f, true, true]);
        // They are told where their popup hangs.
        let y = [0, 2, 3, 3, 3, 4, 200, 201, 200, 200];
        assert_eq!(places, y.map(Some));
        for kit in [Kit::Qt, Kit::Gtk4] {
            assert!(!read(kit, &nodes).0.contains(&true));
        }
        let nodes = [
            ("win", 0, "frame", frame),
            ("button", 1, "panel", [0, 200, 60, 30]),
            ("popover", 1, "panel", [0, 0, 100, 90]),
            ("new", 2, "push button", [5, 9, 90, 30]),
        ];
        let (astray, places) = read(Kit::Gtk3, &nodes);
        assert_eq!(astray, [f, f, true, true]);
        // Where the tree has the button.
        assert_eq!(places, [0, 200, 5, 5].map(Some));
        // A page's menus are the page's.
        let page = [
            ("win", 0, "frame", frame),
            ("bar", 1, "document web", frame),
            ("file", 2, "menu", [0, 3, 60, 25]),
            ("new", 3, "menu item", [0, 30, 60, 25]),
        ];
        assert!(!read(Kit::Gtk3, &page).0.contains(&true));
    }

    #[test]
    fn a_menu_opened_again_has_the_same_item_or_none() {
        let item = |app: &App| {
            app.open.borrow_mut().insert("file");
            let mut save = placed(app, &app.control("save"), Vec::new()).unwrap();
            assert!(app.close("file"));
            save.menu.as_mut().unwrap().used = Used::Reopened;
            save
        };
        let app = App::new(Kit::Gtk4);
        let save = item(&app);
        // A button of the window has the name too, and isn't taken for it.
        app.names.borrow_mut().insert("save", "Save as");
        assert_eq!(
            app.reopen(&save).unwrap_err(),
            "menu item \"Save\" is no longer there"
        );
        assert!(app.close("file"));
        app.names
            .borrow_mut()
            .extend([("save", "Save"), ("new", "Save")]);
        let two = app.reopen(&save).unwrap_err();
        assert!(two.contains("several"), "{two}");
        assert!(app.close("file"));
        app.names.borrow_mut().remove("new");
        app.off.borrow_mut().insert("save");
        assert!(app.reopen(&save).unwrap_err().contains("is disabled"));
        assert!(app.close("file"));
        app.off.borrow_mut().clear();
        app.names.borrow_mut().insert("file", "Tools");
        assert!(app.reopen(&save).unwrap_err().contains("\"File\""));
        assert!(app.done.borrow().is_empty());
    }

    #[test]
    fn a_menu_is_closed_by_its_entry_or_by_escape_and_only_when_open() {
        for kit in [Kit::Qt, Kit::Gtk3, Kit::Gtk4] {
            let app = App::new(kit);
            assert!(app.close("file"));
            assert_eq!(app.escapes.get(), 0, "nothing was open");
            app.open.borrow_mut().extend(["file", "export"]);
            assert!(app.close("file"));
            assert!(!app.shows("save"));
            // GTK 3's entry opens it only; the first Escape closes the menu in it.
            assert_eq!(app.escapes.get(), if kit == Kit::Gtk3 { 2 } else { 0 });
            assert!(app.done.borrow().is_empty());
        }
        // One that doesn't close is told, and Escape isn't sent for ever.
        let app = App::new(Kit::Qt);
        app.open.borrow_mut().insert("file");
        let entry = Entry::of(&app.control("file"));
        let escapes = Cell::new(0);
        let escape = || escapes.set(escapes.get() + 1);
        assert!(!super::close(&app, &entry, || (), escape, |_| ()));
        assert_eq!(escapes.get(), 3);
    }

    #[test]
    fn a_menu_that_stays_open_takes_the_answer_to_a_card() {
        let app = App::new(Kit::Gtk4);
        let both = entries(&app, &["file", "edit"]);
        assert_eq!(takes_keys(&app, &both), None);
        app.press(&app.control("edit")).unwrap();
        app.stuck.set(true);
        assert!(!app.close("edit"));
        assert_eq!(takes_keys(&app, &both), Some(&both[1]));
        // Firefox's don't take the keyboard.
        app.made_with.set(Some("Gecko"));
        assert_eq!(takes_keys(&app, &both), None);
    }

    #[test]
    fn a_tool_that_is_on_has_no_open_menu_for_that() {
        for kit in [Kit::Qt, Kit::Gtk3] {
            let app = App::new(kit);
            app.on.borrow_mut().insert("tool");
            // GTK's menu button is checked only while its menu is open.
            assert_eq!(
                is_open(&app, &Entry::of(&app.control("tool"))),
                kit != Kit::Qt
            );
            if kit == Kit::Qt {
                assert!(app.close("tool"));
                assert!(app.open.borrow().is_empty(), "not opened to close it");
                app.press(&app.control("tool")).unwrap();
                assert!(is_open(&app, &Entry::of(&app.control("tool"))));
                assert!(app.close("tool") && app.open.borrow().is_empty());
            }
        }
    }

    #[test]
    fn keys_that_open_menus() {
        let keys = |names: &[&str]| -> Vec<KeyCombo> {
            names.iter().map(|k| k.parse().unwrap()).collect()
        };
        for key in ["alt+f", "f10", "shift+f10", "menu"] {
            assert!(opened_by_keys(&keys(&["ctrl+a", key]), || false), "{key}");
        }
        for key in [
            "f",
            "ctrl+f",
            "alt+tab",
            "alt+1",
            "ctrl+alt+f",
            "enter",
            "f4",
        ] {
            assert!(!opened_by_keys(&keys(&[key]), || false), "{key}");
        }
        // A shell's own keys; a terminal's menus have the others.
        assert!(!opened_by_keys(&keys(&["alt+f", "alt+b"]), || true));
        assert!(opened_by_keys(&keys(&["shift+f10"]), || true));
        assert!(opened_from_focus(&keys(&["enter"])) && opened_from_focus(&keys(&["alt+down"])));
        assert!(!opened_from_focus(&keys(&["down", "tab"])));
        let can = |key: &str, from_focus| can_open(key.parse().unwrap(), false, from_focus);
        assert!(can("menu", false) && can("enter", true) && !can("enter", false));
        assert!(!can("down", true) && !can("ctrl+s", true));
    }

    #[test]
    fn each_request_has_its_own_menus() {
        let app = App::new(Kit::Qt);
        let [file, edit] = ["file", "edit"].map(|id| Entry::of(&app.control(id)));
        let at = window().address;
        let mut menus = Menus::default();
        menus.reads(Some(1), at, vec![file.clone()]);
        menus.reads(Some(2), at, vec![edit.clone()]);
        menus.reads(Some(1), at, vec![edit.clone()]);
        assert_eq!(menus.read_in(Some(1), at), Some(&[edit.clone()][..]));
        menus.read_no_more(Some(1));
        assert_eq!(menus.read_in(Some(1), at), None);
        assert!(menus.read_in(Some(2), at).is_some());
        menus.opened(Some(1), at, file.clone());
        menus.opened(Some(2), at, edit.clone());
        menus.opened(Some(1), at, edit.clone());
        menus.opened(Some(1), at, edit.clone());
        assert_eq!(menus.open_in(Some(1), at), [file.clone(), edit.clone()]);
        // The innermost goes first, and a request leaves the others' alone.
        assert_eq!(menus.take_opened(Some(1)), [(at, edit.clone()), (at, file)]);
        assert!(menus.take_opened(Some(1)).is_empty());
        assert_eq!(menus.take_opened(Some(2)), [(at, edit)]);
        menus.opened_loose(Some(1), at, true, false);
        assert!(menus.take_loose(Some(2)).is_empty());
        assert_eq!(menus.take_loose(Some(1)), [at]);
    }

    #[test]
    fn a_menu_is_left_to_the_person_when_it_is_the_last_thing_done() {
        let app = App::new(Kit::Qt);
        let file = Entry::of(&app.control("file"));
        let (at, other) = (window().address, Address(0x77));
        let mut menus = Menus::default();
        menus.did(Some(1), true);
        menus.did(Some(2), true);
        menus.did(Some(2), false);
        assert!(!menus.over(Some(2)) && menus.over(Some(1)));
        assert!(!menus.over(Some(1)), "a later request of that number");
        for followed in [false, true] {
            menus.opened(Some(1), at, file.clone());
            menus.opened_loose(Some(1), at, false, false);
            menus.opened_loose(Some(1), other, true, false);
            menus.leave(Some(1), at, followed);
            // Only what is in another window is shut now.
            assert!(menus.take_opened(Some(1)).is_empty());
            assert_eq!(menus.take_loose(Some(1)), [other]);
            assert_eq!(menus.none_open(), !followed);
        }
        assert_eq!(menus.windows(), [at, at]);
    }

    #[test]
    fn what_a_request_opened_can_outlast_it() {
        let app = App::new(Kit::Qt);
        let at = window().address;
        let (file, edit) = (app.control("file"), app.control("edit"));
        let (file, edit) = (Entry::of(&file), Entry::of(&edit));
        let mut menus = Menus::default();
        menus.opened(Some(1), at, file.clone());
        menus.opened_loose(Some(1), at, false, false);
        menus.opened(Some(2), at, edit.clone());
        menus.outlast(1);
        assert!(menus.take_opened(Some(1)).is_empty() && menus.take_loose(Some(1)).is_empty());
        assert_eq!(menus.take_opened(None), [(at, file)]);
        assert_eq!(menus.take_loose(None), [at]);
        assert_eq!(menus.take_opened(Some(2)), [(at, edit)]);
    }

    /// An application of GTK 3 with a window and what it shows beside that: its nodes with the one each is in,
    /// its role, name and states.
    struct Beside(Vec<(&'static str, &'static str, &'static str, &'static str, bool)>);

    impl Tree for Beside {
        fn info(&self, node: &Node) -> Option<Info> {
            let (id, _, role, name, shows) =
                self.0.iter().find(|n| super::tests::node(n.0) == *node)?;
            let states = if *shows {
                States(1u64 << States::SHOWING)
            } else {
                States(0)
            };
            Some(Info {
                node: super::tests::node(id),
                role: (*role).into(),
                name: (*name).into(),
                states,
                extents: Some(Extents {
                    x: 0,
                    y: 4,
                    width: 90,
                    height: 20,
                }),
                depth: 0,
            })
        }

        fn children(&self, node: &Node) -> Vec<Node> {
            let its = self.0.iter().filter(|n| super::tests::node(n.1) == *node);
            its.map(|n| super::tests::node(n.0)).collect()
        }

        fn parent(&self, node: &Node) -> Option<Node> {
            let its = self.0.iter().find(|n| super::tests::node(n.0) == *node)?;
            Some(super::tests::node(its.1))
        }

        fn actions(&self, _: &Node) -> Vec<String> {
            Vec::new()
        }

        fn toolkit(&self, _: &Node) -> Option<String> {
            Some("gtk".into())
        }

        fn toolkit_version(&self, _: &Node) -> Option<String> {
            Some("3.24.52".into())
        }
    }

    #[test]
    fn a_window_not_read_to_its_end_may_have_a_popup_where_places_are_rough() {
        for exact in [true, false] {
            assert!(may_cover(Some(true), || exact) && !may_cover(Some(false), || exact));
            assert_eq!(may_cover(None, || exact), !exact);
        }
    }

    #[test]
    fn only_gtk_4_tells_places_roughly() {
        let win = super::tests::node("win");
        assert!(!exact_places(&App::new(Kit::Gtk4), &win));
        assert!(exact_places(&App::new(Kit::Gtk3), &win));
        assert!(exact_places(&App::new(Kit::Qt), &win));
        for kit in ["Gecko", "Chromium"] {
            let app = App::new(Kit::Gtk4);
            app.made_with.set(Some(kit));
            assert!(exact_places(&app, &win));
        }
    }

    #[test]
    fn gtk_3_is_told_from_4_by_what_it_calls_itself() {
        let (three, four) = (App::new(Kit::Gtk3), App::new(Kit::Gtk4));
        let win = super::tests::node("win");
        assert!(shares_keys(&three, &win) && !places_popups(&three, &win));
        assert!(!shares_keys(&four, &win) && places_popups(&four, &win));
        // GTK 4 is always asked what has the focus by putting the keyboard on it, GTK 3 only in doubt.
        assert!(tells_with_keyboard(&four, &win) && !tells_with_keyboard(&three, &win));
        assert!(!tells_if_asked(&four, &win) && tells_if_asked(&three, &win));
        for kit in [Kit::Qt, Kit::Gtk3] {
            let app = App::new(kit);
            // One made as Chromium is.
            app.made_with
                .set(matches!(kit, Kit::Gtk3).then_some("Chromium"));
            assert!(!tells_with_keyboard(&app, &win) && !tells_if_asked(&app, &win));
        }
        assert!(!shares_keys(&App::new(Kit::Qt), &win));
    }

    #[test]
    fn a_letter_in_a_field_of_a_gtk_4_menu_may_use_an_item() {
        for (kit, uses) in [(Kit::Gtk4, true), (Kit::Gtk3, false), (Kit::Qt, false)] {
            let mut app = App::new(kit);
            app.parts.insert("field", ("text", "Name"));
            app.parts.insert("other", ("text", "Street"));
            app.parts.insert("form", ("menu", ""));
            app.parts.insert("alone", ("text", "Search"));
            let menu = match kit {
                Kit::Gtk4 => "mainitems",
                Kit::Gtk3 => "file",
                Kit::Qt => "filemenu",
            };
            let fields = [
                (menu, "field"),
                ("win", "other"),
                ("win", "form"),
                ("form", "alone"),
            ];
            app.tree.borrow_mut().extend(fields);
            app.open.borrow_mut().insert("file");
            assert_eq!(letters_use_items(&app, &node("field")), uses);
            assert!(!letters_use_items(&app, &node("other")));
            // A menu that has fields alone.
            assert!(!letters_use_items(&app, &node("alone")));
        }
    }

    #[test]
    fn a_field_deep_in_a_window_is_in_no_menu() {
        let uses = |boxes| {
            let mut app = App::new(Kit::Gtk4);
            let mut above = "win";
            for n in 0..boxes {
                let within: &'static str = format!("box{n}").leak();
                app.parts.insert(within, ("panel", ""));
                app.tree.borrow_mut().push((above, within));
                above = within;
            }
            app.parts.insert("deep", ("text", "Name"));
            app.tree.borrow_mut().push((above, "deep"));
            letters_use_items(&app, &node("deep"))
        };
        assert!(!uses(MAX_ANCESTORS - 1));
        // Deeper than is looked: it can't be told.
        assert!(uses(MAX_ANCESTORS));
    }

    /// An application that doesn't answer one question, about one node.
    struct Silent(App, &'static str, &'static str);

    impl Silent {
        fn told<T>(&self, asked: &str, node: &Node, answer: T) -> Option<T> {
            (self.1 != asked || super::tests::node(self.2) != *node).then_some(answer)
        }
    }

    impl Tree for Silent {
        fn info(&self, node: &Node) -> Option<Info> {
            self.told("info", node, self.0.info(node))?
        }

        fn children(&self, node: &Node) -> Vec<Node> {
            self.children_told(node).unwrap_or_default()
        }

        fn children_told(&self, node: &Node) -> Option<Vec<Node>> {
            self.told("children", node, self.0.children(node))
        }

        fn parent(&self, node: &Node) -> Option<Node> {
            self.told("parent", node, self.0.parent(node))?
        }

        fn actions(&self, node: &Node) -> Vec<String> {
            self.0.actions(node)
        }

        fn toolkit(&self, node: &Node) -> Option<String> {
            self.told("toolkit", node, self.0.toolkit(node))?
        }

        fn toolkit_version(&self, node: &Node) -> Option<String> {
            self.told("version", node, self.0.toolkit_version(node))?
        }
    }

    #[test]
    fn a_letter_may_use_an_item_where_the_application_does_not_answer() {
        let uses = |field: &'static str, asked, of| {
            let mut app = App::new(Kit::Gtk4);
            app.parts.insert("field", ("text", "Name"));
            app.parts.insert("other", ("text", "Street"));
            app.parts.insert("form", ("menu", ""));
            app.parts.insert("alone", ("text", "Search"));
            let fields = [
                ("mainitems", "field"),
                ("win", "other"),
                ("win", "form"),
                ("form", "alone"),
            ];
            app.tree.borrow_mut().extend(fields);
            app.open.borrow_mut().insert("file");
            letters_use_items(&Silent(app, asked, of), &node(field))
        };
        for asked in ["toolkit", "version", "parent"] {
            assert!(uses("field", asked, "field"), "{asked}");
        }
        assert!(uses("field", "info", "mainitems"));
        // Not known to be in no menu.
        assert!(uses("other", "parent", "other"));
        assert!(uses("other", "info", "win"));
        // Nor that the menu has no items.
        assert!(uses("alone", "children", "form"));
        assert!(uses("alone", "children", "alone"));
        assert!(uses("alone", "info", "alone"));
        // In a window's own field, whatever the application is made with.
        for asked in ["toolkit", "version", "nothing"] {
            assert!(!uses("other", asked, "other"), "{asked}");
            assert!(!uses("alone", asked, "alone"), "{asked}");
        }
    }

    #[test]
    fn a_gtk_3_button_with_a_menu_under_it_opens_that() {
        // Seen of a menu button: nothing says so but the menu in it, which is called an item.
        let app = |open| {
            Beside(vec![
                ("win", "app", "frame", "Notes", true),
                ("more", "win", "toggle button", "More", true),
                ("menu", "more", "menu item", "", open),
                ("rename", "menu", "menu item", "Rename", open),
                ("save", "win", "push button", "Save", true),
            ])
        };
        let control = |tree: &Beside, id: &str| {
            Control::of(&tree.info(&super::tests::node(id)).unwrap(), [0; 4])
        };
        let shut = app(false);
        let more = control(&shut, "more");
        assert!(opens(&shut, &more) && !is_open(&shut, &Entry::of(&more)));
        assert!(is_open(&app(true), &Entry::of(&more)));
        assert_eq!(inside(&shut, &more.node), [super::tests::node("rename")]);
        // Another may open one that nobody knows of before.
        let save = control(&shut, "save");
        assert!(!opens(&shut, &save));
        assert!(may_open_unsaid(Some(&save)) && may_open_unsaid(None));
        assert!(!may_open_unsaid(Some(&control(&shut, "rename"))));
    }

    #[test]
    fn a_context_menu_that_stands_beside_the_window_is_found() {
        let window_only = vec![("win", "app", "frame", "Notes", true)];
        let root = super::tests::node("app");
        assert!(apart(&Beside(window_only.clone()), &root).is_empty());
        let mut with_menu = window_only.clone();
        with_menu.extend([
            ("popup", "app", "window", "", true),
            ("menu", "popup", "menu", "", true),
            ("cut", "menu", "menu item", "Cut", true),
            ("remove", "menu", "menu item", "Remove all", true),
            ("hidden", "menu", "menu item", "Redo", false),
        ]);
        let app = Beside(with_menu);
        let found = apart(&app, &root);
        assert_eq!(found, [super::tests::node("popup")]);
        let items = context_items(&app, &window(), &found);
        let names: Vec<&str> = items.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, ["Cut", "Remove all"]);
        // Used by their numbers alone.
        assert!(items.iter().all(|item| item.astray && !item.has_place()));
        assert!(is_menu(&app, &found[0]));
        // Enter uses the one that is selected, as long as it shows.
        let item = |states: &[u32], name: &str| Info {
            node: super::tests::node("cut"),
            role: "menu item".into(),
            name: name.into(),
            states: States(states.iter().map(|bit| 1u64 << bit).sum()),
            extents: None,
            depth: 0,
        };
        for on in [States::SELECTED, States::FOCUSED] {
            assert!(highlighted(&app, &item(&[on, States::SHOWING], "Cut")));
            assert!(!highlighted(&app, &item(&[on], "Cut")));
            assert!(!highlighted(&app, &item(&[on, States::SHOWING], "")));
        }
        assert!(!highlighted(&app, &item(&[States::SHOWING], "Cut")));
        // One that is shut stays in the tree of some applications.
        let mut shut = window_only.clone();
        shut.push(("popup", "app", "window", "", false));
        assert!(apart(&Beside(shut), &root).is_empty());
        // A list of completions is no menu, and lies over the window as well.
        let mut list = window_only;
        list.extend([
            ("popup", "app", "window", "", true),
            ("table", "popup", "tree table", "", true),
        ]);
        let app = Beside(list);
        let found = apart(&app, &root);
        assert_eq!(found.len(), 1);
        assert!(!is_menu(&app, &found[0]));
        assert!(context_items(&app, &window(), &found).is_empty());
    }

    #[test]
    fn a_window_that_isnt_read_to_its_end_may_have_a_popup() {
        let app = App::new(Kit::Gtk3);
        let walked = |nodes: &[(&str, usize, &str)]| -> Vec<Info> {
            let info = |(id, depth, role): &(&str, usize, &str)| Info {
                node: node(id),
                role: (*role).into(),
                name: String::new(),
                states: States(0),
                extents: None,
                depth: *depth,
            };
            nodes.iter().map(info).collect()
        };
        let kinds = |lists| Kinds {
            lists,
            popovers: false,
        };
        let mut nodes = vec![
            ("win", 0, "frame"),
            ("bar", 1, "menu bar"),
            ("file", 2, "menu"),
        ];
        let shut = walked(&nodes);
        assert_eq!(shows_popup(&app, &shut, false, kinds(true)), Some(false));
        assert_eq!(shows_popup(&app, &shut, true, kinds(true)), None);
        assert_eq!(shows_popup(&app, &[], false, kinds(true)), None);
        nodes.push(("new", 3, "menu item"));
        // One that was found is there, whatever follows.
        for cut_short in [false, true] {
            let open = shows_popup(&app, &walked(&nodes), cut_short, kinds(false));
            assert_eq!(open, Some(true));
        }
        // Qt has the list of a combo box in the tree when it is shut too.
        let list = walked(&[
            ("win", 0, "frame"),
            ("button", 1, "combo box"),
            ("new", 2, "list"),
        ]);
        assert_eq!(shows_popup(&app, &list, false, kinds(true)), Some(true));
        assert_eq!(shows_popup(&app, &list, false, kinds(false)), Some(false));
    }

    #[test]
    fn a_menu_that_shut_by_itself_is_forgotten() {
        let app = App::new(Kit::Qt);
        let [file, edit] = ["file", "edit"].map(|id| Entry::of(&app.control(id)));
        let at = window().address;
        let mut menus = Menus::default();
        let context = Cell::new(Some(false));
        let look = |menus: &mut Menus, now| {
            menus.forget_shut(now, |entry| is_open(&app, entry), |_| context.get());
        };
        menus.opened(Some(1), at, file.clone());
        menus.opened(Some(1), at, edit.clone());
        menus.opened_loose(Some(1), at, true, false);
        // Neither has come up yet.
        look(&mut menus, Instant::now());
        assert_eq!(menus.open_in(Some(1), at), [file.clone(), edit.clone()]);
        let later = Instant::now() + OPENS_WITHIN;
        app.press(&app.control("file")).unwrap();
        look(&mut menus, later);
        assert_eq!(menus.open_in(Some(1), at), std::slice::from_ref(&file));
        // The person shuts it, and opens it for themselves.
        app.escape();
        look(&mut menus, later);
        app.press(&app.control("file")).unwrap();
        assert!(menus.take_opened(Some(1)).is_empty());
        // What a key opened comes a moment after it. If none did, one that opens later is theirs.
        assert!(menus.none_open());
        context.set(Some(true));
        menus.opened_loose(Some(1), at, true, false);
        let later = Instant::now() + OPENS_WITHIN;
        look(&mut menus, later);
        assert!(menus.none_open());
        menus.opened_loose(Some(1), at, true, false);
        menus.seen(Some(1), at);
        look(&mut menus, later);
        assert_eq!(menus.windows(), [at]);
        // Its application is busy: it isn't known to have shut.
        context.set(None);
        look(&mut menus, later);
        assert_eq!(menus.windows(), [at]);
        context.set(Some(false));
        look(&mut menus, later);
        assert!(menus.none_open());
        // So is one whose item was used.
        menus.opened(Some(1), at, file.clone());
        menus.opened(Some(1), at, edit.clone());
        menus.used_up(&[file]);
        assert_eq!(menus.take_opened(Some(1)), [(at, edit)]);
        menus.opened_loose(Some(1), at, true, false);
        menus.used_up_loose(at);
        assert!(menus.none_open());
    }

    #[test]
    fn a_menu_the_person_opens_after_the_agents_is_theirs() {
        let app = App::new(Kit::Qt);
        let file = Entry::of(&app.control("file"));
        let at = window().address;
        let mut menus = Menus::default();
        menus.opened(Some(1), at, file);
        let own = |menus: &Menus| {
            let mut opened = menus.open_in(Some(1), at).into_iter();
            opened.any(|entry| is_open(&app, &entry))
        };
        app.press(&app.control("file")).unwrap();
        assert!(own(&menus));
        // Theirs shuts it, a moment later: it is noted still.
        app.escape();
        app.press(&app.control("edit")).unwrap();
        assert!(!own(&menus) && !menus.none_open());
        // Hyprland knows of one that a click opened, but not of one opened with a key.
        menus.opened_loose(Some(1), at, true, false);
        assert!(menus.loose_by_key(Some(1), at) && !menus.loose_by_key(Some(2), at));
        menus.opened_loose(Some(1), at, false, false);
        assert!(!menus.loose_by_key(Some(1), at) && !menus.stood(at));
    }

    #[test]
    fn what_stands_open_in_a_window_is_taken_from_all_requests() {
        let app = App::new(Kit::Qt);
        let [file, edit] = ["file", "edit"].map(|id| Entry::of(&app.control(id)));
        let (at, other) = (window().address, "0x2".parse().unwrap());
        let mut menus = Menus::default();
        assert!(menus.windows().is_empty());
        menus.opened(Some(1), at, file.clone());
        menus.opened(Some(2), other, file.clone());
        menus.opened(Some(2), at, edit.clone());
        menus.opened_loose(Some(2), other, false, false);
        assert_eq!(menus.windows(), [at, other, at, other]);
        let (opened, loose) = menus.take_in(&[at]);
        assert_eq!(opened, [(Some(2), at, edit), (Some(1), at, file.clone())]);
        assert!(loose.is_empty());
        assert_eq!(
            menus.take_in(&[other]),
            (vec![(Some(2), other, file)], vec![other])
        );
        assert!(menus.windows().is_empty());
    }
}
