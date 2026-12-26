//! What can be clicked at a place of a window, by its accessibility tree.
//!
//! Only what a thing is, where it is and whether it is on is asked for, never what it is called.

use std::time::Duration;

use skyarch_a11y::{A11y, Extents, Node, Result, States};

/// Left edge, top edge, width and height, in the window.
pub type Place = [i32; 4];

/// How far up from the deepest thing at a place a control is looked for: a button's label lies in a box in it.
const UP: usize = 8;
/// How far, in pixels, GTK 4 may have a control up and left of where it is drawn, and the other way round.
const OFF: (i32, i32) = (56, 14);
/// How much smaller than a control the part of it that changes under the pointer may be (the round × in a header
/// bar), and how much larger (a shadow).
const SMALLER: i32 = 14;
const LARGER: i32 = 8;
/// Where a control drawn at a place may be in GTK 4's tree, the likely ones first.
const TRIES: [i32; 5] = [0, 6, 13, 22, 33];
/// How many shifts are kept, and how many different ones are tried.
const KEPT: usize = 64;
/// How long Chromium has to find out what is at a place of a page.
const PAGE_FINDS: Duration = Duration::from_millis(12);
/// How many places of things are asked for, at most, to find one in Chromium's own window.
const MOST_SEARCHED: usize = 120;
/// The role of a page.
const PAGE: &str = "document web";
const TRIED: usize = 4;

/// The parts of the tree that are asked for, so that the tests can have one of their own.
pub trait Tree {
    fn deepest(&self, frame: &Node, x: i32, y: i32) -> Result<Option<Node>>;
    fn role(&self, node: &Node) -> Result<(String, States)>;
    fn place(&self, node: &Node) -> Result<Extents>;
    fn parent(&self, node: &Node) -> Result<Option<Node>>;
    fn children(&self, node: &Node) -> Result<Vec<Node>>;
    /// Whether a click is its first action.
    fn clicks(&self, node: &Node) -> bool;
}

impl Tree for A11y {
    fn deepest(&self, frame: &Node, x: i32, y: i32) -> Result<Option<Node>> {
        self.deepest_at_point(frame, x, y)
    }

    fn role(&self, node: &Node) -> Result<(String, States)> {
        self.role_and_states(node)
    }

    fn place(&self, node: &Node) -> Result<Extents> {
        self.extents(node)
    }

    fn parent(&self, node: &Node) -> Result<Option<Node>> {
        A11y::parent(self, node)
    }

    fn children(&self, node: &Node) -> Result<Vec<Node>> {
        A11y::children(self, node)
    }

    fn clicks(&self, node: &Node) -> bool {
        self.actions(node).is_ok_and(|actions| {
            actions.first().is_some_and(|action| {
                ["click", "press", "activate", "jump"]
                    .contains(&action.name.to_ascii_lowercase().as_str())
            })
        })
    }
}

fn place(tree: &impl Tree, node: &Node) -> Result<Place> {
    let Extents {
        x,
        y,
        width,
        height,
    } = tree.place(node)?;
    Ok([x, y, width, height])
}

/// What the tree has of a control.
#[derive(Debug, PartialEq)]
struct Control {
    node: Node,
    place: Place,
}

/// What an application is made with, as far as it matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toolkit {
    Gtk4,
    Chromium,
    Other,
}

/// How a control is found in one window.
#[derive(Debug)]
pub enum Finder {
    /// Its application tells exactly where things are.
    Exact(Node),
    /// So does one made with Chromium, but what it says is at a place may be something else that lies there too.
    Chromium(Node),
    /// It is made with GTK 4, which doesn't: what lies in something with a border or padding is told too far up and left, by a sum
    /// that the tree doesn't have. But such an application draws a control anew when the pointer comes into it, and
    /// where it does is exact. So a control counts where one of its size is close by in the tree.
    Rough {
        frame: Node,
        /// How far the children of these are off: the same for all that lie in one.
        shifts: Vec<(Node, [i32; 2])>,
    },
}

