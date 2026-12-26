//! The agent arranges the windows, as the user does with Super + F, H and V and by dragging: with Hyprland, on any
//! workspace, and without the user's view, pointer or keyboard.
//!
//! What it asks for is worked out from where the windows are, carried out (skyarch-hypr's `arrange.rs`, `skyarch.lua`), and
//! looked at afterwards: the result says where each window is then, whatever was asked.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use skyarch_hypr::{Address, Area, Axis, Instance, Monitor, Side, Tree, Window};
use skyarch_tools::{Action, Arrange, MAX_WORKSPACE, Spot};

use crate::desktop::{Desktop, Error, home};
use crate::own::Own;

/// How many arrangements can be put back.
const UNDO: usize = 5;
/// The space that a floating window at a side keeps to the edges, as Hyprland's between tiles and there.
const EDGE: f64 = 10.0;
/// How far a tile's edges may be from what was asked for, as a part of the workspace: the tabs of a group take some
/// of its height.
const NEAR: f64 = 0.04;

/// How the windows were before the agent arranged them, to put them back.
#[derive(Debug)]
pub struct Arranged {
    /// The request that did.
    request: Option<u32>,
    /// How many settings had been changed by then ([`crate::settings::Settings::changes_made`]).
    after: i64,
    /// Those of the workspaces it touched, one that was maximized or not at its place in the layout.
    windows: Vec<Window>,
    /// The workspaces, each with its tiles, where they are known.
    trees: Vec<(i64, Option<Tree>)>,
}

impl Arranged {
    /// Whether all is as it was.
    fn is_now(&self, windows: &[Window]) -> bool {
        self.windows.iter().all(|was| {
            let now = windows.iter().find(|w| w.address == was.address);
            now.is_some_and(|now| {
                let same = (&now.workspace, now.at, now.size) == (&was.workspace, was.at, was.size);
                same && (now.floating, now.fullscreen) == (was.floating, was.fullscreen)
            })
        })
    }
}

/// Whether `now` has gone since it was `was`: to another workspace, out of sight, over the others or into the layout. One whose
/// neighbors only gave it another size hasn't.
fn has_gone(was: &Window, now: &Window) -> bool {
    now.workspace != was.workspace
        || (now.floating, now.fullscreen) != (was.floating, was.fullscreen)
}

/// Has `new` among those that can be undone, once for each request: what one did in several steps is undone at
/// once, so only what `new` tells of further workspaces is added to its first. Whether it is one of its own.
fn keep(all: &mut Vec<Arranged>, new: Arranged) -> bool {
    if let Some(last) = all.last_mut()
        && new.request.is_some()
        && (last.request, last.after) == (new.request, new.after)
    {
        let trees: Vec<_> = (new.trees.into_iter())
            .filter(|(w, _)| !last.trees.iter().any(|t| t.0 == *w))
            .collect();
        let known: Vec<Address> = last.windows.iter().map(|w| w.address).collect();
        let more = (new.windows.into_iter())
            .filter(|w| trees.iter().any(|t| t.0 == home(w)) && !known.contains(&w.address));
        last.windows.extend(more);
        last.trees.extend(trees);
        return false;
    }
    all.push(new);
    if all.len() > UNDO {
        all.remove(0);
    }
    true
}

fn is_hidden(window: &Window) -> bool {
    window.workspace.hidden_from().is_some()
}

/// Whether it is one of the tiles of `workspace`.
fn tiled_on(window: &Window, workspace: i64) -> bool {
    window.mapped && !window.hidden && !window.floating && window.workspace.id == workspace
}

/// The tiles of `workspace` from the left and the top: one window for each, and always the same one, also where several are
/// tabs of one group.
fn tiles_of(windows: &[Window], workspace: i64) -> Vec<&Window> {
    let tiles = windows.iter().filter(|w| tiled_on(w, workspace));
    let mut tiles: Vec<&Window> = tiles.collect();
    tiles.sort_by_key(|w| (w.at, w.size, w.address.0));
    tiles.dedup_by_key(|w| (w.at, w.size));
    tiles
}

fn tree_of(windows: &[Window], workspace: i64) -> Option<Tree> {
    let tiles = tiles_of(windows, workspace);
    if tiles.iter().any(|w| w.fullscreen > 0) {
        return None;
    }
    Tree::read(&tiles)
}

/// Where `window` is on its workspace, in a few words: `maximized`, `hidden`, `left half`, `floating in the center, …`.
pub fn place_said(window: &Window, windows: &[Window], monitors: &[Monitor]) -> String {
    if is_hidden(window) {
        return "hidden".into();
    }
    match window.fullscreen {
        0 => {}
        1 => return "maximized".into(),
        _ => return "full screen, over the bar too".into(),
    }
    let Some(monitor) = monitors.iter().find(|m| m.id == window.monitor) else {
        return String::new();
    };
    let place = skyarch_hypr::Place::of(window, monitor).to_string();
    let covers = |w: &&Window| w.fullscreen > 0 && w.workspace.id == window.workspace.id;
    match windows.iter().find(covers) {
        Some(over) if !window.floating => format!("{place}, behind the maximized {}", over.class),
        _ => place,
    }
}

