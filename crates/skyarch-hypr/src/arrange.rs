//! Where the windows of a workspace are, and how they could be: the layout as a tree of rows and columns, read off
//! the places of its tiles, changed, and carried out by `skyarch.lua` ([`Instance::arrange`]).
//!
//! Hyprland doesn't tell its tree, but a tiled workspace can always be cut through from side to side
//! between its windows, and so on in each part.

use std::fmt;

use crate::{Address, Instance, Monitor, Result, Window};

/// Smallest and largest share of a tile among those beside it.
const LEAST: f64 = 0.1;
const MOST: f64 = 0.9;
/// How far two tiles may overlap to be apart still, in layout pixels.
const OVERLAP: f64 = 4.0;

/// A side of a window, or of the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// To the left.
    Left,
    /// To the right.
    Right,
    /// Above.
    Top,
    /// Below.
    Bottom,
}

/// In which direction a share is meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// Side by side: shares of the width.
    Row,
    /// One above the other: shares of the height.
    Column,
}

impl Side {
    /// The direction in which a window at this side is beside the other.
    pub fn axis(self) -> Axis {
        match self {
            Side::Left | Side::Right => Axis::Row,
            Side::Top | Side::Bottom => Axis::Column,
        }
    }

    fn first(self) -> bool {
        matches!(self, Side::Left | Side::Top)
    }
}

impl Axis {
    fn name(self) -> &'static str {
        match self {
            Axis::Row => "row",
            Axis::Column => "column",
        }
    }
}

/// The tiles of a workspace, or of a part of it.
#[derive(Debug, Clone, PartialEq)]
pub enum Tree {
    /// A window alone.
    Tile(Address),
    /// Parts beside each other along an axis, from the left or the top, at least two. Each has its share, which
    /// add up to 1, and none is itself divided along the same axis.
    Parts(Axis, Vec<(f64, Tree)>),
}

impl Tree {
    /// The layout that gives these tiles their places. None without tiles, or if it can't be told.
    pub fn read(tiles: &[&Window]) -> Option<Tree> {
        let boxes: Vec<(Address, Area)> = tiles.iter().map(|w| (w.address, Area::of(w))).collect();
        cut(&boxes)
    }

    /// `columns` side by side, equally wide, each with its windows from the top, equally high.
    pub fn columns(columns: &[Vec<Address>]) -> Option<Tree> {
        let columns = columns.iter().filter(|c| !c.is_empty()).map(|column| {
            let tiles = column.iter().map(|a| (1.0, Tree::Tile(*a)));
            (1.0, Tree::Parts(Axis::Column, tiles.collect()))
        });
        tidy(Tree::Parts(Axis::Row, columns.collect()))
    }

    /// Its windows, from the left and the top.
    pub fn windows(&self) -> Vec<Address> {
        match self {
            Tree::Tile(address) => vec![*address],
            Tree::Parts(_, parts) => parts.iter().flat_map(|(_, part)| part.windows()).collect(),
        }
    }

    /// The part of the workspace, 1 wide and 1 high, that each of its windows has.
    pub fn places(&self) -> Vec<(Address, Area)> {
        fn fill(tree: &Tree, room: Area, places: &mut Vec<(Address, Area)>) {
            match tree {
                Tree::Tile(address) => places.push((*address, room)),
                Tree::Parts(axis, parts) => {
                    let mut its = room;
                    for (share, part) in parts {
                        match axis {
                            Axis::Row => its.width = room.width * share,
                            Axis::Column => its.height = room.height * share,
                        }
                        fill(part, its, places);
                        match axis {
                            Axis::Row => its.x += its.width,
                            Axis::Column => its.y += its.height,
                        }
                    }
                }
            }
        }
        let mut places = Vec::new();
        let (x, y, width, height) = (0.0, 0.0, 1.0, 1.0);
        fill(
            self,
            Area {
                x,
                y,
                width,
                height,
            },
            &mut places,
        );
        places
    }