impl Finder {
    /// For the window `frame` of an application made with `toolkit`.
    pub fn new(frame: Node, toolkit: Toolkit) -> Finder {
        match toolkit {
            Toolkit::Other => Finder::Exact(frame),
            Toolkit::Chromium => Finder::Chromium(frame),
            Toolkit::Gtk4 => Finder::Rough {
                frame,
                shifts: Vec::new(),
            },
        }
    }

    /// The control at `at`, where the application drew `drawn` anew as the pointer came: its true place.
    pub fn find(
        &mut self,
        tree: &impl Tree,
        at: [i32; 2],
        drawn: &[Place],
    ) -> Result<Option<Place>> {
        match self {
            Finder::Exact(frame) => Ok(control(tree, frame, at, false)?
                .map(|control| control.place)
                .filter(|place| holds(place, at))),
            Finder::Chromium(frame) => in_chromium(tree, frame, at),
            Finder::Rough { frame, shifts } => {
                for drawn in drawn {
                    if let Some((control, place)) = drawn_there(tree, frame, at, drawn)? {
                        keep(tree, shifts, &control, &place);
                        return Ok(Some(place));
                    }
                }
                beside_known(tree, frame, shifts, at)
            }
        }
    }
}

/// The control at `at` in a window of Chromium's.
///
/// Of its toolbar and tabs it often names a panel that lies over them unseen, so they are looked for by their
/// places. On a page it answers at once with what it knew, and finds out only then: it is asked again.
fn in_chromium(tree: &impl Tree, frame: &Node, at: [i32; 2]) -> Result<Option<Place>> {
    for again in [true, false] {
        let deepest = tree.deepest(frame, at[0], at[1])?;
        let found = climb(tree, frame, deepest, false, &mut Vec::new())?;
        if let Climbed::Control(control) = found {
            let place = control.map(|control| control.place);
            return Ok(place.filter(|place| holds(place, at)));
        }
        if matches!(found, Climbed::Off(_)) {
            return Ok(None);
        }
        if found != Climbed::Page {
            return search(tree, frame, at);
        }
        if again {
            std::thread::sleep(PAGE_FINDS);
        }
    }
    Ok(None)
}

/// The control at `at` below `frame` by the places alone, the one that comes last where several lie there.
fn search(tree: &impl Tree, frame: &Node, at: [i32; 2]) -> Result<Option<Place>> {
    let mut open = vec![frame.clone()];
    let mut left = MOST_SEARCHED;
    while let Some(node) = open.pop() {
        let mut inside = Vec::new();
        for child in tree.children(&node)? {
            if left == 0 {
                return Ok(None);
            }
            left -= 1;
            let Ok(Extents {
                x,
                y,
                width,
                height,
            }) = tree.place(&child)
            else {
                continue;
            };
            let place = [x, y, width, height];
            if holds(&place, at) {
                inside.push((child, place));
            }
        }
        for (child, place) in inside {
            let (role, states) = tree.role(&child)?;
            if !states.has(States::SHOWING) || role == PAGE {
                continue;
            }
            if is_clicked(&role) {
                // A tab holds its own ×, which has the hand too.
                return Ok((!states.disabled()).then_some(place));
            }
            open.push(child);
        }
    }
    Ok(None)
}