fn side(spot: Spot) -> Option<Side> {
    match spot {
        Spot::Left => Some(Side::Left),
        Spot::Right => Some(Side::Right),
        Spot::Top => Some(Side::Top),
        Spot::Bottom => Some(Side::Bottom),
        _ => None,
    }
}

/// Where a floating `window` goes: to a `side` of the `room`, or its middle, with these shares of it, or as large as it is; or,
/// without a side, around where it is. All of it is in the room.
fn floating_at(
    window: Area,
    room: Area,
    to: Option<Spot>,
    width: Option<f64>,
    height: Option<f64>,
) -> Area {
    let (across, down) = (room.width - 2.0 * EDGE, room.height - 2.0 * EDGE);
    let side = to.and_then(side);
    let half = |axis| side.is_some_and(|side| side.axis() == axis).then_some(0.5);
    let all = |axis| side.is_some_and(|side| side.axis() != axis).then_some(1.0);
    let of = |share: Option<f64>, axis, now: f64, room: f64| {
        let share = share.or(half(axis)).or(all(axis));
        share.map_or(now, |share| room * share).min(room)
    };
    let width = of(width, Axis::Row, window.width, across);
    let height = of(height, Axis::Column, window.height, down);
    let (left, top) = (room.x + EDGE, room.y + EDGE);
    let (right, bottom) = (left + across - width, top + down - height);
    let (middle_x, middle_y) = match to {
        Some(Spot::Center) => (f64::midpoint(left, right), f64::midpoint(top, bottom)),
        // Its own middle stays.
        _ => (
            window.x + (window.width - width) / 2.0,
            window.y + (window.height - height) / 2.0,
        ),
    };
    let x = match side {
        Some(Side::Left) => left,
        Some(Side::Right) => right,
        _ => middle_x.clamp(left, right),
    };
    let y = match side {
        Some(Side::Top) => top,
        Some(Side::Bottom) => bottom,
        _ => middle_y.clamp(top, bottom),
    };
    Area {
        x,
        y,
        width,
        height,
    }
}

/// The windows as they are while they are arranged.
struct Hands<'d> {
    hyprland: &'d Instance,
    windows: Vec<Window>,
    /// What wasn't done as asked, for the model.
    notes: Vec<String>,
    /// How the tiles were on the workspaces where one was maximized, which wasn't seen until it no longer was.
    uncovered: Vec<(i64, Option<Tree>)>,
}

