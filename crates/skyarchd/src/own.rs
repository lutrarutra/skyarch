//! skyarch's own surfaces that hold what people say to it: the conversation card, approvals, the
//! progress card, pinned chats, the setup. No picture that goes to a model shows
//! them, nor does the text beside it: another chat's model, perhaps at another company, would read
//! them. They are covered with a plain area in the captured picture before it is encoded. The
//! person's own screenshots show them, which a rule of the compositor's couldn't tell apart.
//!
//! Hyprland lists a window or layer where it is going to be, at once, and no longer lists one that
//! closed, while both are still drawn on their way. So this keeps where each was lately
//! ([`Own::note`], on every look and, from a thread of its own, whenever something opens,
//! closes or moves), and what may still be on its way in a picture ([`Fades`]) counts as in it.
//! While the thread doesn't follow Hyprland, a surface may have come and gone unseen, and no part
//! of the screen is sure ([`Covers::unsure`]).

use std::collections::{BTreeMap, HashSet};
use std::convert::Infallible;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use skyarch_hypr::{Address, Animations, Event, EventStream, Instance, Layer, Monitor, Window};
use skyarch_wayland::Rect;

use crate::desktop::{Error, SHELL_CLASS, shown};
use crate::policy::{is_shell, runs_shell};

/// What a covered area looks like: a mid grey, on a dark screen and a light one.
pub const COVER: [u8; 3] = [128, 128, 128];
/// How long an animation is taken to last when Hyprland doesn't tell, as of a spring. Its default
/// is 0.8 s.
pub const FADE: Duration = Duration::from_millis(1200);
/// How much later than an animation's end a picture may still have its last step: the compositor
/// draws it, and the picture comes, a little after.
const DRAWN: Duration = Duration::from_millis(100);
/// How soon the layout is read again after an event (some come before the change shows in the
/// lists), and while a card is up: cards grow without an event.
const AGAIN: Duration = Duration::from_millis(250);
/// How soon Hyprland's events are followed again after that failed.
const PAUSE: Duration = Duration::from_millis(500);
/// Following that ended sooner than this belongs to the same outage.
const OUTAGE: Duration = Duration::from_secs(10);
/// The layers of skyarch's that hold nothing said to it. Any other is covered, one added later
/// too. The agent's pointer is left out of its pictures otherwise (`pointed.rs`).
const OPEN: [&str; 5] = [
    BAR,
    "skyarch-dock",
    "skyarch-apps",
    "skyarch-wallpaper",
    skyarch_hypr::AGENT_POINTER,
];
/// The bar, which has the words of a request while it runs.
const BAR: &str = "skyarch-bar";

/// The desktop as Hyprland lists it at one moment.
#[derive(Debug, Clone, Default)]
pub struct Layout {
    pub monitors: Vec<Monitor>,
    pub windows: Vec<Window>,
    pub layers: Vec<Layer>,
}

impl Layout {
    fn read(hyprland: &Instance) -> Result<Layout, Error> {
        Ok(Layout {
            monitors: hyprland.monitors()?,
            windows: hyprland.windows()?,
            layers: hyprland.layers()?,
        })
    }
}

