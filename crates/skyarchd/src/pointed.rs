//! Where the agent acts, told to the shell, which draws the agent's own pointer there ([`skyarch_hypr::Pointed`]).
//! The person's pointer is another one, and most of what the agent does moves none at all.
//!
//! What is drawn isn't for the agent: it neither sees its pointer nor waits for it. So what was told is kept for as
//! long as it may show, which is until its request is over. Changes along its way don't count as the screen's while
//! it moves or fades ([`Trails::ways`]), and in a picture for the agent the window's own is drawn over it and over its
//! way ([`Trails::patches`]), or it is taken away first where that can't be done ([`Trails::away`]).

use std::fmt;
use std::time::{Duration, Instant};

use skyarch_hypr::{
    AGENT_POINTER, Address, Layer, Monitor, POINTER_DRAGS, POINTER_FADES, POINTER_STAYS,
    POINTER_TAKES_HOLD, Pointed, Window, pointer_box,
};

use crate::own::{self, Area, Layout};

/// The shell needs a moment to draw what it is told.
const MOMENT: Duration = Duration::from_millis(300);
/// The longest it is on its way after what is done there: a drag, which takes longer than any glide.
const WAY: Duration = POINTER_TAKES_HOLD
    .saturating_add(POINTER_DRAGS)
    .saturating_add(MOMENT);
/// From then on it rests, and nothing of it changes.
const RESTS: Duration = WAY
    .saturating_add(POINTER_STAYS)
    .saturating_add(POINTER_FADES);
/// The longest it still shows once its request is over, if it rested.
const LEAVES: Duration = POINTER_FADES.saturating_add(MOMENT);
/// How far off it appears, at most, where it comes from nowhere.
const NEAR: f64 = 160.0;

/// Tells the bus: where the request of this number acts, or, with `None`, that all pointers go at once.
pub type Tell = Box<dyn Fn(Option<(u32, Pointed)>) + Send>;

/// The last place of each request that runs.
#[derive(Default)]
pub struct Trails {
    tell: Option<Tell>,
    trails: Vec<Trail>,
}

#[derive(Debug)]
struct Trail {
    request: u32,
    pointed: Pointed,
    workspace: String,
    monitor: i64,
    at: Instant,
    /// The ways that it may not have been through with then.
    before: Vec<[i32; 4]>,
    /// Since when its request is over.
    over: Option<Instant>,
}

impl fmt::Debug for Trails {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(&self.trails).finish()
    }
}

/// A pointer is in the picture where the window's own can't be drawn.
#[derive(Debug, PartialEq, Eq)]
pub struct InTheWay;

impl Trails {
    /// Has `tell` told from now on.
    pub fn tell(&mut self, tell: Tell) {
        self.tell = Some(tell);
    }

    /// `request` acts in `window`. The pointer comes from where it was, if that is on the same workspace, else from
    /// nearby.
    pub fn acts(&mut self, request: u32, window: &Window, mut pointed: Pointed, now: Instant) {
        let Some(tell) = &self.tell else { return };
        let (workspace, monitor) = (&window.workspace.name, window.monitor);
        let last = self.trails.iter().position(|t| t.request == request);
        let last = last
            .map(|i| self.trails.remove(i))
            .filter(|l| (&l.workspace, l.monitor) == (workspace, monitor));
        let was = last.as_ref().map(|l| l.rests(window));
        match pointed.from {
            Some(_) => pointed.was = was,
            None => pointed.from = was.or_else(|| nearby(window, pointed.to)),
        }
        tell(Some((request, pointed.clone())));
        self.trails.push(Trail {
            request,
            pointed,
            workspace: workspace.clone(),
            monitor,
            at: now,
            before: last
                .filter(|l| l.on_its_way(now))
                .map(|l| l.way().collect())
                .unwrap_or_default(),
            over: None,
        });
    }

    /// `request` is over. Its pointer may still show for a moment, also to another one.
    pub fn over(&mut self, request: u32, now: Instant) {
        for trail in self.trails.iter_mut().filter(|t| t.request == request) {
            trail.over.get_or_insert(now);
        }
        self.trails.retain(|t| t.over.is_none() || t.changes(now));
    }

