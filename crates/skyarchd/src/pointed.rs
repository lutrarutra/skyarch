//! Where the agent acts, told to the shell, which draws the agent's own pointer there ([`skyarch_hypr::Pointed`]).
//! The person's pointer is another one, and most of what the agent does moves none at all.
//!
//! What is drawn isn't for the agent: it neither sees its pointer nor waits for it. So what was told is kept for as
//! long as it may show. Changes along its way don't count as the screen's ([`Trails::ways`]), and in a picture for
//! the agent the window's own is drawn over it ([`Trails::patches`]), or it is taken away first where that can't be
//! done ([`Trails::away`]).

use std::fmt;
use std::time::{Duration, Instant};

use skyarch_hypr::{
    AGENT_POINTER, Address, Layer, Monitor, POINTER_FADES, POINTER_GLIDES, POINTER_STAYS, Pointed,
    Window, pointer_box,
};

use crate::own::{self, Area, Layout};

/// The longest it shows after what is done there: the shell needs a moment to have it up.
const SHOWS: Duration = POINTER_GLIDES
    .saturating_add(POINTER_STAYS)
    .saturating_add(POINTER_FADES)
    .saturating_add(Duration::from_millis(300));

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

    /// `request` acts in `window`. The pointer comes from where it was, if that is on the same workspace.
    pub fn acts(&mut self, request: u32, window: &Window, mut pointed: Pointed, now: Instant) {
        let Some(tell) = &self.tell else { return };
        let (workspace, monitor) = (&window.workspace.name, window.monitor);
        let last = self.trails.iter().position(|t| t.request == request);
        let last = last.map(|i| self.trails.remove(i));
        if pointed.from.is_none() {
            pointed.from = last
                .filter(|l| (&l.workspace, l.monitor) == (workspace, monitor))
                .map(|l| l.pointed.to);
        }
        tell(Some((request, pointed.clone())));
        self.trails.push(Trail {
            request,
            pointed,
            workspace: workspace.clone(),
            monitor,
            at: now,
        });
    }

    /// `request` is over. Its pointer may still show for a moment, also to another one.
    pub fn over(&mut self, request: u32, now: Instant) {
        self.trails.retain(|t| t.request != request || t.shows(now));
    }

    /// Has all pointers go at once.
    pub fn away(&self) {
        if let Some(tell) = &self.tell {
            tell(None);
        }
    }

    /// Where on `monitor` the pointers are or come past, in layout coordinates: the same for as long as they show,
    /// as the screen would count as changed where one has left. One that went with its window is there too.
    pub fn ways(&self, monitor: &Monitor, layers: &[Layer], now: Instant) -> Vec<Area> {
        let shown = self.trails.iter().filter(|t| t.shows(now));
        let mut ways: Vec<Area> = shown
            .filter(|t| t.monitor == monitor.id)
            .flat_map(|t| t.pointed.way())
            .map(area)
            .collect();
        for listed in listed(layers, monitor) {
            if !ways.iter().any(|way| listed.within(*way)) {
                ways.push(listed);
            }
        }
        ways
    }

    /// The parts of a picture of `monitor` that show a pointer, each with the window that it points into and is
    /// drawn within.
    pub fn patches(
        &self,
        layout: &Layout,
        monitor: &Monitor,
    ) -> Result<Vec<(Window, Area)>, InTheWay> {
        let whole = Area::of(monitor);
        listed(&layout.layers, monitor)
            .map(|layer| {
                let points = |t: &&Trail| {
                    let spot = t
                        .pointed
                        .spot(&layout.monitors, &layout.windows, &layout.layers);
                    spot.is_some_and(|spot| area(pointer_box(spot.place)) == layer)
                };
                let mut there = self.trails.iter().filter(points);
                let window = there
                    .next()
                    .and_then(|t| found(&layout.windows, t.pointed.window));
                let window = window.ok_or(InTheWay)?;
                let place = Area::new(window.at, window.size);
                let drawn = layer.cut(place).ok_or(InTheWay)?;
                // Of a menu past the window's edge, of what lies over the window and on a turned monitor the
                // window's picture says nothing, and which part it has isn't known where it leaves the screen.
                let [x, y] = layer.at().map(|v| v + skyarch_hypr::POINTER_SIZE / 2);
                let over = layout.windows.iter().any(|w| {
                    w.address != window.address
                        && w.mapped
                        && crate::desktop::shown(w, &layout.monitors)
                        && Area::new(w.at, w.size).meets(drawn)
                        && own::over(&layout.windows, w, window.address)
                });
                let known =
                    window.contains(x, y) && !over && monitor.transform == 0 && place.within(whole);
                known.then(|| (window.clone(), drawn)).ok_or(InTheWay)
            })
            .collect()
    }
}