/// A rectangle in layout coordinates; `right` and `bottom` are just outside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Area {
    pub fn new([x, y]: [i32; 2], [width, height]: [i32; 2]) -> Area {
        Area {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        }
    }

    /// Its left upper corner.
    pub fn at(self) -> [i32; 2] {
        [self.left, self.top]
    }

    /// Its width and height.
    pub fn size(self) -> [i32; 2] {
        [self.right - self.left, self.bottom - self.top]
    }

    /// Whether all of it is in `other`.
    pub fn within(self, other: Area) -> bool {
        self.with(other) == other
    }

    /// The part of it in `other`, if there is one.
    pub fn cut(self, other: Area) -> Option<Area> {
        self.meets(other).then(|| Area {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        })
    }

    /// Where `monitor` is.
    pub fn of(monitor: &Monitor) -> Area {
        let size = |pixels: u32| (f64::from(pixels) / monitor.scale).round() as i32;
        let (width, height) = (size(monitor.width), size(monitor.height));
        // Turned by a quarter, its mode's width is its height.
        let size = if monitor.transform % 2 == 1 {
            [height, width]
        } else {
            [width, height]
        };
        Area::new([monitor.x, monitor.y], size)
    }

    /// The smallest area holding both.
    pub fn with(self, other: Area) -> Area {
        Area {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    pub fn meets(self, other: Area) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }

    /// The pixels it takes of a `width` × `height` picture of `monitor`, which isn't turned, to
    /// the nearest; `None` when a part of it isn't on it.
    pub fn exact(self, monitor: &Monitor, width: u32, height: u32) -> Option<Rect> {
        let whole = Area::of(monitor);
        if self.left < whole.left
            || self.top < whole.top
            || self.right > whole.right
            || self.bottom > whole.bottom
        {
            return None;
        }
        let along = |from: i32, to: i32, start: i32, end: i32, pixels: u32| {
            let scale = f64::from(pixels) / f64::from((end - start).max(1));
            let at = |v: i32| (f64::from(v - start) * scale).round() as u32;
            (at(from), at(to) - at(from))
        };
        let (x, width) = along(self.left, self.right, whole.left, whole.right, width);
        let (y, height) = along(self.top, self.bottom, whole.top, whole.bottom, height);
        Some(Rect {
            x,
            y,
            width,
            height,
        })
    }

    /// The pixels it takes of a `width` × `height` picture of `monitor`, those it takes a part of
    /// too; `None` when it isn't on it. Any area on a turned monitor takes all of the picture,
    /// whose pixels are as the monitor scans them out.
    pub fn pixels(self, monitor: &Monitor, width: u32, height: u32) -> Option<Rect> {
        let whole = Area::of(monitor);
        // What rounding in the compositor may add.
        let area = Area {
            left: self.left - 1,
            top: self.top - 1,
            right: self.right + 1,
            bottom: self.bottom + 1,
        };
        if !area.meets(whole) {
            return None;
        }
        if monitor.transform != 0 {
            return Some(Rect {
                x: 0,
                y: 0,
                width,
                height,
            });
        }
        let along = |from: i32, to: i32, start: i32, end: i32, pixels: u32| {
            let scale = f64::from(pixels) / f64::from((end - start).max(1));
            let first = (f64::from((from - start).max(0)) * scale).floor() as u32;
            let last = (f64::from((to - start).max(0)) * scale).ceil() as u32;
            (first.min(pixels), last.min(pixels))
        };
        let (left, right) = along(area.left, area.right, whole.left, whole.right, width);
        let (top, bottom) = along(area.top, area.bottom, whole.top, whole.bottom, height);
        (left < right && top < bottom).then(|| Rect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
    }
}

/// Which surface: a window, or the layers of one name on one monitor.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Id {
    Window(Address),
    Layer { name: String, monitor: String },
}

/// Where a surface is, or was `until`.
#[derive(Debug)]
struct Place {
    id: Id,
    area: Area,
    until: Option<Instant>,
    /// When the surface last came up, or moved while it still did.
    begun: Instant,
}

/// A monitor as last seen, and when it last changed its workspace and its special workspace:
/// their windows slide across it then.
#[derive(Debug)]
struct Shows {
    area: Area,
    workspace: i64,
    special: String,
    swiped: Option<Instant>,
    dropped: Option<Instant>,
}

/// How long a surface is still drawn elsewhere than Hyprland lists it, by what happened to it.
/// A shell that fades a surface of its own does so before it closes it: that isn't in these.
#[derive(Debug, Clone, Copy)]
struct Fades {
    layer_closed: Duration,
    layer_moved: Duration,
    window_closed: Duration,
    window_moved: Duration,
    /// A workspace or the special one changed, with its windows.
    swiped: Duration,
}

impl Fades {
    fn of(animations: &Animations) -> Fades {
        let longest = |leaves: &[&str]| {
            let times = leaves.iter().map(|l| animations.time(l).unwrap_or(FADE));
            times.max().unwrap_or(FADE) + DRAWN
        };
        Fades {
            layer_closed: longest(&["layersOut", "fadeLayersOut"]),
            layer_moved: longest(&["layersIn", "layersOut"]),
            window_closed: longest(&["windowsOut", "fadeOut"]),
            window_moved: longest(&["windowsIn", "windowsMove"]),
            swiped: longest(&[
                "workspacesIn",
                "workspacesOut",
                "specialWorkspaceIn",
                "specialWorkspaceOut",
            ]),
        }
    }

    fn longest(&self) -> Duration {
        self.layer_closed
            .max(self.layer_moved)
            .max(self.window_closed)
            .max(self.window_moved)
            .max(self.swiped)
    }

    /// Until when the surface that left `place` is drawn there, on its way elsewhere if it `moved`.
    /// `None` while it hasn't left.
    fn left(&self, place: &Place, moved: bool) -> Option<Instant> {
        let at = place.until?;
        let after = match (&place.id, moved) {
            (Id::Layer { .. }, false) => self.layer_closed,
            // Hyprland puts a layer that changes at its new place at once, unless it is still
            // coming up.
            (Id::Layer { .. }, true) if self.comes_up(place.begun, at) => self.layer_moved,
            (Id::Layer { .. }, true) => DRAWN,
            // It may have gone with its workspace.
            (Id::Window(_), false) => self.window_closed.max(self.swiped),
            (Id::Window(_), true) => self.window_moved,
        };
        Some(at + after)
    }

    /// Whether a layer that `begun` to come up then still does `at` that time.
    fn comes_up(&self, begun: Instant, at: Instant) -> bool {
        begun + self.layer_moved > at
    }
}

impl Default for Fades {
    fn default() -> Fades {
        Fades::of(&Animations::default())
    }
}