    /// Has all pointers go at once.
    pub fn away(&self) {
        if let Some(tell) = &self.tell {
            tell(None);
        }
    }

    /// Where on `monitor` the pointers are or come past, in layout coordinates: the same for as long as something of
    /// them changes, as the screen would count as changed where one has left. One that went with its window is there
    /// too. One that rests is a part of the screen like any other.
    pub fn ways(&self, monitor: &Monitor, layers: &[Layer], now: Instant) -> Vec<Area> {
        let here = || self.trails.iter().filter(|t| t.monitor == monitor.id);
        let mut ways: Vec<Area> = here()
            .filter(|t| t.changes(now))
            .flat_map(|t| t.way())
            .map(area)
            .collect();
        for listed in listed(layers, monitor) {
            let rests =
                here().any(|t| !t.changes(now) && area(pointer_box(t.pointed.to)) == listed);
            if !rests && !ways.iter().any(|way| listed.within(*way)) {
                ways.push(listed);
            }
        }
        ways
    }

    /// The parts of a picture of `monitor` that show a pointer, each with the window that it is over there and is
    /// drawn within. All of the way of one that isn't through with it: the picture may be a little older than what
    /// the compositor says.
    pub fn patches(
        &self,
        layout: &Layout,
        monitor: &Monitor,
        now: Instant,
    ) -> Result<Vec<(Window, Area)>, InTheWay> {
        let mut patches = Vec::new();
        for layer in listed(&layout.layers, monitor) {
            let rests = |t: &&Trail| {
                let spot = t
                    .pointed
                    .spot(&layout.monitors, &layout.windows, &layout.layers);
                spot.is_some_and(|spot| area(pointer_box(spot.place)) == layer)
            };
            let on_its_way =
                |t: &&Trail| t.on_its_way(now) && t.way().any(|part| layer.within(area(part)));
            let resting = self.trails.iter().find(rests);
            let trail = resting
                .or_else(|| self.trails.iter().find(on_its_way))
                .ok_or(InTheWay)?;
            if resting.is_some() {
                patches.push(rest(layout, monitor, trail.pointed.window, layer).ok_or(InTheWay)?);
            }
            if trail.on_its_way(now) {
                for part in trail.way().map(area) {
                    match over(layout, monitor, part) {
                        Some(patch) => patches.push(patch),
                        None if resting.is_none() && part.meets(layer) => return Err(InTheWay),
                        None => {}
                    }
                }
            }
        }
        // Each window's together: its picture is taken once.
        patches.sort_by_key(|(window, _)| window.address);
        Ok(patches)
    }
}

/// The part of `layer`, a pointer's that rests, that is drawn within the window at `address`, if that window's own
/// picture has what is there.
fn rest(
    layout: &Layout,
    monitor: &Monitor,
    address: Address,
    layer: Area,
) -> Option<(Window, Area)> {
    let window = layout.windows.iter().find(|w| w.address == address)?;
    let place = Area::new(window.at, window.size);
    let drawn = layer.cut(place)?;
    // Of a menu past the window's edge, of what lies over the window and on a turned monitor the
    // window's picture says nothing, and which part it has isn't known where it leaves the screen.
    let [x, y] = layer.at().map(|v| v + skyarch_hypr::POINTER_SIZE / 2);
    let known = window.contains(x, y)
        && !covered(layout, window, drawn)
        && monitor.transform == 0
        && place.within(Area::of(monitor));
    known.then(|| (window.clone(), drawn))
}