impl Trail {
    fn shows(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.at) < SHOWS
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

fn found(windows: &[Window], address: Address) -> Option<&Window> {
    windows.iter().find(|w| w.address == address)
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
        trails.acts(1, &here, click(&here, [100, 100]), now);
        assert_eq!(from(), None);
        trails.acts(1, &here, click(&here, [300, 200]), now);
        assert_eq!(from(), Some([100, 100]));
        // Another chat has its own.
        trails.acts(2, &here, click(&here, [50, 60]), now);
        assert_eq!(from(), None);
        trails.acts(1, &there, click(&there, [10, 60]), now);
        assert_eq!(from(), None);
        // A drag begins where it begins.
        let mut drag = click(&there, [400, 60]);
        drag.from = Some([200, 60]);
        trails.acts(1, &there, drag, now);
        assert_eq!(from(), Some([200, 60]));
    }

    #[test]
    fn its_way_stays_the_same_until_it_has_gone() {
        let (mut trails, _told) = trails();
        let here = window("0x1", [0, 40], [700, 900], "1");
        let now = Instant::now();
        trails.acts(1, &here, click(&here, [100, 100]), now);
        trails.acts(1, &here, click(&here, [500, 300]), now);
        let before = trails.ways(&monitor(0), &[], now);
        assert!(before.len() > 5);
        let halfway = trails.ways(&monitor(0), &[pointer([300, 200])], now);
        assert_eq!(halfway, before);
        // It went with its window.
        let moved = trails.ways(&monitor(0), &[pointer([600, 800])], now);
        assert_eq!(moved.len(), before.len() + 1);
        trails.over(1, now);
        assert_eq!(trails.ways(&monitor(0), &[], now), before, "for a moment");
        assert_eq!(trails.ways(&monitor(0), &[], now + SHOWS), []);
        trails.over(1, now + SHOWS);
        assert!(trails.trails.is_empty());
    }

    #[test]
    fn the_windows_own_picture_is_drawn_over_it_where_that_is_what_is_there() {
        let (mut trails, _told) = trails();
        let here = window("0x1", [10, 40], [700, 900], "1");
        trails.acts(1, &here, click(&here, [100, 50]), Instant::now());
        let layout = |windows: &[&Window], layers: &[Layer], transform| Layout {
            monitors: vec![monitor(transform)],
            windows: windows.iter().map(|w| (*w).clone()).collect(),
            layers: layers.to_vec(),
        };
        let patches = |layout: &Layout| trails.patches(layout, &layout.monitors[0]);
        // Nothing while it isn't up, and what is in the window once it is.
        assert_eq!(patches(&layout(&[&here], &[], 0)), Ok(vec![]));
        let up = [pointer([100, 50])];
        let drawn = Area::new([68, 40], [64, 42]);
        assert_eq!(
            patches(&layout(&[&here], &up, 0)),
            Ok(vec![(here.clone(), drawn)])
        );
        // It is on its way, its window has closed, something lies over that, or the monitor is turned.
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
}