#[derive(Debug, Default)]
struct Seen {
    places: Vec<Place>,
    fades: Fades,
    /// Since when Hyprland's events are followed; `None` while they aren't.
    followed: Option<Instant>,
    monitors: BTreeMap<String, Shows>,
    /// The processes of the shell.
    pids: HashSet<i64>,
}

/// What a picture must not show.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Covers {
    /// The surfaces there now; a window's with its address.
    pub now: Vec<(Option<Address>, Area)>,
    /// Where one may still be drawn that closed or moved, and until when.
    pub lately: Vec<(Area, Instant)>,
    /// Set when one may be anywhere, as nothing followed what opened and closed: when to look
    /// again.
    pub unsure: Option<Instant>,
}

/// See the module's documentation.
#[derive(Debug, Default)]
pub struct Own {
    seen: Mutex<Seen>,
    /// Held while the layout is read and noted, so that an older one is never noted last.
    reading: Mutex<()>,
}

impl Own {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Reads the layout and keeps where the surfaces are in it.
    pub fn look(&self, hyprland: &Instance) -> Result<Layout, Error> {
        Ok(self.read(hyprland)?.0)
    }

    /// [`Own::look`], which says too whether a layer is among them.
    fn read(&self, hyprland: &Instance) -> Result<(Layout, bool), Error> {
        let _order = self.reading.lock().unwrap_or_else(|e| e.into_inner());
        let layout = Layout::read(hyprland)?;
        let layer = self.note(&layout, Instant::now());
        Ok((layout, layer))
    }

    /// What opens and closes is followed from `now` on, or no longer.
    fn follow(&self, now: Option<Instant>) {
        self.seen().followed = now;
    }

    /// Takes over how long Hyprland's animations take, or the longest if it doesn't tell.
    fn time(&self, hyprland: &Instance) {
        self.seen().fades = Fades::of(&hyprland.animations().unwrap_or_default());
    }

    /// Keeps where the surfaces are in `layout`, read `now`. True while one of them is a layer.
    fn note(&self, layout: &Layout, now: Instant) -> bool {
        let shell: Vec<&Layer> = layout.layers.iter().filter(|l| is_shell(l)).collect();
        let mut seen = self.seen();
        let seen = &mut *seen;
        let longest = seen.fades.longest();
        seen.pids = shell.iter().map(|l| l.pid).collect();
        let layers = shell
            .iter()
            .filter(|l| !OPEN.contains(&l.namespace.as_str()))
            .map(|l| {
                let id = Id::Layer {
                    name: l.namespace.clone(),
                    monitor: l.monitor.clone(),
                };
                (id, Area::new(l.at, l.size))
            });
        let windows = layout
            .windows
            .iter()
            .filter(|w| w.mapped && shown(w, &layout.monitors) && holds(&seen.pids, w))
            .map(|w| (Id::Window(w.address), Area::new(w.at, w.size)));
        let there: Vec<(Id, Area)> = layers.chain(windows).collect();
        seen.places
            .retain(|p| p.until.is_none_or(|at| at + 2 * longest > now));
        for place in seen.places.iter_mut().filter(|p| p.until.is_none()) {
            if !there
                .iter()
                .any(|(id, a)| (id, a) == (&place.id, &place.area))
            {
                place.until = Some(now);
            }
        }
        let layer = there.iter().any(|(id, _)| matches!(id, Id::Layer { .. }));
        for (id, area) in there {
            let known = |p: &Place| p.until.is_none() && p.id == id && p.area == area;
            if seen.places.iter().any(known) {
                continue;
            }
            let moved = seen
                .places
                .iter()
                .find(|p| p.id == id && p.until == Some(now));
            let begun = moved
                .map(|p| p.begun)
                .filter(|begun| !seen.fades.comes_up(*begun, now));
            seen.places.push(Place {
                id,
                area,
                until: None,
                begun: begun.unwrap_or(now),
            });
        }
        for m in layout.monitors.iter().filter(|m| !m.disabled) {
            let (workspace, special) = (m.active_workspace.id, &m.special_workspace.name);
            let shows = seen
                .monitors
                .entry(m.name.clone())
                .or_insert_with(|| Shows {
                    area: Area::of(m),
                    workspace,
                    special: special.clone(),
                    swiped: None,
                    dropped: None,
                });
            shows.area = Area::of(m);
            if shows.workspace != workspace {
                shows.workspace = workspace;
                shows.swiped = Some(now);
            }
            if shows.special != *special {
                shows.special = special.clone();
                shows.dropped = Some(now);
            }
        }
        layer
    }