    /// Whether both have the same windows at the same places, give or take `near` of the workspace. The trees may differ, as
    /// with four alike.
    pub fn looks_like(&self, other: &Tree, near: f64) -> bool {
        let (ours, theirs) = (self.places(), other.places());
        ours.len() == theirs.len()
            && ours.iter().all(|(window, a)| {
                let its = theirs.iter().find(|(address, _)| address == window);
                its.is_some_and(|(_, b)| {
                    [Axis::Row, Axis::Column].into_iter().all(|axis| {
                        let ((from, to), (first, last)) = (a.span(axis), b.span(axis));
                        (from - first).abs() < near && (to - last).abs() < near
                    })
                })
            })
    }

    /// Without `window`, whose room goes to those beside it. None if it was the only one.
    pub fn without(self, window: Address) -> Option<Tree> {
        fn left(tree: Tree, window: Address) -> Option<Tree> {
            match tree {
                Tree::Tile(address) => (address != window).then_some(tree),
                Tree::Parts(axis, parts) => {
                    let parts = parts.into_iter();
                    let parts =
                        parts.filter_map(|(share, part)| Some((share, left(part, window)?)));
                    Some(Tree::Parts(axis, parts.collect()))
                }
            }
        }
        tidy(left(self, window)?)
    }

    /// With the new `window` beside `other`, at its `side`, with `share` of its room.
    pub fn with_beside(self, window: Address, other: Address, side: Side, share: f64) -> Tree {
        fn put(tree: Tree, window: Address, other: Address, side: Side, share: f64) -> Tree {
            match tree {
                Tree::Tile(address) if address == other => pair(tree, window, side, share),
                Tree::Tile(_) => tree,
                Tree::Parts(axis, parts) => Tree::Parts(
                    axis,
                    (parts.into_iter())
                        .map(|(its, part)| (its, put(part, window, other, side, share)))
                        .collect(),
                ),
            }
        }
        let all = put(self, window, other, side, share);
        tidy(all).expect("windows only came to it")
    }

    /// With the new `window` at a `side` of all others, with `share` of the workspace.
    pub fn with_at_side(self, window: Address, side: Side, share: f64) -> Tree {
        tidy(pair(self, window, side, share)).expect("windows only came to it")
    }

    /// The share of the workspace that `window` has along `axis`, all of it being 1.
    pub fn share(&self, window: Address, axis: Axis) -> Option<f64> {
        match self {
            Tree::Tile(address) => (*address == window).then_some(1.0),
            Tree::Parts(along, parts) => parts.iter().find_map(|(share, part)| {
                let its = part.share(window, axis)?;
                Some(if *along == axis { share * its } else { its })
            }),
        }
    }

    /// Gives `window` this `share` of the workspace along `axis`, as far as those beside it can give or take it; between them
    /// they keep their proportions. False if nothing is beside it along `axis`.
    pub fn give(&mut self, window: Address, axis: Axis, share: f64) -> bool {
        match self {
            Tree::Tile(_) => false,
            Tree::Parts(along, parts) => {
                let Some(i) =
                    (parts.iter()).position(|(_, part)| part.share(window, axis).is_some())
                else {
                    return false;
                };
                if *along != axis {
                    return parts[i].1.give(window, axis, share);
                }
                let (now, part) = (parts[i].0, &mut parts[i].1);
                // Those nearest to it first; then the part that they are all in.
                let within = part.give(window, axis, share / now);
                let its = part.share(window, axis).expect("it is in there");
                if !within || (its * now - share).abs() > 0.005 {
                    set(parts, i, share / its);
                }
                true
            }
        }
    }

    /// As `skyarch_windows.arrange` takes it.
    fn lua(&self) -> String {
        match self {
            Tree::Tile(address) => format!("\"{address}\""),
            Tree::Parts(axis, parts) => pairs(*axis, parts),
        }
    }
}

/// Hyprland's splits are of two: the first part, and the rest.
fn pairs(axis: Axis, parts: &[(f64, Tree)]) -> String {
    let [(share, first), rest @ ..] = parts else {
        unreachable!("there are always two")
    };
    if rest.is_empty() {
        return first.lua();
    }
    let all: f64 = parts.iter().map(|p| p.0).sum();
    let (name, share) = (axis.name(), share / all);
    let (first, rest) = (first.lua(), pairs(axis, rest));
    format!("{{ \"{name}\", {share:.4}, {first}, {rest} }}")
}