impl Hands<'_> {
    fn look(&mut self) -> Result<(), Error> {
        self.windows = self.hyprland.windows()?;
        Ok(())
    }

    fn window(&self, address: Address) -> Result<Window, Error> {
        let window = self.windows.iter().find(|w| w.address == address);
        Ok(window
            .cloned()
            .ok_or("that window has closed: look at what is there now")?)
    }

    /// The window that stands for the tile where `window` is: itself, or the first tab of its group.
    fn tile(&self, window: Address) -> Address {
        let Ok(its) = self.window(window) else {
            return window;
        };
        let tiles = tiles_of(&self.windows, its.workspace.id);
        let tile = (tiles.iter()).find(|t| (t.at, t.size) == (its.at, its.size));
        tile.filter(|_| !its.floating).map_or(window, |t| t.address)
    }

    fn room(&self, window: &Window) -> Result<Area, Error> {
        let monitors = self.hyprland.monitors()?;
        let monitor = monitors.iter().find(|m| m.id == window.monitor);
        Ok(Area::room(monitor.ok_or("no monitor has that window")?))
    }

    /// Has `window` on `workspace`, and shown there.
    fn bring(&mut self, window: Address, workspace: i64) -> Result<(), Error> {
        let now = self.window(window)?;
        if now.workspace.id != workspace {
            if now.fullscreen > 0 {
                // There it covers the others in place of one that does.
                self.uncover(workspace)?;
            }
            self.take_away(&now, |hyprland| hyprland.move_to(window, workspace))?;
        }
        Ok(())
    }

    /// `window` leaves its workspace by `go`, and is maximized or in full screen after it as before. How the tiles are that it
    /// covered is seen in between, as undoing needs it.
    fn take_away(
        &mut self,
        window: &Window,
        go: impl FnOnce(&Instance) -> skyarch_hypr::Result<()>,
    ) -> Result<(), Error> {
        if window.fullscreen > 0 {
            self.uncover(window.workspace.id)?;
        }
        go(self.hyprland)?;
        self.cover(window)?;
        self.look()
    }

    /// Maximizes `was`, or gives it the full screen, if that is how it was.
    fn cover(&self, was: &Window) -> Result<(), Error> {
        match was.fullscreen {
            0 => {}
            1 => self.hyprland.maximize(was.address, true)?,
            _ => self.hyprland.full_screen(was.address)?,
        }
        Ok(())
    }

    fn float(&mut self, window: Address, on: bool) -> Result<(), Error> {
        if self.window(window)?.floating != on {
            self.hyprland.float(window, on)?;
            self.look()?;
            let now = self.window(window)?;
            if now.floating && !on {
                let class = now.class;
                self.notes.push(format!(
                    "{class} takes no other size, so it isn't in the layout: it floats"
                ));
            }
        }
        Ok(())
    }

    /// Nothing on `workspace` is maximized: beneath that nothing would be arranged.
    fn uncover(&mut self, workspace: i64) -> Result<(), Error> {
        let covers = |w: &&Window| w.fullscreen > 0 && w.workspace.id == workspace;
        let over: Vec<Address> = self
            .windows
            .iter()
            .filter(covers)
            .map(|w| w.address)
            .collect();
        for window in &over {
            self.hyprland.maximize(*window, false)?;
        }
        if !over.is_empty() {
            self.look()?;
            self.uncovered
                .push((workspace, tree_of(&self.windows, workspace)));
        }
        Ok(())
    }

    /// The tiles of `workspace`, which can be laid out anew.
    fn tree(&mut self, workspace: i64) -> Result<Option<Tree>, Error> {
        let workspaces = self.hyprland.workspaces()?;
        let layout = workspaces.iter().find(|w| w.id == workspace);
        if let Some(layout) = layout.map(|w| &w.tiled_layout)
            && layout != "dwindle"
            && !layout.is_empty()
        {
            return Err(format!(
                "not done: workspace {workspace} has the layout {layout:?}, which places its tiles itself. \
                 There windows can be maximized, hidden, swapped, or let float with a place of their own"
            )
            .into());
        }
        self.uncover(workspace)?;
        let tree = tree_of(&self.windows, workspace);
        if tree.is_none() && self.windows.iter().any(|w| tiled_on(w, workspace)) {
            return Err("not done: it can't be told how the windows are laid out there".into());
        }
        Ok(tree)
    }

    fn is_so(&self, workspace: i64, wanted: &Tree) -> bool {
        let now = tree_of(&self.windows, workspace);
        now.is_some_and(|now| wanted.looks_like(&now, NEAR))
    }

    fn lay_out(&mut self, workspace: i64, wanted: &Tree) -> Result<(), Error> {
        if self.is_so(workspace, wanted) {
            return Ok(());
        }
        let done = self.hyprland.arrange(wanted);
        self.look()?;
        if !self.is_so(workspace, wanted) {
            if let Err(why) = done {
                eprintln!("the layout of workspace {workspace}: {why}");
            }
            self.notes.push(
                "the windows aren't laid out as asked: one may not take that size. See where they are now"
                    .into(),
            );
        }
        Ok(())
    }

    /// All of `workspace` in these columns; tiles that weren't named have one more, on the right.
    fn columns(&mut self, workspace: i64, columns: &[Vec<Address>]) -> Result<(), Error> {
        self.uncover(workspace)?;
        for window in columns.iter().flatten() {
            self.bring(*window, workspace)?;
            self.float(*window, false)?;
        }
        self.tree(workspace)?;
        let mut named = Vec::new();
        let mut columns: Vec<Vec<Address>> = (columns.iter())
            .map(|column| {
                let mut tiles: Vec<Address> = column.iter().map(|w| self.tile(*w)).collect();
                tiles.retain(|tile| self.window(*tile).is_ok_and(|w| !w.floating));
                tiles.retain(|tile| {
                    !named.contains(tile) && {
                        named.push(*tile);
                        true
                    }
                });
                tiles
            })
            .collect();
        let others: Vec<Address> = (tiles_of(&self.windows, workspace).iter())
            .map(|w| w.address)
            .filter(|w| !named.contains(w))
            .collect();
        if !others.is_empty() {
            columns.push(others);
            self.notes.push(
                "windows there that you didn't name have the last column on the right: hide them, or \
                 move them to another workspace, if they aren't wanted"
                    .into(),
            );
        }
        let wanted = Tree::columns(&columns).ok_or("columns names no window")?;
        self.lay_out(workspace, &wanted)
    }

    /// Gives `window` its place and size.
    fn one(
        &mut self,
        window: Address,
        to: Option<Spot>,
        beside: Option<Address>,
        width: Option<f64>,
        height: Option<f64>,
    ) -> Result<(), Error> {
        let sized = width.is_some() || height.is_some();
        match to {
            Some(Spot::Hidden) => {
                let now = self.window(window)?;
                if !is_hidden(&now) {
                    self.take_away(&now, |hyprland| hyprland.hide(window))?;
                }
                return Ok(());
            }
            Some(Spot::Maximized) => {
                let now = self.window(window)?;
                self.bring(window, home(&now))?;
                self.hyprland.maximize(window, true)?;
                return Ok(());
            }
            _ => {}
        }
        let now = self.window(window)?;
        self.bring(window, home(&now))?;
        let now = self.window(window)?;
        if now.fullscreen > 0 {
            // How the tiles beneath it are is seen only now, and undoing needs it.
            self.uncover(now.workspace.id)?;
        }
        match to {
            Some(Spot::Floating | Spot::Center) => self.float(window, true)?,
            Some(Spot::Tiled) => self.float(window, false)?,
            Some(Spot::Swap) => {
                let other = beside.ok_or("swap takes another window: name it as beside")?;
                self.swap(window, other)?;
            }
            _ => {}
        }
        if let Some((side, other)) = to.and_then(side).zip(beside) {
            let its = self.window(other)?;
            let there = home(&its);
            self.bring(other, there)?;
            self.bring(window, there)?;
            self.float(other, false)?;
            self.float(window, false)?;
            if self.window(window)?.floating || self.window(other)?.floating {
                return Ok(());
            }
            let tree = self.tree(there)?;
            let (window, other) = (self.tile(window), self.tile(other));
            if window == other {
                return Err("not done: both are tabs of one group, which is one tile".into());
            }
            let tree = tree.and_then(|tree| tree.without(window));
            let tree = tree.ok_or("that window has no place in the layout")?;
            let mut tree = tree.with_beside(window, other, side, 0.5);
            self.sizes(&mut tree, window, width, height);
            return self.lay_out(there, &tree);
        }
        let now = self.window(window)?;
        let placed = to.is_some_and(|to| side(to).is_some() || to == Spot::Center);
        if now.floating && (sized || placed) {
            let to = floating_at(Area::of(&now), self.room(&now)?, to, width, height);
            self.hyprland.place(window, to)?;
            return Ok(());
        }
        if !sized && !placed {
            return Ok(());
        }
        let workspace = now.workspace.id;
        let mut tree = self
            .tree(workspace)?
            .ok_or("that window has no place in the layout")?;
        let window = self.tile(window);
        if let Some(side) = to.and_then(side) {
            match tree.clone().without(window) {
                Some(others) => {
                    let share = match side.axis() {
                        Axis::Row => width,
                        Axis::Column => height,
                    };
                    tree = others.with_at_side(window, side, share.unwrap_or(0.5));
                }
                None => self.notes.push(
                    "it is the only tile there, so it has all of the room at every side: let it float to have \
                     less"
                        .into(),
                ),
            }
        }
        if tree.windows().len() > 1 {
            self.sizes(&mut tree, window, width, height);
        }
        self.lay_out(workspace, &tree)
    }

    fn sizes(&mut self, tree: &mut Tree, window: Address, width: Option<f64>, height: Option<f64>) {
        let axes = [
            (width, Axis::Row, "width", "beside"),
            (height, Axis::Column, "height", "above or below"),
        ];
        for (share, axis, name, where_) in axes {
            let Some(share) = share else { continue };
            // All of it is what one has that nothing is beside.
            if !tree.give(window, axis, share) && share < 1.0 {
                self.notes.push(format!(
                    "its {name} stays, as no window is {where_} it to take the rest: place it at a side first, or \
                     let it float"
                ));
            }
        }
    }

    fn swap(&mut self, window: Address, other: Address) -> Result<(), Error> {
        let there = home(&self.window(other)?);
        self.bring(other, there)?;
        self.uncover(there)?;
        self.uncover(self.window(window)?.workspace.id)?;
        let (one, two) = (self.window(window)?, self.window(other)?);
        match (one.floating, two.floating) {
            (false, false) => self.hyprland.swap(window, other)?,
            (true, true) if one.workspace.id == two.workspace.id => {
                self.hyprland.place(window, Area::of(&two))?;
                self.hyprland.place(other, Area::of(&one))?;
            }
            _ => {
                return Err(
                    "not done: only two tiles can be swapped, or two that float on one workspace"
                        .into(),
                );
            }
        }
        self.look()
    }
}