    /// What a picture of the screen as it was at `taken` must not show.
    pub fn covers(&self, taken: Instant) -> Covers {
        let seen = self.seen();
        let fades = &seen.fades;
        let mut covers = Covers {
            unsure: match seen.followed {
                Some(since) => Some(since + fades.longest()).filter(|sure| *sure > taken),
                None => Some(taken + AGAIN),
            },
            ..Covers::default()
        };
        let there = |id: &Id| seen.places.iter().any(|p| p.until.is_none() && p.id == *id);
        // Until when it may be drawn there, if it is elsewhere or gone now.
        let left = |p: &Place| fades.left(p, there(&p.id));
        let drawn: Vec<&Place> = seen
            .places
            .iter()
            .filter(|p| left(p).is_none_or(|until| until > taken))
            .collect();
        let swipe = |at: Option<Instant>| at.map(|at| at + fades.swiped).filter(|u| *u > taken);
        for (i, place) in drawn.iter().enumerate() {
            let window = match place.id {
                Id::Window(address) => Some(address),
                Id::Layer { .. } => None,
            };
            if place.until.is_none() {
                covers.now.push((window, place.area));
            }
            // Each surface once: all of the way between the places it was at.
            if drawn[..i].iter().any(|p| p.id == place.id) {
                continue;
            }
            let places = || drawn.iter().filter(|p| p.id == place.id);
            let way = places().fold(place.area, |all, p| all.with(p.area));
            if let Some(until) = places().filter_map(|p| left(p)).max() {
                covers.lately.push((way, until));
            }
            // A workspace's windows slide in and out with it, left or right, and the special
            // one's up or down.
            for shows in seen.monitors.values() {
                let (swiped, dropped) = (swipe(shows.swiped), swipe(shows.dropped));
                let Some(until) = swiped.max(dropped) else {
                    continue;
                };
                if window.is_none() || !way.meets(shows.area) {
                    continue;
                }
                let mut slid = way;
                if swiped.is_some() {
                    slid.left = slid.left.min(shows.area.left);
                    slid.right = slid.right.max(shows.area.right);
                }
                if dropped.is_some() {
                    slid.top = slid.top.min(shows.area.top);
                    slid.bottom = slid.bottom.max(shows.area.bottom);
                }
                covers.lately.push((slid, until));
            }
        }
        covers
    }

    /// Whether `window` is one of skyarch's.
    pub fn holds(&self, window: &Window) -> bool {
        holds(&self.seen().pids, window)
    }

    /// `window`'s title as a model may read it: nothing of what one of skyarch's says.
    pub fn title<'w>(&self, window: &'w Window) -> &'w str {
        if self.holds(window) {
            "skyarch"
        } else {
            &window.title
        }
    }
}

/// The class of the settings' windows, and how the title begins of those that only the person uses: where an
/// agent could be let spend their money or reach a service (skyarch-settings' `pieces::PERSONS`).
pub const SETTINGS_CLASS: &str = "ai.skyarch.Settings";
const PERSONS: &str = "Settings: ";

/// Whether `window` is one of the shell's, whatever the desktop looked like before: by its class, or
/// by its program, since GTK gives a window that isn't its application's the program's name. The
/// settings' pages about agents, services and models count as such too.
pub fn is_shells(window: &Window) -> bool {
    window.class == SHELL_CLASS || is_persons(window) || runs_shell(window.pid)
}

fn is_persons(window: &Window) -> bool {
    window.class == SETTINGS_CLASS && window.title.starts_with(PERSONS)
}

/// The pages that only the person uses, by their titles (skyarch-settings' `window::PAGES`).
const PERSONS_PAGES: [&str; 6] = [
    "Agents",
    "API models",
    "Local model",
    "Skills",
    "Custom features",
    "Icons",
];

/// Which page of theirs `window` shows, if it is of the settings and only the person uses it now. A dialog's title may
/// say more than a model is to know: of that, none.
pub fn persons_page(window: &Window) -> Option<Option<&'static str>> {
    is_persons(window).then(|| {
        let title = window.title.strip_prefix(PERSONS)?;
        PERSONS_PAGES.into_iter().find(|page| *page == title)
    })
}

fn holds(shell: &HashSet<i64>, window: &Window) -> bool {
    shell.contains(&window.pid) || is_shells(window)
}

/// Where the bar is in `layout`.
pub fn bars(layout: &Layout) -> impl Iterator<Item = Area> {
    layout
        .layers
        .iter()
        .filter(|l| l.namespace == BAR)
        .map(|l| Area::new(l.at, l.size))
}

/// Whether `window` is drawn over `other`, as far as Hyprland's list tells: fullscreen over
/// floating over tiled, and of two alike the one listed later.
pub fn over(windows: &[Window], window: &Window, other: Address) -> bool {
    let rank = |address: Address| {
        let i = windows.iter().position(|w| w.address == address)?;
        let w = &windows[i];
        let level = match (w.fullscreen, w.floating) {
            (0, false) => 0,
            (0, true) => 1,
            _ => 2,
        };
        Some((level, i))
    };
    rank(window.address) > rank(other)
}

/// When the layout is read again without an event that asks for it.
#[derive(Debug)]
struct Reread(Instant);