/// The window that all of `part` of the screen shows, if it is one alone. Not of skyarch's own surfaces, which are
/// covered in the picture.
fn over(layout: &Layout, monitor: &Monitor, part: Area) -> Option<(Window, Area)> {
    let place = |w: &Window| Area::new(w.at, w.size);
    let window = layout.windows.iter().find(|w| {
        w.mapped
            && crate::desktop::shown(w, &layout.monitors)
            && part.within(place(w))
            && !covered(layout, w, part)
    })?;
    let panel = layout.layers.iter().any(|l| {
        l.monitor == monitor.name
            && l.over_windows()
            && !l.namespace.starts_with("skyarch")
            && Area::new(l.at, l.size).meets(part)
    });
    let known = !panel && monitor.transform == 0 && place(window).within(Area::of(monitor));
    known.then(|| (window.clone(), part))
}

/// Whether another window lies over `part` of `window`.
fn covered(layout: &Layout, window: &Window, part: Area) -> bool {
    layout.windows.iter().any(|w| {
        w.address != window.address
            && w.mapped
            && crate::desktop::shown(w, &layout.monitors)
            && Area::new(w.at, w.size).meets(part)
            && own::over(&layout.windows, w, window.address)
    })
}

/// Where a pointer appears that comes from nowhere: a little off `to`, on the side of the window's middle.
fn nearby(window: &Window, to: [i32; 2]) -> Option<[i32; 2]> {
    let off = [0, 1].map(|i| f64::from(window.at[i] + window.size[i] / 2 - to[i]));
    let length = off[0].hypot(off[1]);
    let part = (NEAR / length).min(1.0);
    (length >= 1.0).then(|| [0, 1].map(|i| to[i] + (off[i] * part).round() as i32))
}

impl Trail {
    /// Where it is once there: it goes with its window.
    fn rests(&self, window: &Window) -> [i32; 2] {
        let to = self.pointed.to;
        match window.address == self.pointed.window {
            true => [0, 1].map(|i| to[i] + window.at[i] - self.pointed.at[i]),
            false => to,
        }
    }

    fn on_its_way(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.at) < WAY
    }

    /// Whether something of it may move, fade or go.
    fn changes(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.at) < RESTS
            || self
                .over
                .is_some_and(|over| now.saturating_duration_since(over) < LEAVES)
    }

    fn way(&self) -> impl Iterator<Item = [i32; 4]> {
        self.before.iter().copied().chain(self.pointed.way())
    }
}

/// The pointers that are up on `monitor`.
pub fn listed(layers: &[Layer], monitor: &Monitor) -> impl Iterator<Item = Area> {
    layers
        .iter()
        .filter(|l| l.namespace == AGENT_POINTER && l.monitor == monitor.name)
        .map(|l| Area::new(l.at, l.size))
}