/// The control in GTK 4's tree that was drawn at `drawn`, and all of its place.
fn drawn_there(
    tree: &impl Tree,
    frame: &Node,
    at: [i32; 2],
    drawn: &Place,
) -> Result<Option<(Control, Place)>> {
    let middle = [drawn[0] + drawn[2] / 2, drawn[1] + drawn[3] / 2];
    let mut seen = Vec::new();
    for from in [middle, at] {
        for off in TRIES {
            let deepest = tree.deepest(frame, from[0] - off, from[1] - off)?;
            let fitting = |told: &Place| fits(told, drawn).or_else(|| fits_half(told, drawn, at));
            let control = match climb(tree, frame, deepest, true, &mut seen)? {
                Climbed::Control(Some(control)) => control,
                // It may be this one, so rather no hand than one of its neighbour.
                Climbed::Off(told) if fitting(&told).is_some() => return Ok(None),
                _ => continue,
            };
            let place = fitting(&control.place);
            if let Some(place) = place.filter(|place| holds(place, at)) {
                return Ok(Some((control, place)));
            }
            if let Some(found) = in_drawn(tree, frame, at, drawn, &control)? {
                return Ok(Some(found));
            }
        }
        // Of one control the middle is enough.
        if drawn[2] <= drawn[3] * 2 && drawn[3] <= drawn[2] * 2 {
            break;
        }
    }
    Ok(None)
}

/// The same where `drawn` is two that touch, the one with the pointer now and the one it came from: rows or tabs,
/// alike in one direction.
fn fits_half(told: &Place, drawn: &Place, at: [i32; 2]) -> Option<Place> {
    let [_, _, width, height] = *told;
    let along = [0, 1].into_iter().find(|&i| {
        let across = 1 - i;
        drawn[across + 2] == told[across + 2] && drawn[i + 2] > told[i + 2] + LARGER
    })?;
    let mut one = [drawn[0], drawn[1], width, height];
    if !holds(&one, at) {
        one[along] += drawn[along + 2] - told[along + 2];
    }
    fits(told, &one).filter(|one| holds(one, at))
}

/// The control at `at` if what was drawn is several side by side that `beside` is one of, as the two
/// halves of a button with a menu: they fill what holds them, so they are off as that is.
fn in_drawn(
    tree: &impl Tree,
    frame: &Node,
    at: [i32; 2],
    drawn: &Place,
    beside: &Control,
) -> Result<Option<(Control, Place)>> {
    if beside.place[3] != drawn[3] || beside.place[2] >= drawn[2] {
        return Ok(None);
    }
    let Some(holder) = tree.parent(&beside.node)?.filter(|node| node != frame) else {
        return Ok(None);
    };
    let Extents {
        x,
        y,
        width,
        height,
    } = tree.place(&holder)?;
    if [width, height] != drawn[2..] || fits(&[x, y, width, height], drawn).is_none() {
        return Ok(None);
    }
    let shift = [drawn[0] - x, drawn[1] - y];
    let there = [at[0] - shift[0], at[1] - shift[1]];
    Ok(control(tree, frame, there, true)?
        .filter(|control| control.place[3] == drawn[3])
        .map(|control| {
            let [x, y, width, height] = control.place;
            (control, [x + shift[0], y + shift[1], width, height])
        })
        .filter(|(_, place)| holds(place, at)))
}

/// Where a control that the tree has at `told` is, if what was drawn at `drawn` is it.
fn fits(told: &Place, drawn: &Place) -> Option<Place> {
    let [_, _, width, height] = *told;
    let near = |place: Place| {
        let off = |i: usize| (-OFF.1..=OFF.0).contains(&(place[i] - told[i]));
        (off(0) && off(1)).then_some(place)
    };
    let alike = |drawn: i32, told: i32| (-SMALLER..=LARGER).contains(&(drawn - told));
    if alike(drawn[2], width) && alike(drawn[3], height) {
        // Around the same middle.
        let edge = |i: usize| drawn[i] + (drawn[i + 2] - told[i + 2]).div_euclid(2);
        return near([edge(0), edge(1), width, height]);
    }
    None
}