impl Reread {
    /// After reading at `now`: soon if a `card` is up or something has just `changed`.
    fn after(now: Instant, card: bool, changed: bool) -> Reread {
        let wait = if card || changed {
            AGAIN
        } else {
            Duration::from_secs(3600)
        };
        Reread(now + wait)
    }

    /// Whether `event`, or none, asks for reading at `now`. Those that say nothing of where a
    /// window is, and come often, neither do nor put it off.
    fn due(&self, event: Option<&Event>, now: Instant) -> bool {
        let idle = matches!(
            event,
            Some(Event::WindowTitle { .. } | Event::Urgent { .. } | Event::Screencast { .. })
        );
        !idle || now >= self.0
    }
}

/// Keeps up with what opens, closes and moves between the agent's looks, on a thread of its own.
/// When that fails (Hyprland didn't answer in time), it starts again.
pub fn start(hyprland: Instance, own: Arc<Own>) {
    let follow = move || {
        let mut told = false;
        loop {
            let began = Instant::now();
            let Err(e) = watch(&hyprland, &own);
            own.follow(None);
            if !told || began.elapsed() > OUTAGE {
                eprintln!("skyarchd: skyarch's own surfaces aren't followed for now: {e}");
                told = true;
            }
            thread::sleep(PAUSE);
        }
    };
    let started = thread::Builder::new()
        .name("own surfaces".into())
        .spawn(follow);
    if let Err(e) = started {
        eprintln!("skyarchd: skyarch's own surfaces aren't followed: {e}");
    }
}