fn pair(tree: Tree, window: Address, side: Side, share: f64) -> Tree {
    let share = share.clamp(LEAST, MOST);
    let mut parts = vec![(share, Tree::Tile(window)), (1.0 - share, tree)];
    if !side.first() {
        parts.reverse();
    }
    Tree::Parts(side.axis(), parts)
}

/// Gives part `i` this share, and the others the rest as they had it.
fn set(parts: &mut [(f64, Tree)], i: usize, share: f64) {
    let share = share.clamp(LEAST, 1.0 - LEAST * (parts.len() - 1) as f64);
    let others = 1.0 - parts[i].0;
    for (j, part) in parts.iter_mut().enumerate() {
        part.0 = if j == i {
            share
        } else {
            part.0 / others * (1.0 - share)
        };
    }
}

/// Parts of one are that one, those along the same axis are all beside each other, and shares add up to 1.
fn tidy(tree: Tree) -> Option<Tree> {
    let Tree::Parts(axis, parts) = tree else {
        return Some(tree);
    };
    let all: f64 = parts.iter().map(|p| p.0).sum();
    let mut flat = Vec::new();
    for (share, part) in parts {
        let share = share / all;
        match tidy(part) {
            Some(Tree::Parts(along, inner)) if along == axis => {
                flat.extend(inner.into_iter().map(|(its, part)| (share * its, part)));
            }
            Some(part) => flat.push((share, part)),
            None => {}
        }
    }
    let all: f64 = flat.iter().map(|p| p.0).sum();
    match flat.len() {
        0 => None,
        1 => flat.pop().map(|p| p.1),
        _ => {
            flat.iter_mut().for_each(|p| p.0 /= all);
            Some(Tree::Parts(axis, flat))
        }
    }
}

/// An area in layout coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    /// The left edge.
    pub x: f64,
    /// The top edge.
    pub y: f64,
    /// The width.
    pub width: f64,
    /// The height.
    pub height: f64,
}

impl Area {
    /// A window's.
    pub fn of(window: &Window) -> Area {
        Area {
            x: window.at[0].into(),
            y: window.at[1].into(),
            width: window.size[0].into(),
            height: window.size[1].into(),
        }
    }

    /// A monitor's, without its bars.
    pub fn room(monitor: &Monitor) -> Area {
        let (mut width, mut height) = (
            f64::from(monitor.width) / monitor.scale,
            f64::from(monitor.height) / monitor.scale,
        );
        // Turned on its side.
        if monitor.transform % 2 == 1 {
            std::mem::swap(&mut width, &mut height);
        }
        let [left, top, right, bottom] = monitor.reserved.map(f64::from);
        Area {
            x: f64::from(monitor.x) + left,
            y: f64::from(monitor.y) + top,
            width: width - left - right,
            height: height - top - bottom,
        }
    }

    fn span(&self, axis: Axis) -> (f64, f64) {
        match axis {
            Axis::Row => (self.x, self.x + self.width),
            Axis::Column => (self.y, self.y + self.height),
        }
    }
}

fn cut(boxes: &[(Address, Area)]) -> Option<Tree> {
    if let [(address, _)] = boxes {
        return Some(Tree::Tile(*address));
    }
    // Where both are possible, as with four alike, it is columns.
    [Axis::Row, Axis::Column].into_iter().find_map(|axis| {
        let mut sorted = boxes.to_vec();
        sorted.sort_by(|a, b| a.1.span(axis).0.total_cmp(&b.1.span(axis).0));
        let from = sorted.first()?.1.span(axis).0;
        let mut parts: Vec<(f64, Vec<(Address, Area)>)> = Vec::new();
        let (mut start, mut end) = (from, f64::MIN);
        for tile in sorted {
            let (first, last) = tile.1.span(axis);
            match parts.last_mut() {
                Some((_, part)) if first < end - OVERLAP => part.push(tile),
                _ => {
                    if let Some((share, _)) = parts.last_mut() {
                        // In the middle of the gap.
                        let middle = f64::midpoint(end, first);
                        *share = middle - start;
                        start = middle;
                    }
                    parts.push((0.0, vec![tile]));
                }
            }
            end = end.max(last);
        }
        if parts.len() < 2 {
            return None;
        }
        parts.last_mut()?.0 = end - start;
        let parts = (parts.into_iter()).map(|(share, part)| Some((share, cut(&part)?)));
        tidy(Tree::Parts(axis, parts.collect::<Option<_>>()?))
    })
}