fn area([x, y, width, height]: [i32; 4]) -> Area {
    Area::new([x, y], [width, height])
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use serde_json::json;
    use skyarch_hypr::Deed;

    use super::*;

    fn monitor(transform: u8) -> Monitor {
        serde_json::from_value(json!({
            "id": 0, "name": "DP-0", "description": "", "width": 3000, "height": 2000,
            "refreshRate": 60.0, "x": 0, "y": 0, "scale": 2.0, "transform": transform,
            "focused": true, "disabled": false, "activeWorkspace": { "id": 1, "name": "1" },
        }))
        .unwrap()
    }

    fn window(address: &str, at: [i32; 2], size: [i32; 2], workspace: &str) -> Window {
        serde_json::from_value(json!({
            "address": address, "mapped": true, "hidden": false, "at": at, "size": size,
            "workspace": { "id": 1, "name": workspace }, "floating": false, "monitor": 0,
            "class": "app", "title": "", "initialClass": "app", "initialTitle": "", "pid": 7,
            "xwayland": false, "fullscreen": 0, "focusHistoryID": 1,
        }))
        .unwrap()
    }

    fn click(window: &Window, to: [i32; 2]) -> Pointed {
        Pointed {
            deed: Deed::Left,
            from: None,
            was: None,
            to,
            window: window.address,
            at: window.at,
            size: window.size,
            rough: false,
        }
    }

    fn pointer(place: [i32; 2]) -> Layer {
        let [x, y, width, height] = pointer_box(place);
        Layer {
            monitor: "DP-0".into(),
            level: 3,
            at: [x, y],
            size: [width, height],
            namespace: AGENT_POINTER.into(),
            pid: 1,
        }
    }

    fn trails() -> (Trails, mpsc::Receiver<Option<(u32, Pointed)>>) {
        let (sender, told) = mpsc::channel();
        let mut trails = Trails::default();
        trails.tell(Box::new(move |what| sender.send(what).unwrap()));
        (trails, told)
    }

    #[test]
    fn it_comes_from_where_it_was_on_the_same_workspace() {
        let (mut trails, told) = trails();
        let here = window("0x1", [0, 40], [700, 900], "1");
        let there = window("0x2", [0, 40], [700, 900], "2");
        let now = Instant::now();
        let from = || told.try_recv().unwrap().unwrap().1.from;
        // From nearby, on the side of the window's middle, or from there.
        trails.acts(1, &here, click(&here, [350, 890]), now);
        assert_eq!(from(), Some([350, 730]));
        trails.acts(1, &here, click(&here, [100, 100]), now);
        assert_eq!(from(), Some([350, 890]));
        trails.acts(1, &here, click(&here, [300, 200]), now);
        assert_eq!(from(), Some([100, 100]));
        // Another chat has its own.
        trails.acts(2, &here, click(&here, [350, 480]), now);
        assert_eq!(from(), Some([350, 490]));
        trails.acts(1, &there, click(&there, [350, 100]), now);
        assert_eq!(from(), Some([350, 260]));
        // It went with its window.
        let mut moved = there.clone();
        moved.at = [20, 50];
        trails.acts(1, &moved, click(&moved, [40, 60]), now);
        assert_eq!(from(), Some([370, 110]));
        // A drag begins where it begins.
        let mut drag = click(&there, [400, 60]);
        drag.from = Some([200, 60]);
        trails.acts(1, &there, drag, now);
        let told = told.try_recv().unwrap().unwrap().1;
        assert_eq!((told.was, told.from), (Some([20, 50]), Some([200, 60])));
    }

    #[test]
    fn its_way_stays_the_same_until_it_rests() {
        let (mut trails, _told) = trails();
        let here = window("0x1", [0, 40], [700, 900], "1");
        let start = Instant::now();
        trails.acts(1, &here, click(&here, [100, 100]), start);
        let now = start + WAY;
        trails.acts(1, &here, click(&here, [500, 300]), now);
        let before = trails.ways(&monitor(0), &[], now);
        assert!(before.len() > 5);
        let halfway = trails.ways(&monitor(0), &halfway_there(), now);
        assert_eq!(halfway, before);
        // It went with its window.
        let moved = trails.ways(&monitor(0), &[pointer([600, 800])], now);
        assert_eq!(moved.len(), before.len() + 1);
        // At rest it is a part of the screen, for as long as its request goes on, but not where nobody knows it.
        let later = now + RESTS;
        let there = [pointer([500, 300])];
        assert_eq!(trails.ways(&monitor(0), &there, later), []);
        assert_eq!(trails.ways(&monitor(0), &halfway_there(), later).len(), 1);
        // It fades once that is over.
        trails.over(1, later);
        assert_eq!(trails.ways(&monitor(0), &there, later), before);
        trails.over(1, later + LEAVES);
        assert!(trails.trails.is_empty());
    }

    fn halfway_there() -> [Layer; 1] {
        [pointer(skyarch_hypr::along(
            [[100, 100], [500, 300]],
            0.5,
            false,
        ))]
    }

    #[test]
    fn a_way_it_wasnt_through_with_counts_too() {
        let (mut trails, _told) = trails();
        let here = window("0x1", [0, 40], [700, 900], "1");
        let now = Instant::now();
        trails.acts(1, &here, click(&here, [100, 100]), now);
        let soon = now + Duration::from_millis(50);
        trails.acts(1, &here, click(&here, [600, 100]), soon);
        let first = trails.ways(&monitor(0), &[], soon);
        trails.acts(1, &here, click(&here, [600, 800]), soon);
        let both = trails.ways(&monitor(0), &[], soon);
        assert!(first.iter().all(|part| both.contains(part)) && both.len() > first.len());
        trails.acts(1, &here, click(&here, [100, 800]), soon + WAY);
        let last = trails.ways(&monitor(0), &[], soon + WAY);
        assert!(!last.contains(&first[0]), "it was there by then");
    }

    #[test]
    fn the_windows_own_picture_is_drawn_over_it_where_that_is_what_is_there() {
        let (mut trails, _told) = trails();
        let here = window("0x1", [10, 40], [700, 900], "1");
        let start = Instant::now();
        trails.acts(1, &here, click(&here, [100, 50]), start);
        let now = start + WAY;
        let layout = |windows: &[&Window], layers: &[Layer], transform| Layout {
            monitors: vec![monitor(transform)],
            windows: windows.iter().map(|w| (*w).clone()).collect(),
            layers: layers.to_vec(),
        };
        let patches = |layout: &Layout| trails.patches(layout, &layout.monitors[0], now);
        // Nothing while it isn't up, and what is in the window once it is.
        assert_eq!(patches(&layout(&[&here], &[], 0)), Ok(vec![]));
        let up = [pointer([100, 50])];
        let drawn = Area::new([68, 40], [64, 42]);
        assert_eq!(
            patches(&layout(&[&here], &up, 0)),
            Ok(vec![(here.clone(), drawn)])
        );
        // It is elsewhere, its window has closed, something lies over that, or the monitor is turned.
        let way = [pointer([90, 50])];
        assert_eq!(patches(&layout(&[&here], &way, 0)), Err(InTheWay));
        assert_eq!(patches(&layout(&[], &up, 0)), Err(InTheWay));
        let mut over = window("0x2", [120, 60], [300, 300], "1");
        over.floating = true;
        assert_eq!(patches(&layout(&[&here, &over], &up, 0)), Err(InTheWay));
        (over.workspace.id, over.workspace.name) = (2, "2".into());
        assert!(patches(&layout(&[&here, &over], &up, 0)).is_ok());
        assert_eq!(patches(&layout(&[&here], &up, 1)), Err(InTheWay));
    }

    #[test]
    fn on_its_way_all_of_that_is_drawn_over() {
        let (mut trails, _told) = trails();
        let here = window("0x1", [10, 40], [700, 900], "1");
        let beside = window("0x2", [720, 40], [700, 900], "1");
        let start = Instant::now();
        trails.acts(1, &here, click(&here, [300, 400]), start);
        let now = start + RESTS;
        trails.acts(1, &here, click(&here, [600, 700]), now);
        let desk = |layer: Layer| Layout {
            monitors: vec![monitor(0)],
            windows: vec![here.clone(), beside.clone()],
            layers: vec![layer],
        };
        let patches = |trails: &Trails, place, at| {
            let desk = desk(pointer(place));
            trails.patches(&desk, &desk.monitors[0], at)
        };
        let halfway = skyarch_hypr::along([[300, 400], [600, 700]], 0.5, false);
        let drawn = patches(&trails, halfway, now).unwrap();
        assert!(drawn.len() > 5 && drawn.iter().all(|(w, _)| *w == here));
        // There, but the picture may be of just before.
        assert_eq!(
            patches(&trails, [600, 700], now).unwrap().len(),
            drawn.len() + 1
        );
        assert_eq!(patches(&trails, [600, 700], now + WAY).unwrap().len(), 1);
        assert_eq!(patches(&trails, halfway, now + WAY), Err(InTheWay));
        // Between two windows no window's picture has what is there, in each it has.
        trails.acts(1, &beside, click(&beside, [1200, 700]), now + WAY);
        let across = |part| {
            let place = skyarch_hypr::along([[600, 700], [1200, 700]], part, false);
            patches(&trails, place, now + WAY)
        };
        assert_eq!(across(0.2), Err(InTheWay));
        let there = across(0.7).unwrap();
        assert_eq!(there.first().map(|(w, _)| w), Some(&here));
        assert_eq!(there.last().map(|(w, _)| w), Some(&beside));
    }
}