/// Follows Hyprland's events until that fails.
fn watch(hyprland: &Instance, own: &Own) -> Result<Infallible, Error> {
    let mut events = EventStream::connect(hyprland)?;
    own.time(hyprland);
    let (_, card) = own.read(hyprland)?;
    own.follow(Some(Instant::now()));
    let mut again = Reread::after(Instant::now(), card, false);
    loop {
        let event = events.next_before(again.0)?;
        if !again.due(event.as_ref(), Instant::now()) {
            continue;
        }
        if matches!(event, Some(Event::ConfigReloaded)) {
            own.time(hyprland);
        }
        let (_, card) = own.read(hyprland)?;
        again = Reread::after(Instant::now(), card, event.is_some());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn monitor(name: &str, at: [i32; 2], size: [u32; 2], scale: f64, transform: u8) -> Monitor {
        serde_json::from_value(json!({
            "id": 0, "name": name, "description": "", "width": size[0], "height": size[1],
            "refreshRate": 60.0, "x": at[0], "y": at[1], "scale": scale, "transform": transform,
            "focused": true, "disabled": false,
            "activeWorkspace": { "id": 1, "name": "1" },
            "specialWorkspace": { "id": 0, "name": "" },
        }))
        .unwrap()
    }

    fn full_hd() -> Monitor {
        monitor("DP-1", [0, 0], [1920, 1080], 1.0, 0)
    }

    fn window(address: &str, class: &str, at: [i32; 2], size: [i32; 2]) -> Window {
        serde_json::from_value(json!({
            "address": address, "mapped": true, "hidden": false, "at": at, "size": size,
            "workspace": { "id": 1, "name": "1" }, "floating": false, "monitor": 0,
            "class": class, "title": "Plan a party for", "initialClass": class,
            "initialTitle": "", "pid": -5, "xwayland": false, "fullscreen": 0,
            "focusHistoryID": 0,
        }))
        .unwrap()
    }

    fn layer(namespace: &str, at: [i32; 2], size: [i32; 2]) -> Layer {
        Layer {
            monitor: "DP-1".into(),
            level: 2,
            at,
            size,
            namespace: namespace.into(),
            pid: -7,
        }
    }

    fn layout(windows: Vec<Window>, layers: Vec<Layer>) -> Layout {
        Layout {
            monitors: vec![full_hd()],
            windows,
            layers,
        }
    }

    fn rect(x: u32, y: u32, width: u32, height: u32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    const CARD: &str = "skyarch-conversation";

    /// One that has followed the events for a minute now.
    fn followed() -> (Own, Instant) {
        let own = Own::default();
        let since = Instant::now();
        own.follow(Some(since));
        (own, since + Duration::from_secs(60))
    }

    /// As with skyarch's config over the stock one.
    fn configured(own: &Own) {
        let ms = |ms| Duration::from_millis(ms) + DRAWN;
        own.seen().fades = Fades {
            layer_closed: ms(150),
            layer_moved: ms(400),
            window_closed: ms(149),
            window_moved: FADE + DRAWN,
            swiped: ms(450),
        };
    }

    const LONGEST: Duration = Duration::from_millis(1300);

    #[test]
    fn an_area_is_covered_in_the_pictures_pixels() {
        let area = Area::new([100, 50], [200, 100]);
        // One more all around, for what the compositor rounds.
        assert_eq!(
            area.pixels(&full_hd(), 1920, 1080),
            Some(rect(99, 49, 202, 102))
        );
        assert_eq!(
            area.exact(&full_hd(), 1920, 1080),
            Some(rect(100, 50, 200, 100))
        );
        // Scaled, and to the right of another monitor.
        let second = monitor("DP-2", [1920, 0], [3840, 2160], 2.0, 0);
        assert_eq!(area.pixels(&second, 3840, 2160), None);
        let there = Area::new([2020, 50], [200, 100]);
        assert_eq!(
            there.pixels(&second, 3840, 2160),
            Some(rect(198, 98, 404, 204))
        );
        assert_eq!(there.pixels(&full_hd(), 1920, 1080), None);
        // A fractional scale: every pixel it has a part in.
        let third = monitor("DP-3", [0, 0], [1920, 1200], 1.25, 0);
        let part = Area::new([101, 0], [100, 100]).pixels(&third, 1920, 1200);
        assert_eq!(part, Some(rect(125, 0, 128, 127)));
    }

    #[test]
    fn an_area_across_two_monitors_is_covered_on_each() {
        let second = monitor("DP-2", [1920, 0], [1920, 1080], 1.0, 0);
        let area = Area::new([1820, 0], [200, 100]);
        assert_eq!(
            area.pixels(&full_hd(), 1920, 1080),
            Some(rect(1819, 0, 101, 101))
        );
        assert_eq!(area.pixels(&second, 1920, 1080), Some(rect(0, 0, 101, 101)));
        assert_eq!(area.exact(&second, 1920, 1080), None);
    }

    #[test]
    fn a_turned_monitor_is_covered_whole() {
        let turned = monitor("DP-1", [0, 0], [1920, 1080], 1.0, 1);
        let all = Some(rect(0, 0, 1920, 1080));
        // Turned by a quarter it is 1080 wide and 1920 high.
        let low = Area::new([100, 1800], [50, 50]);
        assert_eq!(low.pixels(&turned, 1920, 1080), all);
        let beside = Area::new([1200, 100], [50, 50]);
        assert_eq!(beside.pixels(&turned, 1920, 1080), None);
    }

    #[test]
    fn chats_cards_and_the_shells_windows_are_covered_and_the_bar_is_not() {
        let (own, now) = followed();
        let [screen, at, size] = [[1920, 40], [500, 100], [600, 400]];
        let layers = vec![
            layer("skyarch-bar", [0, 0], screen),
            layer("skyarch-dock", [0, 1000], screen),
            layer("skyarch-apps", at, size),
            layer("skyarch-wallpaper", [0, 0], [1920, 1080]),
            layer("waybar", [0, 0], screen),
            layer(skyarch_hypr::AGENT_POINTER, at, [64, 64]),
        ];
        let firefox = window("0x1", "firefox", at, size);
        assert!(!own.note(&layout(vec![firefox.clone()], layers), now));
        assert_eq!(own.covers(now), Covers::default());

        let mut names = vec![
            CARD,
            "skyarch-approval",
            "skyarch-notification",
            "skyarch-panel",
            "skyarch-password",
            "skyarch-power",
            "skyarch-question",
            skyarch_hypr::PASS_THROUGH,
            skyarch_hypr::SIGN,
            skyarch_hypr::HEARING,
        ];
        // One that isn't known yet.
        names.push("skyarch-something-new");
        for name in names {
            let (own, now) = followed();
            assert!(own.note(&layout(vec![], vec![layer(name, at, size)]), now));
            let covers = own.covers(now);
            assert_eq!(covers.now, [(None, Area::new(at, size))], "{name}");
        }

        let pinned = window("0x2", SHELL_CLASS, at, size);
        // Another window of the shell's program, by any class.
        let mut models = window("0x3", "other", [0, 0], size);
        models.pid = -7;
        let bar = layer("skyarch-bar", [0, 0], screen);
        own.note(
            &layout(
                vec![firefox.clone(), pinned.clone(), models.clone()],
                vec![bar],
            ),
            now,
        );
        let covered: Vec<_> = own.covers(now).now.iter().map(|(w, _)| *w).collect();
        assert_eq!(covered, [Some(pinned.address), Some(models.address)]);
        assert_eq!(own.title(&firefox), "Plan a party for");
        assert_eq!(own.title(&pinned), "skyarch");
        assert_eq!(own.title(&models), "skyarch");
    }

    #[test]
    fn the_settings_about_agents_and_services_are_the_persons() {
        let mut settings = window("0x4", "ai.skyarch.Settings", [0, 0], [600, 400]);
        settings.pid = 0;
        for (title, theirs) in [
            ("Settings", false),
            ("Settings: Agents", true),
            ("Settings: API models", true),
            ("Settings: Icons", true),
            ("Settings: Add a service", true),
        ] {
            settings.title = title.into();
            assert_eq!(is_shells(&settings), theirs, "{title}");
            // Of these an agent is told the name, but not what a dialog is called.
            let page = title
                .strip_prefix(PERSONS)
                .filter(|p| *p != "Add a service");
            assert_eq!(persons_page(&settings), theirs.then_some(page), "{title}");
        }
        // A web page can call itself what it likes.
        settings.class = "brave-browser".into();
        assert!(!is_shells(&settings));
    }

    #[test]
    fn a_window_of_the_shells_program_is_the_shells_by_any_class() {
        let folder = std::env::temp_dir().join(format!("skyarchd-shell-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        // Any program by its name that runs for a while, started at once and then replaced, as by an
        // update. A shell waits for its input; a copy of sleep ends where coreutils is one program
        // that goes by its name (Ubuntu's).
        let program = folder.join("skyarch-shell");
        std::fs::copy("/usr/bin/sh", &program).unwrap();
        // While another test starts a program, the copy may still be open there for writing.
        let mut shell = (0..100)
            .find_map(|_| {
                let started = std::process::Command::new(&program)
                    .stdin(std::process::Stdio::piped())
                    .spawn();
                if started.is_err() {
                    std::thread::sleep(Duration::from_millis(20));
                }
                started.ok()
            })
            .expect("the copy starts");
        let mut asked = window("0x4", "skyarch-shell", [0, 0], [600, 400]);
        let own = Own::default();
        assert!(!own.holds(&asked), "a class alone says nothing");
        asked.pid = i64::from(shell.id());
        // Started is told a moment before the program is in place: until then it is still this one.
        let runs = |pid: &str| std::fs::read_link(format!("/proc/{pid}/exe")).unwrap();
        while runs(&asked.pid.to_string()) == runs("self") {
            std::thread::sleep(Duration::from_millis(1));
        }
        // Before the desktop was looked at, too.
        let held = (own.holds(&asked), is_shells(&asked));
        std::fs::remove_dir_all(&folder).unwrap();
        let replaced = is_shells(&asked);
        shell.kill().unwrap();
        shell.wait().unwrap();
        assert_eq!((held, replaced), ((true, true), true));
        assert_eq!(own.title(&asked), "Plan a party for");
    }

    #[test]
    fn a_window_of_another_workspace_is_not_on_the_picture() {
        let (own, now) = followed();
        let mut pinned = window("0x2", SHELL_CLASS, [0, 0], [600, 400]);
        pinned.workspace.id = 4;
        own.note(&layout(vec![pinned], vec![]), now);
        assert_eq!(own.covers(now), Covers::default());
    }

    #[test]
    fn a_card_that_closed_is_covered_until_it_has_faded() {
        let (own, shown) = followed();
        let area = Area::new([500, 100], [600, 400]);
        let card = layer(CARD, [500, 100], [600, 400]);
        own.note(&layout(vec![], vec![card.clone()]), shown);
        let closed = shown + Duration::from_secs(60);
        own.note(&layout(vec![], vec![]), closed);
        let soon = own.covers(closed + Duration::from_millis(500));
        assert_eq!(
            (soon.now, soon.lately),
            (vec![], vec![(area, closed + LONGEST)])
        );
        assert_eq!(own.covers(closed + LONGEST), Covers::default());
        // A picture from before it was seen to be gone, judged later.
        own.note(&layout(vec![], vec![]), closed + LONGEST);
        assert_eq!(own.covers(closed).lately, [(area, closed + LONGEST)]);
        // Up again at the same place: there once.
        let again = closed + 3 * LONGEST;
        own.note(&layout(vec![], vec![card]), again);
        assert_eq!(own.covers(again).now, [(None, area)]);
        assert_eq!(own.covers(again).lately, []);
    }

    #[test]
    fn a_closed_card_is_gone_as_soon_as_its_animation_is() {
        let (own, shown) = followed();
        configured(&own);
        let card = layer(CARD, [500, 100], [600, 400]);
        own.note(&layout(vec![], vec![card]), shown);
        let closed = shown + Duration::from_secs(60);
        own.note(&layout(vec![], vec![]), closed);
        let after = |ms| own.covers(closed + Duration::from_millis(ms));
        assert_eq!(after(249).lately.len(), 1);
        assert_eq!(after(250), Covers::default());
    }

    #[test]
    fn a_card_that_changes_its_size_is_at_its_new_place_at_once() {
        let (own, shown) = followed();
        configured(&own);
        let card = |height| layout(vec![], vec![layer(CARD, [500, 100], [600, height])]);
        own.note(&card(400), shown);
        // It still comes up.
        let early = shown + Duration::from_millis(300);
        own.note(&card(300), early);
        assert_eq!(own.covers(early).lately[0].1, early + 5 * DRAWN);
        // That began anew then.
        let still = shown + Duration::from_millis(700);
        own.note(&card(350), still);
        assert_eq!(own.covers(still).lately[0].1, still + 5 * DRAWN);
        let later = shown + Duration::from_secs(9);
        own.note(&card(200), later);
        assert_eq!(own.covers(later).lately[0].1, later + DRAWN);
        assert_eq!(own.covers(later + DRAWN).lately, []);
    }

    #[test]
    fn nothing_is_sure_while_the_events_are_not_followed() {
        let own = Own::default();
        let now = Instant::now();
        let unsure = |at| own.covers(at).unsure;
        assert_eq!(unsure(now), Some(now + AGAIN));
        // One that closed before they were may still be drawn for a while.
        own.follow(Some(now));
        assert_eq!(unsure(now + AGAIN), Some(now + LONGEST));
        assert_eq!(unsure(now + LONGEST), None);
        own.follow(None);
        assert!(unsure(now + 2 * LONGEST).is_some());
    }

    #[test]
    fn titles_that_keep_changing_do_not_put_off_reading_again() {
        let now = Instant::now();
        let title = Event::WindowTitle {
            address: Address(1),
            title: "3 %".into(),
        };
        let again = Reread::after(now, false, true);
        assert!(!again.due(Some(&title), now + AGAIN / 2));
        assert!(again.due(Some(&title), now + AGAIN));
        assert!(again.due(None, now + AGAIN));
        assert!(again.due(Some(&Event::ConfigReloaded), now));
        // With nothing up and nothing changed there is nothing to read for.
        let idle = Reread::after(now, false, false);
        assert!(!idle.due(Some(&title), now + 100 * AGAIN));
        assert!(Reread::after(now, true, false).due(Some(&title), now + AGAIN));
    }

    #[test]
    fn a_surface_on_its_way_is_covered_from_where_it_was_to_where_it_goes() {
        let (own, start) = followed();
        let place = |x| window("0x2", SHELL_CLASS, [x, 100], [400, 300]);
        own.note(&layout(vec![place(0)], vec![]), start);
        let moved = start + Duration::from_secs(9);
        own.note(&layout(vec![place(1000)], vec![]), moved);
        let covers = own.covers(moved + Duration::from_millis(300));
        assert_eq!(
            covers.now,
            [(Some(place(0).address), Area::new([1000, 100], [400, 300]))]
        );
        assert_eq!(
            covers.lately,
            [(Area::new([0, 100], [1400, 300]), moved + LONGEST)]
        );
        assert_eq!(own.covers(moved + LONGEST).lately, []);
    }

    #[test]
    fn a_chat_that_slides_with_its_workspace_is_covered_all_the_way() {
        let (own, start) = followed();
        let pinned = window("0x2", SHELL_CLASS, [800, 100], [400, 300]);
        own.note(&layout(vec![pinned.clone()], vec![]), start);
        let mut there = layout(vec![pinned.clone()], vec![]);
        there.monitors[0].active_workspace.id = 2;
        let swiped = start + Duration::from_secs(9);
        own.note(&there, swiped);
        let covers = own.covers(swiped + Duration::from_millis(100));
        assert_eq!(covers.now, []);
        let row = Area::new([0, 100], [1920, 300]);
        assert!(
            covers.lately.contains(&(row, swiped + LONGEST)),
            "{covers:?}"
        );
        assert_eq!(own.covers(swiped + LONGEST), Covers::default());

        // The special workspace comes down over the others.
        let (own, _) = followed();
        own.note(&layout(vec![], vec![]), start);
        let mut pinned = pinned;
        pinned.workspace.id = -98;
        pinned.workspace.name = "special:magic".into();
        let mut there = layout(vec![pinned], vec![]);
        there.monitors[0].special_workspace.id = -98;
        there.monitors[0].special_workspace.name = "special:magic".into();
        own.note(&there, swiped);
        let covers = own.covers(swiped);
        assert_eq!(covers.now.len(), 1);
        let all = Area::new([800, 0], [400, 1080]);
        assert_eq!(covers.lately, [(all, swiped + LONGEST)]);
    }

    #[test]
    fn a_floating_window_is_over_a_tiled_chat_and_a_fullscreen_one_over_both() {
        let size = [400, 300];
        let chat = window("0x1", SHELL_CLASS, [0, 0], size);
        let tiled = window("0x2", "firefox", [400, 0], size);
        let mut floating = window("0x3", "kitty", [0, 0], size);
        floating.floating = true;
        let mut full = window("0x4", "mpv", [0, 0], size);
        full.fullscreen = 2;
        let list = [full.clone(), floating.clone(), chat.clone(), tiled];
        assert!(over(&list, &floating, chat.address));
        assert!(over(&list, &full, chat.address));
        assert!(over(&list, &full, floating.address));
        assert!(!over(&list, &chat, floating.address));
        // One that isn't listed is over nothing.
        assert!(!over(&list[1..], &full, chat.address));
    }

    #[test]
    fn the_bar_is_found_for_when_it_has_another_chats_words() {
        let there = layout(
            vec![],
            vec![
                layer("skyarch-bar", [0, 0], [1920, 40]),
                layer("skyarch-dock", [0, 1000], [1920, 80]),
            ],
        );
        let found: Vec<Area> = bars(&there).collect();
        assert_eq!(found, [Area::new([0, 0], [1920, 40])]);
    }
}