/// Where a window is on its workspace, in the words that the agent is told and can use itself: `left half`,
/// `right third, top half`, `floating in the center, half of the width and 60% of the height`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    window: Area,
    room: Area,
    floating: bool,
}

impl Place {
    /// `window`'s place on `monitor`.
    pub fn of(window: &Window, monitor: &Monitor) -> Place {
        Place {
            window: Area::of(window),
            room: Area::room(monitor),
            floating: window.floating,
        }
    }

    /// Its share of the room, and where it begins, along `axis`.
    fn along(&self, axis: Axis) -> (f64, f64) {
        let ((from, to), (first, last)) = (self.window.span(axis), self.room.span(axis));
        (
            (to - from) / (last - first),
            (from - first) / (last - first),
        )
    }
}

/// `share` in a word, if it is about a plain one. A tile has less than its share by the gaps.
fn fraction(share: f64) -> String {
    let plain = [
        (0.25, "quarter"),
        (1.0 / 3.0, "third"),
        (0.5, "half"),
        (2.0 / 3.0, "two thirds"),
        (0.75, "three quarters"),
    ];
    let near = plain.iter().find(|(its, _)| (its - share).abs() < 0.02);
    near.map_or_else(
        || format!("{}%", (share * 100.0).round()),
        |(_, word)| (*word).to_owned(),
    )
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let axes = [
            (Axis::Row, ["left", "middle", "right"]),
            (Axis::Column, ["top", "middle", "bottom"]),
        ];
        if self.floating {
            let [across, down] = axes.map(|(axis, names)| {
                let (share, from) = self.along(axis);
                let middle = from + share / 2.0;
                names[usize::from(middle > 0.4) + usize::from(middle > 0.6)]
            });
            let at = match (down, across) {
                ("middle", "middle") => "in the center".to_owned(),
                ("middle", side) | (side, "middle") => format!("at the {side}"),
                (down, across) => format!("at the {down} {across}"),
            };
            let of = |share: f64| match fraction(share) {
                word if word == "half" || word.contains(' ') || word.ends_with('%') => word,
                word => format!("a {word}"),
            };
            let (wide, high) = (self.along(Axis::Row).0, self.along(Axis::Column).0);
            let (wide, high) = (of(wide), of(high));
            return write!(
                f,
                "floating {at}, {wide} of the width and {high} of the height"
            );
        }
        let mut words = Vec::new();
        for (axis, [first, middle, last]) in axes {
            // With the gaps that belong to it.
            let (share, from) = self.along(axis);
            if share > 0.95 {
                continue;
            }
            let name = match (from < 0.03, from + share > 0.97) {
                (true, _) => first,
                (_, true) => last,
                _ => middle,
            };
            words.push(format!("{name} {}", fraction(share + 0.005)));
        }
        match words.is_empty() {
            true => f.write_str("all of the room"),
            false => f.write_str(&words.join(", ")),
        }
    }
}

/// These run in `skyarch.lua`, as its keys do, and are an error where Hyprland runs without that. They are for any
/// workspace, shown or not, and take along neither the pointer nor, but where it would be on a window that is covered or gone,
/// the focus.
impl Instance {
    fn windows_do(&self, what: &str, arguments: &str) -> Result<()> {
        self.eval(&format!("skyarch_windows.{what}({arguments})"))
    }

    /// Tiles the windows of `tree` as it says: all tiles of one workspace, where none is maximized.
    pub fn arrange(&self, tree: &Tree) -> Result<()> {
        self.windows_do("arrange", &tree.lua())
    }

    /// Gives `window` all of the room under the bar, or takes that from it, and a full screen of its own too.
    pub fn maximize(&self, window: Address, on: bool) -> Result<()> {
        self.windows_do("maximize", &format!("\"{window}\", {}", u8::from(on)))
    }

    /// Gives `window` the whole screen, over the bar too, as a program's own full screen does.
    pub fn full_screen(&self, window: Address) -> Result<()> {
        self.windows_do("maximize", &format!("\"{window}\", 2"))
    }