/// What was asked for, with its windows found among those there are.
struct Asked {
    window: Option<Address>,
    beside: Option<Address>,
    columns: Vec<Vec<Address>>,
}

/// What is wrong with what was asked, in words for a model.
fn mistaken(asked: &Arrange) -> Option<&'static str> {
    let size = asked.width.is_some() || asked.height.is_some();
    let nothing = asked.to.is_none() && !size && asked.workspace.is_none();
    if asked.window.is_none() && asked.columns.is_empty() {
        Some("say which window, or the columns of several")
    } else if asked.window.is_none() && (asked.to.is_some() || size) {
        Some("say which window that is for")
    } else if asked.columns.is_empty() && nothing {
        Some("say what is to become of the window: to, width, height or workspace")
    } else if asked.beside.is_some() && asked.beside == asked.window {
        Some("a window can't be beside itself")
    } else if asked.beside.is_some()
        && !asked
            .to
            .is_some_and(|to| side(to).is_some() || to == Spot::Swap)
    {
        Some("beside goes with to left, right, top, bottom or swap")
    } else if asked.beside.is_none() && asked.to == Some(Spot::Swap) {
        Some("swap takes the other window as beside")
    } else if size && matches!(asked.to, Some(Spot::Maximized | Spot::Hidden)) {
        Some("a window that is maximized or hidden has no width or height of its own")
    } else if (asked.width.iter().chain(&asked.height)).any(|share| !(1..=100).contains(share)) {
        Some("width and height are percent of the screen, from 1 to 100")
    } else if asked
        .workspace
        .is_some_and(|n| !(1..=MAX_WORKSPACE).contains(&n))
    {
        Some("workspaces are numbered from 1 to 99")
    } else {
        let all: Vec<&String> = asked.columns.iter().flatten().collect();
        let once: BTreeSet<&String> = all.iter().copied().collect();
        (once.len() < all.len()).then_some("name each window in one place of the columns")
    }
}