/// The control at `at` if the tree has it in the same parent as one whose shift is known.
fn beside_known(
    tree: &impl Tree,
    frame: &Node,
    shifts: &[(Node, [i32; 2])],
    at: [i32; 2],
) -> Result<Option<Place>> {
    let mut tried: Vec<[i32; 2]> = Vec::new();
    for (_, shift) in shifts.iter().rev() {
        if tried.contains(shift) {
            continue;
        }
        if tried.len() == TRIED {
            break;
        }
        tried.push(*shift);
        let there = [at[0] - shift[0], at[1] - shift[1]];
        let Some(control) = control(tree, frame, there, true)? else {
            continue;
        };
        let parent = tree.parent(&control.node)?;
        let known = shifts
            .iter()
            .any(|(node, s)| Some(node) == parent.as_ref() && s == shift);
        if known && holds(&control.place, there) {
            let [x, y, width, height] = control.place;
            return Ok(Some([x + shift[0], y + shift[1], width, height]));
        }
    }
    Ok(None)
}

fn keep(tree: &impl Tree, shifts: &mut Vec<(Node, [i32; 2])>, control: &Control, place: &Place) {
    // Without it the next one is found by what is drawn, too.
    let Ok(Some(parent)) = tree.parent(&control.node) else {
        return;
    };
    let shift = [0, 1].map(|i| place[i] - control.place[i]);
    shifts.retain(|(node, _)| *node != parent);
    if shifts.len() == KEPT {
        shifts.remove(0);
    }
    shifts.push((parent, shift));
}

/// The innermost control at a place of the tree, if it is on.
fn control(tree: &impl Tree, frame: &Node, at: [i32; 2], gtk4: bool) -> Result<Option<Control>> {
    let deepest = tree.deepest(frame, at[0], at[1])?;
    Ok(match climb(tree, frame, deepest, gtk4, &mut Vec::new())? {
        Climbed::Control(control) => control,
        Climbed::Off(_) | Climbed::Page | Climbed::Nothing => None,
    })
}

/// What something in the tree lies in.
#[derive(Debug, PartialEq)]
enum Climbed {
    /// A control; none if it is text, or an open menu.
    Control(Option<Control>),
    /// A control that is off, and its place.
    Off(Place),
    /// A web page, and no control on it.
    Page,
    Nothing,
}

/// What `from` lies in, up to what is in `seen` already, which is no control that is looked for.
fn climb(
    tree: &impl Tree,
    frame: &Node,
    from: Option<Node>,
    gtk4: bool,
    seen: &mut Vec<Node>,
) -> Result<Climbed> {
    let mut node = from;
    for _ in 0..UP {
        let Some(this) = node.filter(|n| n != frame && !n.is_app_root() && !seen.contains(n))
        else {
            return Ok(Climbed::Nothing);
        };
        seen.push(this.clone());
        let (role, states) = tree.role(&this)?;
        if role == PAGE {
            return Ok(Climbed::Page);
        }
        // Text is for the text pointer, if its application has one there. Then it says so.
        if states.has(States::EDITABLE) {
            return Ok(Climbed::Control(None));
        }
        // A row of a list is one only if a click does something. GTK 4 doesn't say, but such a row alone
        // changes under the pointer.
        if is_clicked(&role) || (is_row(&role) && (gtk4 || tree.clicks(&this))) {
            let place = place(tree, &this)?;
            if states.disabled() {
                return Ok(Climbed::Off(place));
            }
            return Ok(Climbed::Control(Some(Control { node: this, place })));
        }
        let parent = tree.parent(&this)?;
        // An entry of a menu bar is called so, but the whole of an open menu too.
        if role == "menu" {
            let bar = match parent.as_ref().filter(|node| *node != frame) {
                Some(parent) => tree.role(parent)?.0,
                None => String::new(),
            };
            if !matches!(bar.as_str(), "menu bar" | "menu") || states.disabled() {
                return Ok(Climbed::Control(None));
            }
            let place = place(tree, &this)?;
            return Ok(Climbed::Control(Some(Control { node: this, place })));
        }
        node = parent;
    }
    Ok(Climbed::Nothing)
}

fn is_clicked(role: &str) -> bool {
    matches!(
        role,
        "button"
            | "push button"
            | "push button menu"
            | "button menu"
            | "menu button"
            | "toggle button"
            | "switch"
            | "link"
            | "check box"
            | "radio button"
            | "combo box"
            | "page tab"
            | "menu item"
            | "check menu item"
            | "radio menu item"
    )
}