    /// Takes `window` out of the layout, or puts it back in.
    pub fn float(&self, window: Address, on: bool) -> Result<()> {
        self.windows_do("float", &format!("\"{window}\", {on}"))
    }

    /// Gives a floating window its place.
    pub fn place(&self, window: Address, to: Area) -> Result<()> {
        let [x, y, width, height] = [to.x, to.y, to.width, to.height].map(|v| v.round() as i64);
        self.windows_do(
            "place",
            &format!("\"{window}\", {x}, {y}, {width}, {height}"),
        )
    }

    /// Hides `window`, as Super + H does.
    pub fn hide(&self, window: Address) -> Result<()> {
        self.windows_do("hide", &format!("\"{window}\""))
    }

    /// Moves `window` to a workspace, which isn't shown for it. A hidden one is shown there again.
    pub fn move_to(&self, window: Address, workspace: i64) -> Result<()> {
        self.windows_do("move", &format!("\"{window}\", {workspace}"))
    }

    /// Two tiles change places.
    pub fn swap(&self, window: Address, other: Address) -> Result<()> {
        self.windows_do("swap", &format!("\"{window}\", \"{other}\""))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Address = Address(0xa);
    const B: Address = Address(0xb);
    const C: Address = Address(0xc);
    const D: Address = Address(0xd);

    /// A tile as Hyprland places it on a screen of 1728 by 1080 with bars of 40 and 60 pixels.
    fn window(address: Address, at: [i32; 2], size: [i32; 2]) -> Window {
        let json = serde_json::json!({
            "address": address.to_string(), "mapped": true, "hidden": false, "at": at, "size": size,
            "workspace": { "id": 1, "name": "1" }, "floating": false, "monitor": 0, "class": "", "title": "",
            "initialClass": "", "initialTitle": "", "pid": 1, "xwayland": false, "fullscreen": 0,
            "focusHistoryID": 0,
        });
        serde_json::from_value(json).unwrap()
    }

    fn monitor() -> Monitor {
        let fixture = include_str!("../tests/fixtures/hyprland-0.57.2/monitors.json");
        let mut monitor: Monitor = serde_json::from_str::<Vec<Monitor>>(fixture)
            .unwrap()
            .remove(0);
        (monitor.width, monitor.height, monitor.scale) = (1728, 1080, 1.0);
        (monitor.x, monitor.y, monitor.transform) = (0, 0, 0);
        monitor.reserved = [0, 40, 0, 60];
        monitor
    }

    /// One on the left, two on the right.
    fn three() -> Vec<Window> {
        vec![
            window(B, [870, 51], [847, 473]),
            window(A, [11, 51], [847, 958]),
            window(C, [870, 536], [847, 473]),
        ]
    }

    fn read(windows: &[Window]) -> Tree {
        Tree::read(&windows.iter().collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn the_layout_is_read_off_the_places() {
        let tree = read(&three());
        assert_eq!(tree.windows(), [A, B, C]);
        assert!((tree.share(A, Axis::Row).unwrap() - 0.5).abs() < 0.01);
        assert!((tree.share(C, Axis::Column).unwrap() - 0.5).abs() < 0.01);
        assert_eq!(tree.share(D, Axis::Row), None);
        assert_eq!(Tree::read(&[]), None);
        let alone = [window(A, [11, 51], [1706, 958])];
        assert_eq!(read(&alone), Tree::Tile(A));
        // Two over one another can't be told apart.
        assert_eq!(
            Tree::read(&[&alone[0], &window(B, [11, 51], [1706, 958])]),
            None
        );
    }

    #[test]
    fn a_window_moves_to_another_and_to_a_side() {
        let tree = read(&three());
        let without = tree.clone().without(A).unwrap();
        assert_eq!(without.windows(), [B, C]);
        let beside = without.clone().with_beside(A, C, Side::Left, 0.5);
        assert_eq!(beside.windows(), [B, A, C]);
        assert_eq!(beside.share(A, Axis::Row), Some(0.5));
        assert_eq!(beside.share(B, Axis::Row), Some(1.0));
        let right = without.with_at_side(A, Side::Right, 1.0 / 3.0);
        assert_eq!(right.windows(), [B, C, A]);
        assert!((right.share(B, Axis::Row).unwrap() - 2.0 / 3.0).abs() < 1e-9);
        assert_eq!(Tree::Tile(A).without(A), None);
        // Beside one of a row it is one more of the row.
        let row = Tree::columns(&[vec![A], vec![B]])
            .unwrap()
            .with_beside(C, A, Side::Right, 0.5);
        assert_eq!(
            row.lua(),
            "{ \"row\", 0.2500, \"0xa\", { \"row\", 0.3333, \"0xc\", \"0xb\" } }"
        );
    }

    #[test]
    fn a_window_gets_its_share() {
        let mut tree = Tree::columns(&[vec![A], vec![B], vec![C, D]]).unwrap();
        assert!(tree.give(A, Axis::Row, 0.5));
        assert!((tree.share(A, Axis::Row).unwrap() - 0.5).abs() < 1e-9);
        assert!((tree.share(B, Axis::Row).unwrap() - 0.25).abs() < 1e-9);
        assert!(tree.give(D, Axis::Column, 0.7));
        assert!((tree.share(C, Axis::Column).unwrap() - 0.3).abs() < 1e-9);
        // Nothing is above or below it.
        assert!(!tree.give(A, Axis::Column, 0.5));
        // More than those beside it have: the part they are in grows too.
        let mut tree = Tree::columns(&[vec![A], vec![B]]).unwrap();
        tree = Tree::Parts(Axis::Column, vec![(0.5, tree), (0.5, Tree::Tile(D))]).with_at_side(
            C,
            Side::Left,
            0.5,
        );
        assert!(tree.give(A, Axis::Row, 0.6));
        assert!((tree.share(A, Axis::Row).unwrap() - 0.6).abs() < 0.01);
        // Nobody is left without room.
        assert!(tree.give(A, Axis::Row, 1.0));
        assert!(tree.share(C, Axis::Row).unwrap() > 0.09);
    }

    #[test]
    fn layouts_are_compared_by_the_places_they_give() {
        let half = |axis, a, b| Tree::Parts(axis, vec![(0.5, a), (0.5, b)]);
        let tile = Tree::Tile;
        let (row, column) = (Axis::Row, Axis::Column);
        let rows = half(
            column,
            half(row, tile(A), tile(B)),
            half(row, tile(C), tile(D)),
        );
        let columns = Tree::columns(&[vec![A, C], vec![B, D]]).unwrap();
        assert!(rows.looks_like(&columns, 0.01));
        let turned = Tree::columns(&[vec![C, A], vec![B, D]]).unwrap();
        assert!(!rows.looks_like(&turned, 0.01));
        assert!(!rows.looks_like(&columns.without(D).unwrap(), 0.01));
    }

    #[test]
    fn columns_are_as_asked() {
        let tree = Tree::columns(&[vec![A], vec![], vec![B, C]]).unwrap();
        assert_eq!(
            tree.lua(),
            "{ \"row\", 0.5000, \"0xa\", { \"column\", 0.5000, \"0xb\", \"0xc\" } }"
        );
        assert_eq!(Tree::columns(&[vec![A]]), Some(Tree::Tile(A)));
        assert_eq!(Tree::columns(&[]), None);
    }

    #[test]
    fn places_are_told_in_plain_words() {
        let place = |window: &Window| Place::of(window, &monitor()).to_string();
        let windows = three();
        assert_eq!(place(&windows[1]), "left half");
        assert_eq!(place(&windows[2]), "right half, bottom half");
        assert_eq!(place(&window(A, [11, 51], [1706, 958])), "all of the room");
        assert_eq!(place(&window(A, [580, 51], [558, 958])), "middle third");
        assert_eq!(place(&window(A, [11, 51], [682, 958])), "left 40%");
        let mut floating = window(A, [464, 240], [800, 600]);
        floating.floating = true;
        assert_eq!(
            place(&floating),
            "floating in the center, 46% of the width and 61% of the height"
        );
        (floating.at, floating.size) = ([1000, 50], [720, 330]);
        assert_eq!(
            place(&floating),
            "floating at the top right, 42% of the width and a third of the height"
        );
    }
}