impl Desktop {
    /// Arranges the windows as `asked`, and says where they are then.
    pub(crate) fn arrange(&mut self, asked: &Arrange) -> Result<Value, Error> {
        if let Some(why) = mistaken(asked) {
            return Err(format!("not done: {why}").into());
        }
        let find =
            |address: &String| -> Result<Address, Error> { Ok(self.arrangeable(address)?.address) };
        let names = Asked {
            window: asked.window.as_ref().map(find).transpose()?,
            beside: asked.beside.as_ref().map(find).transpose()?,
            columns: (asked.columns.iter())
                .map(|column| column.iter().map(find).collect())
                .collect::<Result<_, Error>>()?,
        };
        let windows = self.hyprland().windows()?;
        let mut touched: BTreeSet<i64> = asked.workspace.map(i64::from).into_iter().collect();
        for address in asked.windows() {
            let window = windows.iter().find(|w| w.address.to_string() == address);
            touched.extend(window.map(home));
        }
        // A special workspace or one with a name only has its windows maximized or let float.
        touched.retain(|workspace| *workspace > 0);
        self.goes_on(false)?;
        let hyprland = self.hyprland().clone();
        let mut hands = Hands {
            hyprland: &hyprland,
            windows: windows.clone(),
            notes: Vec::new(),
            uncovered: Vec::new(),
        };
        let trees = touched
            .iter()
            .map(|w| (*w, tree_of(&windows, *w)))
            .collect();
        let new = self.remember(windows, trees);
        let done = carry_out(&mut hands, asked, &names);
        // Whatever came of it: the places are those of now.
        hands.look()?;
        let uncovered = std::mem::take(&mut hands.uncovered);
        for (workspace, tree) in uncovered {
            let before = self.arranged_mut().last_mut();
            let known = before.and_then(|b| b.trees.iter_mut().find(|t| t.0 == workspace));
            if let Some(known) = known.filter(|t| t.1.is_none()) {
                known.1 = tree;
            }
        }
        // What was so already leaves nothing to undo.
        if new
            && self
                .arranged()
                .last()
                .is_some_and(|before| before.is_now(&hands.windows))
        {
            self.arranged_mut().pop();
        }
        done?;
        let monitors = hyprland.monitors()?;
        let own = self.own();
        let list = told(&hands.windows, &monitors, own, &touched);
        let mut result = json!({ "windows": list });
        if let Some(first) = names
            .window
            .or_else(|| names.columns.iter().flatten().next().copied())
            && let Some(window) = hands.windows.iter().find(|w| w.address == first)
        {
            result["class"] = json!(window.class);
            result["place"] = json!(place_said(window, &hands.windows, &monitors));
        }
        if !hands.notes.is_empty() {
            result["arranged_note"] = json!(hands.notes.join(". "));
        }
        Ok(result)
    }

    /// Whether the latest thing that can be undone is an arrangement, and not a setting.
    pub(crate) fn arranged_last(&self) -> bool {
        let last = self.arranged().last();
        last.is_some_and(|a| {
            a.after == self.settings().changes_made()
                && (a.request.is_none() || self.serving().is_some())
        })
    }