fn is_row(role: &str) -> bool {
    matches!(role, "list item" | "tree item")
}

fn holds([x, y, width, height]: &Place, at: [i32; 2]) -> bool {
    (*x..x + width).contains(&at[0]) && (*y..y + height).contains(&at[1])
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// A tree of things with their parent, role, place as told, and whether they are on.
    struct Made {
        things: Vec<(usize, &'static str, Place, bool)>,
        asked: Cell<usize>,
        /// The rows whose first action is a click.
        clicked: Vec<usize>,
    }

    fn node(i: usize) -> Node {
        Node::new(":1.7", &format!("/n/{i}")).unwrap()
    }

    fn number(node: &Node) -> usize {
        node.path.as_str()[3..].parse().unwrap()
    }

    impl Made {
        /// The first is the window.
        fn new(things: &[(usize, &'static str, Place)]) -> Made {
            Made {
                things: things
                    .iter()
                    .map(|(p, r, at)| (*p, *r, *at, true))
                    .collect(),
                asked: Cell::default(),
                clicked: Vec::new(),
            }
        }
    }

    impl Tree for Made {
        fn deepest(&self, _: &Node, x: i32, y: i32) -> Result<Option<Node>> {
            self.asked.set(self.asked.get() + 1);
            // What comes later lies in what comes before.
            let there = self
                .things
                .iter()
                .rposition(|(.., at, _)| holds(at, [x, y]));
            Ok(there.map(node))
        }

        fn role(&self, node: &Node) -> Result<(String, States)> {
            let (_, role, _, on) = self.things[number(node)];
            let mut states = States::default();
            states.0 |= 1 << States::SHOWING;
            if on {
                states.0 |= 1 << States::SENSITIVE;
            }
            if role == "text" {
                states.0 |= 1 << States::EDITABLE;
            }
            Ok((role.to_owned(), states))
        }

        fn place(&self, node: &Node) -> Result<Extents> {
            let [x, y, width, height] = self.things[number(node)].2;
            Ok(Extents {
                x,
                y,
                width,
                height,
            })
        }

        fn parent(&self, of: &Node) -> Result<Option<Node>> {
            let i = number(of);
            Ok((i > 0).then(|| node(self.things[i].0)))
        }

        fn children(&self, of: &Node) -> Result<Vec<Node>> {
            let of = number(of);
            let all = 1..self.things.len();
            Ok(all.filter(|i| self.things[*i].0 == of).map(node).collect())
        }

        fn clicks(&self, node: &Node) -> bool {
            self.clicked.contains(&number(node))
        }
    }

    fn exact(tree: &Made, at: [i32; 2]) -> Option<Place> {
        Finder::new(node(0), Toolkit::Other)
            .find(tree, at, &[])
            .unwrap()
    }

    const WINDOW: (usize, &str, Place) = (0, "window", [0, 0, 800, 600]);

    #[test]
    fn a_label_in_a_button_is_the_button() {
        let mut tree = Made::new(&[
            WINDOW,
            (0, "button", [100, 10, 80, 30]),
            (1, "panel", [104, 14, 70, 22]),
            (2, "label", [110, 16, 50, 18]),
            (0, "label", [300, 10, 80, 30]),
            (0, "text", [400, 10, 80, 30]),
        ]);
        let button = Some([100, 10, 80, 30]);
        assert_eq!(exact(&tree, [120, 20]), button);
        assert_eq!(exact(&tree, [101, 11]), button);
        assert_eq!(exact(&tree, [310, 20]), None, "words");
        assert_eq!(exact(&tree, [410, 20]), None, "a text field");
        assert_eq!(exact(&tree, [600, 300]), None, "the window");
        assert_eq!(exact(&tree, [900, 300]), None, "outside");
        tree.things[1].3 = false;
        assert_eq!(exact(&tree, [120, 20]), None, "one that is off");
    }

    #[test]
    fn a_row_counts_if_a_click_does_something() {
        let mut tree = Made::new(&[
            WINDOW,
            (0, "list item", [0, 100, 800, 30]),
            (0, "list item", [0, 130, 800, 30]),
        ]);
        tree.clicked.push(1);
        assert_eq!(exact(&tree, [50, 110]), Some([0, 100, 800, 30]));
        assert_eq!(exact(&tree, [50, 140]), None);
    }

    #[test]
    fn a_control_that_is_said_to_be_elsewhere_is_none() {
        // Its place is in other coordinates than was asked.
        let mut tree = Made::new(&[WINDOW, (0, "button", [100, 10, 80, 30])]);
        tree.things.push((0, "panel", [300, 300, 90, 90], true));
        tree.things.push((1, "label", [300, 300, 50, 18], true));
        assert_eq!(exact(&tree, [310, 310]), None);
    }

    #[test]
    fn chromium_s_tabs_are_found_below_what_lies_over_them() {
        let mut tree = Made::new(&[
            WINDOW,
            (0, "panel", [0, 0, 800, 40]),
            (1, "page tab", [0, 0, 200, 40]),
            (2, "button", [170, 6, 28, 28]),
            (1, "button", [760, 0, 40, 40]),
            (0, "document web", [0, 80, 800, 520]),
            (5, "button", [100, 200, 200, 50]),
            // It is named for every place above the page.
            (0, "panel", [0, 0, 800, 60]),
        ]);
        let mut finder = Finder::new(node(0), Toolkit::Chromium);
        let mut at = |tree: &Made, at| finder.find(tree, at, &[]).unwrap();
        assert_eq!(
            at(&tree, [780, 20]),
            Some([760, 0, 40, 40]),
            "the window's ×"
        );
        assert_eq!(
            at(&tree, [180, 20]),
            Some([0, 0, 200, 40]),
            "a tab's × is in the tab"
        );
        assert_eq!(at(&tree, [400, 20]), None);
        assert_eq!(at(&tree, [150, 220]), Some([100, 200, 200, 50]));
        assert_eq!(at(&tree, [500, 500]), None, "the page");
        tree.things[4].3 = false;
        assert_eq!(at(&tree, [780, 20]), None, "one that is off");
    }

    /// GNOME Files' header bar, whose padding of 7 and 6 pixels its tree leaves out, and two of its sidebar's rows.
    fn files() -> Made {
        Made::new(&[
            WINDOW,
            (0, "group", [500, 0, 300, 40]),
            (1, "button", [713, 0, 34, 34]),
            (1, "button", [753, 0, 34, 34]),
            (3, "image", [753, 0, 24, 24]),
            (0, "list", [0, 46, 280, 500]),
            (5, "list item", [6, 122, 268, 36]),
            (5, "list item", [6, 160, 268, 36]),
        ])
    }

    fn rough() -> Finder {
        Finder::new(node(0), Toolkit::Gtk4)
    }

    #[test]
    fn gtk_4_s_controls_are_where_they_are_drawn() {
        let tree = files();
        let close = Some([760, 6, 34, 34]);
        // Of the × only the round part changes, 24 wide.
        let round = [765, 11, 24, 24];
        assert_eq!(rough().find(&tree, [777, 23], &[round]).unwrap(), close);
        assert_eq!(rough().find(&tree, [788, 34], &[round]).unwrap(), close);
        // The row above has the place in the tree.
        let row = [6, 128, 268, 36];
        let found = rough().find(&tree, [100, 162], &[row]).unwrap();
        assert_eq!(found, Some(row));
    }

    #[test]
    fn a_button_with_a_menu_is_drawn_as_one() {
        let tree = Made::new(&[
            WINDOW,
            (0, "group", [690, 0, 57, 34]),
            (1, "button", [690, 0, 34, 34]),
            (1, "toggle button", [723, 0, 24, 34]),
        ]);
        let both = [697, 6, 57, 34];
        let at = |at| rough().find(&tree, at, &[both]).unwrap();
        assert_eq!(at([714, 23]), Some([697, 6, 34, 34]));
        assert_eq!(at([750, 38]), Some([730, 6, 24, 34]));
    }

    #[test]
    fn two_items_that_touch_are_drawn_as_one() {
        // From one item of a menu to the next.
        let mut tree = Made::new(&[
            WINDOW,
            (0, "menu", [117, 19, 280, 384]),
            (1, "menu item", [133, 46, 222, 32]),
            (1, "menu item", [133, 78, 222, 32]),
            (1, "menu item", [133, 110, 222, 32]),
        ]);
        let two = [146, 58, 222, 64];
        let found = |tree: &Made, at| rough().find(tree, at, &[two]).unwrap();
        assert_eq!(found(&tree, [340, 110]), Some([146, 90, 222, 32]));
        assert_eq!(found(&tree, [340, 70]), Some([146, 58, 222, 32]));
        tree.things[3].3 = false;
        assert_eq!(found(&tree, [340, 110]), None, "one that is off");
        // An open menu is no control itself, whatever lies under it.
        assert_eq!(found(&tree, [140, 300]), None);
        assert_eq!(
            rough()
                .find(&tree, [376, 220], &[[303, 202, 144, 132]])
                .unwrap(),
            None
        );
    }

    #[test]
    fn a_menu_bar_s_entries_count() {
        let tree = Made::new(&[
            WINDOW,
            (0, "menu bar", [0, 0, 800, 30]),
            (1, "menu", [0, 0, 60, 30]),
        ]);
        assert_eq!(exact(&tree, [20, 10]), Some([0, 0, 60, 30]));
    }

    #[test]
    fn what_was_drawn_has_to_be_a_control() {
        let tree = files();
        let mut finder = rough();
        // Something of another size, a part of the whole page, and a control far away.
        for drawn in [[740, 4, 90, 40], [290, 60, 500, 500], [600, 300, 34, 34]] {
            let at = [drawn[0] + 17, drawn[1] + 17];
            assert_eq!(finder.find(&tree, at, &[drawn]).unwrap(), None, "{drawn:?}");
        }
        // Nothing was drawn: the tree alone isn't believed, as the pointer may be beside it.
        assert_eq!(finder.find(&tree, [755, 3], &[]).unwrap(), None);
    }

    #[test]
    fn the_next_ones_in_the_same_box_are_known_without_being_drawn() {
        let tree = files();
        let mut finder = rough();
        finder
            .find(&tree, [100, 140], &[[6, 128, 268, 36]])
            .unwrap();
        // After scrolling nothing is drawn for the pointer alone.
        let next = finder.find(&tree, [100, 170], &[]).unwrap();
        assert_eq!(next, Some([6, 166, 268, 36]));
        // Those in another box may be off by another sum.
        assert_eq!(finder.find(&tree, [777, 23], &[]).unwrap(), None);
        finder.find(&tree, [777, 23], &[[765, 11, 24, 24]]).unwrap();
        let beside = finder.find(&tree, [725, 20], &[]).unwrap();
        assert_eq!(beside, Some([720, 6, 34, 34]));
        assert_eq!(
            finder.find(&tree, [756, 20], &[]).unwrap(),
            None,
            "between them"
        );
    }

    #[test]
    fn a_gtk_4_control_that_is_off_has_no_hand() {
        let mut tree = files();
        tree.things[3].3 = false;
        let found = rough()
            .find(&tree, [777, 23], &[[765, 11, 24, 24]])
            .unwrap();
        assert_eq!(found, None);
    }

    #[test]
    fn a_place_costs_a_program_little() {
        let tree = files();
        rough()
            .find(&tree, [650, 300], &[[640, 290, 60, 60]])
            .unwrap();
        assert!(tree.asked.get() <= TRIES.len());
    }
}