    /// How it was before, kept once for each request: what it did in several steps is undone at once. Whether
    /// that is new.
    fn remember(&mut self, windows: Vec<Window>, trees: Vec<(i64, Option<Tree>)>) -> bool {
        let (request, after) = (self.serving(), self.settings().changes_made());
        let windows = (windows.into_iter())
            .filter(|w| trees.iter().any(|t| t.0 == home(w)))
            .collect();
        let new = Arranged {
            request,
            after,
            windows,
            trees,
        };
        keep(self.arranged_mut(), new)
    }

    /// Puts the windows back as they were before the latest arrangement: those that are open still, on the
    /// workspaces it touched. Not while another chat works in one that would go elsewhere.
    pub(crate) fn unarrange(&mut self) -> Result<Value, Error> {
        let hyprland = self.hyprland().clone();
        let windows = hyprland.windows()?;
        let before = self.arranged().last().ok_or("nothing was arranged")?;
        for now in &windows {
            let was = before.windows.iter().find(|w| w.address == now.address);
            if was.is_some_and(|was| has_gone(was, now)) {
                self.not_held(now)?;
            }
        }
        let before = self.arranged_mut().pop().ok_or("nothing was arranged")?;
        let mut hands = Hands {
            hyprland: &hyprland,
            windows,
            notes: Vec::new(),
            uncovered: Vec::new(),
        };
        let mut done = Ok(());
        for was in &before.windows {
            done = done.and(hands.back(was));
        }
        for (workspace, tree) in &before.trees {
            let Some(tree) = tree else { continue };
            done = done.and(hands.again(*workspace, tree));
        }
        for was in before.windows.iter().filter(|w| w.fullscreen > 0) {
            if hands
                .window(was.address)
                .is_ok_and(|now| now.fullscreen != was.fullscreen)
            {
                done = done.and(hands.cover(was));
            }
        }
        hands.look()?;
        done?;
        let touched = before.trees.iter().map(|t| t.0).collect();
        let list = told(&hands.windows, &hyprland.monitors()?, self.own(), &touched);
        Ok(json!({ "arranged_back": true, "windows": list }))
    }
}

impl Hands<'_> {
    /// `was` is where it was, but for its place in the layout.
    fn back(&mut self, was: &Window) -> Result<(), Error> {
        let Ok(now) = self.window(was.address) else {
            return Ok(());
        };
        if now.fullscreen > 0 && was.fullscreen == 0 {
            self.hyprland.maximize(was.address, false)?;
            self.look()?;
        }
        if now.workspace != was.workspace {
            self.bring(was.address, home(was))?;
        }
        self.float(was.address, was.floating)?;
        let now = self.window(was.address)?;
        if was.floating && was.fullscreen == 0 && (now.at, now.size) != (was.at, was.size) {
            self.hyprland.place(was.address, Area::of(was))?;
        }
        if is_hidden(was) && !is_hidden(&now) {
            self.hyprland.hide(was.address)?;
        }
        self.look()
    }

    /// The tiles of `workspace` are as in `tree`, without those that are gone; one that came since is on the right.
    fn again(&mut self, workspace: i64, tree: &Tree) -> Result<(), Error> {
        let Some(now) = self.tree(workspace)? else {
            return Ok(());
        };
        let there = now.windows();
        let mut wanted = Some(tree.clone());
        for window in tree.windows() {
            if !there.contains(&window) {
                wanted = wanted.and_then(|tree| tree.without(window));
            }
        }
        let Some(mut wanted) = wanted else {
            return Ok(());
        };
        for window in there {
            if !tree.windows().contains(&window) {
                wanted = wanted.with_at_side(window, Side::Right, 1.0 / 3.0);
            }
        }
        self.lay_out(workspace, &wanted)
    }
}

fn carry_out(hands: &mut Hands<'_>, asked: &Arrange, names: &Asked) -> Result<(), Error> {
    let share = |percent: Option<u8>| percent.map(|percent| f64::from(percent) / 100.0);
    let (width, height) = (share(asked.width), share(asked.height));
    if !names.columns.is_empty() {
        let first = names
            .columns
            .iter()
            .flatten()
            .next()
            .ok_or("columns names no window")?;
        let there = home(&hands.window(*first)?);
        let there = asked.workspace.map_or(there, i64::from);
        if there <= 0 {
            return Err(
                "not done: that workspace has no number: say to which one the windows go".into(),
            );
        }
        hands.columns(there, &names.columns)?;
    }
    let Some(window) = names.window else {
        return Ok(());
    };
    if let Some(workspace) = asked.workspace {
        // It stays hidden if nothing is said of that.
        let now = hands.window(window)?;
        if home(&now) != i64::from(workspace) {
            hands.bring(window, workspace.into())?;
        }
        if asked.to.is_none() && width.is_none() && height.is_none() {
            return Ok(());
        }
    }
    hands.one(window, asked.to, names.beside, width, height)
}

/// The windows of the workspaces `touched`, each with its place.
fn told(
    windows: &[Window],
    monitors: &[Monitor],
    own: &Own,
    touched: &BTreeSet<i64>,
) -> Vec<Value> {
    let there = windows
        .iter()
        .filter(|w| w.mapped && !w.hidden && touched.contains(&home(w)));
    let mut there: Vec<&Window> = there.collect();
    there.sort_by_key(|w| (home(w), is_hidden(w), w.at));
    (there.into_iter())
        .map(|w| {
            json!({
                "address": w.address.to_string(),
                "class": w.class,
                "title": own.title(w),
                "workspace": home(w),
                "place": place_said(w, windows, monitors),
            })
        })
        .collect()
}

/// What was arranged, in words for people.
pub fn said(action: &Action, result: &Value) -> String {
    let Action::Arrange(asked) = action else {
        return String::new();
    };
    let class = result["class"].as_str().unwrap_or("the window");
    let workspace = asked.workspace.map(|n| format!(" to workspace {n}"));
    match asked.to {
        _ if asked.window.is_none() || !asked.columns.is_empty() => "Arranged the windows".into(),
        Some(Spot::Maximized) => format!("Maximized {class}"),
        Some(Spot::Hidden) => format!("Hid {class}"),
        Some(Spot::Swap) => format!("Swapped {class} with another window"),
        to => {
            let mut said = match (to, workspace) {
                (_, Some(workspace)) => format!("Moved {class}{workspace}"),
                (None, None) => format!("Sized {class}"),
                (Some(_), None) => format!("Placed {class}"),
            };
            if let Some(place) = result["place"].as_str().filter(|p| !p.is_empty()) {
                said += &format!(": {place}");
            }
            said
        }
    }
}

/// What the model is told of the windows once they are arranged: `number` gives the one a window has in what it
/// saw last.
pub fn places_told(result: &Value, number: impl Fn(&str) -> Option<usize>) -> String {
    let mut text = String::new();
    for w in result["windows"].as_array().into_iter().flatten() {
        let numbered = number(w["address"].as_str().unwrap_or_default());
        let name = numbered.map_or("- ".to_owned(), |n| format!("- window {n}: "));
        text += &format!(
            "{name}{} {} on workspace {}: {}\n",
            w["class"].as_str().unwrap_or("?"),
            w["title"],
            w["workspace"],
            w["place"].as_str().unwrap_or("?"),
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: Area = Area {
        x: 0.0,
        y: 40.0,
        width: 1720.0,
        height: 980.0,
    };

    fn one(to: Option<Spot>) -> Arrange {
        Arrange {
            window: Some("0x1".into()),
            to,
            ..Arrange::default()
        }
    }

    #[test]
    fn a_floating_window_goes_where_it_is_told() {
        let window = Area {
            x: 600.0,
            y: 300.0,
            width: 400.0,
            height: 300.0,
        };
        let at = |to, width, height| {
            let a = floating_at(window, ROOM, to, width, height);
            [a.x, a.y, a.width, a.height]
        };
        // Half of the room at a side, and what was said otherwise.
        assert_eq!(at(Some(Spot::Left), None, None), [10.0, 50.0, 850.0, 960.0]);
        let third = at(Some(Spot::Right), Some(0.3), None);
        assert_eq!(third, [1200.0, 50.0, 510.0, 960.0]);
        assert_eq!(
            at(Some(Spot::Bottom), None, None),
            [10.0, 530.0, 1700.0, 480.0]
        );
        // In the middle as large as it is, or as told.
        assert_eq!(
            at(Some(Spot::Center), None, None),
            [660.0, 380.0, 400.0, 300.0]
        );
        // Around its own middle, and never off the screen.
        assert_eq!(at(None, Some(0.5), None), [375.0, 300.0, 850.0, 300.0]);
        assert_eq!(at(None, Some(1.0), Some(1.0)), [10.0, 50.0, 1700.0, 960.0]);
    }

    #[test]
    fn what_makes_no_sense_is_told() {
        assert!(
            mistaken(&Arrange::default())
                .unwrap()
                .contains("which window")
        );
        assert!(mistaken(&one(None)).unwrap().contains("what is to become"));
        assert!(mistaken(&one(Some(Spot::Swap))).unwrap().contains("beside"));
        assert_eq!(mistaken(&one(Some(Spot::Maximized))), None);
        let mut asked = one(Some(Spot::Left));
        asked.beside = Some("0x1".into());
        assert!(mistaken(&asked).unwrap().contains("itself"));
        asked.beside = Some("0x2".into());
        assert_eq!(mistaken(&asked), None);
        asked.width = Some(0);
        assert!(mistaken(&asked).unwrap().contains("percent"));
        asked.width = Some(30);
        asked.to = Some(Spot::Hidden);
        assert!(mistaken(&asked).is_some());
        let columns = |columns: &[&[&str]]| Arrange {
            columns: (columns.iter())
                .map(|column| column.iter().map(|w| (*w).to_owned()).collect())
                .collect(),
            ..Arrange::default()
        };
        assert_eq!(mistaken(&columns(&[&["0x1"], &["0x2", "0x3"]])), None);
        assert!(
            mistaken(&columns(&[&["0x1"], &["0x1"]]))
                .unwrap()
                .contains("one place")
        );
    }

    /// A tile of workspace 2.
    fn window(address: &str, x: i32) -> Window {
        let json = json!({
            "address": address, "mapped": true, "hidden": false, "at": [x, 51], "size": [847, 958],
            "workspace": { "id": 2, "name": "2" }, "floating": false, "monitor": 0, "class": "",
            "title": "", "initialClass": "", "initialTitle": "", "pid": 1, "xwayland": false,
            "fullscreen": 0, "focusHistoryID": 0,
        });
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn what_a_request_did_in_several_steps_is_undone_at_once() {
        let step = |request, after, windows: &[Window], workspaces: &[i64]| Arranged {
            request,
            after,
            windows: windows.to_vec(),
            trees: workspaces
                .iter()
                .map(|w| (*w, tree_of(windows, *w)))
                .collect(),
        };
        let first = [window("0x1", 11), window("0x2", 870)];
        let mut all = Vec::new();
        assert!(keep(&mut all, step(Some(7), 0, &first, &[2])));
        // The second step finds one moved by the first, and touches another workspace.
        let mut moved = window("0x1", 400);
        moved.floating = true;
        let mut other = window("0x3", 11);
        other.workspace.id = 4;
        assert!(!keep(&mut all, step(Some(7), 0, &[moved, other], &[2, 4])));
        assert_eq!(all.len(), 1);
        let kept: Vec<_> = all[0]
            .windows
            .iter()
            .map(|w| (w.at[0], w.floating))
            .collect();
        assert_eq!(kept, [(11, false), (870, false), (11, false)]);
        assert_eq!(all[0].trees.iter().map(|t| t.0).collect::<Vec<_>>(), [2, 4]);
        // A setting changed since then, another request, and calls outside one are undone by themselves.
        assert!(keep(&mut all, step(Some(7), 1, &first, &[2])));
        assert!(keep(&mut all, step(Some(8), 1, &first, &[2])));
        assert!(keep(&mut all, step(None, 1, &first, &[2])));
        assert!(keep(&mut all, step(None, 1, &first, &[2])));
        assert_eq!(all.len(), 5);
    }

    #[test]
    fn a_window_has_gone_where_more_than_its_size_changed() {
        let was = window("0x1", 11);
        assert!(!has_gone(&was, &window("0x1", 400)));
        let gone = |change: fn(&mut Window)| {
            let mut now = window("0x1", 11);
            change(&mut now);
            has_gone(&was, &now)
        };
        assert!(gone(|w| w.workspace.id = 4));
        assert!(gone(|w| w.floating = true));
        assert!(gone(|w| w.fullscreen = 1));
    }

    #[test]
    fn a_group_is_one_tile() {
        let mut windows = [window("0x3", 870), window("0x2", 870), window("0x1", 11)];
        let there = |windows: &[Window]| tree_of(windows, 2).unwrap().windows();
        let tiles = there(&windows);
        assert_eq!(tiles, [windows[2].address, windows[1].address]);
        // In whichever order Hyprland lists them.
        windows.reverse();
        assert_eq!(there(&windows), tiles);
        assert_eq!(tree_of(&windows, 3), None);
        windows[0].fullscreen = 1;
        assert_eq!(tree_of(&windows, 2), None);
    }

    #[test]
    fn people_read_what_was_done() {
        let result = json!({ "class": "firefox", "place": "left half" });
        let words = |asked: Arrange| said(&Action::Arrange(asked), &result);
        assert_eq!(words(one(Some(Spot::Maximized))), "Maximized firefox");
        assert_eq!(words(one(Some(Spot::Hidden))), "Hid firefox");
        assert_eq!(words(one(Some(Spot::Left))), "Placed firefox: left half");
        let mut moved = one(None);
        moved.workspace = Some(3);
        assert_eq!(words(moved), "Moved firefox to workspace 3: left half");
        let columns = vec![vec!["0x1".to_owned()], vec!["0x2".to_owned()]];
        let all = Arrange {
            columns,
            ..Arrange::default()
        };
        assert_eq!(words(all), "Arranged the windows");
    }
}
