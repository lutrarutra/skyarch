//! What lies over an approval: the one over the windows, or one in its chat, in the card or in a pinned
//! window. A yes counts only for one that can be seen whole: the conversation's card, the Apps menu, the
//! progress sheet, what is heard, the sign of the open microphone and any menu of the bar or the dock may
//! hide what it says and leave its button in view, or the other way round, and the keys work wherever it
//! is. Such a yes takes what is over it away instead ([`uncover`]): also the question for a picture of the
//! screen and those of the agent, but not the window that asks for the password, which only has it not count.
//!
//! Hyprland says where the surfaces are and which is over which, GTK what is drawn on them.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{ApplicationWindow, gdk};
use skyarch_hypr::{Instance, Layer, Monitor, Window, passes_through};

use crate::conversation::free_size;
use crate::{notes, picture, question};

/// The approval's namespace.
pub const APPROVAL: &str = "skyarch-approval";

/// A rectangle in layout coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Area {
    pub fn holds(&self, x: f64, y: f64) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }

    /// Where `widget` is in `window`.
    fn of(widget: &impl IsA<gtk::Widget>, window: &gtk::Window) -> Option<Area> {
        let bounds = widget.compute_bounds(window)?;
        Some(Area {
            x: bounds.x().into(),
            y: bounds.y().into(),
            width: bounds.width().into(),
            height: bounds.height().into(),
        })
    }

    fn moved(self, x: f64, y: f64) -> Area {
        Area {
            x: self.x + x,
            y: self.y + y,
            ..self
        }
    }

    /// The part of it that is in `other`.
    fn within(&self, other: &Area) -> Area {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        let right = (self.x + self.width).min(other.x + other.width);
        let bottom = (self.y + self.height).min(other.y + other.height);
        Area {
            x,
            y,
            width: (right - x).max(0.0),
            height: (bottom - y).max(0.0),
        }
    }

    fn of_layer(layer: &Layer) -> Area {
        let ([x, y], [width, height]) = (layer.at, layer.size);
        Area {
            x: x.into(),
            y: y.into(),
            width: width.into(),
            height: height.into(),
        }
    }

    fn meets(&self, other: &Area) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }
}

/// What a yes is for: where it is, and its place among Hyprland's layers, as later is drawn over
/// earlier. A window has none, as it is under every layer that is over the windows; but one that is
/// fullscreen has that of the last layer it is drawn over.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Target {
    area: Area,
    at: Option<usize>,
}

/// Where a surface of the shell is, and what is with it.
#[derive(Debug, Clone, PartialEq)]
pub struct Places {
    /// What is drawn of it, and its place among the layers.
    pub card: Area,
    at: usize,
    /// Its popovers, which Hyprland draws over every layer.
    popped: Vec<Area>,
    /// The approval over the windows, if one shows.
    approval: Option<Target>,
    /// The question whether an application gets a picture of the screen, if it is asked.
    picture: Option<Area>,
    /// The agent's questions, if they show.
    question: Option<Area>,
}

impl Places {
    /// Where a press isn't elsewhere.
    pub fn ours(&self) -> Vec<Area> {
        let mut ours = vec![self.card];
        ours.extend(&self.popped);
        ours.extend(self.approval.map(|approval| approval.area));
        ours.extend(self.picture);
        ours.extend(self.question);
        ours
    }

    /// Whether the surface or what it popped up hides some of the approval over the windows.
    pub fn covers(&self) -> bool {
        self.approval.is_some_and(|approval| self.hides(&approval))
    }

    /// Whether it hides some of `target`, which may be in the surface itself.
    fn hides(&self, target: &Target) -> bool {
        self.is_over(target) || self.popped.iter().any(|popped| popped.meets(&target.area))
    }

    /// Whether the surface alone does.
    fn is_over(&self, target: &Target) -> bool {
        target.at.is_none_or(|at| self.at > at) && self.card.meets(&target.area)
    }
}

/// What lies over an approval that got a yes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Over {
    Nothing,
    /// Something did, and goes.
    Cleared,
    /// Something does that the shell can't put away: why, and what to do.
    Stays(&'static str),
}

impl From<bool> for Over {
    fn from(covered: bool) -> Over {
        if covered {
            Over::Cleared
        } else {
            Over::Nothing
        }
    }
}

/// What a yes is for, and the layers as they are then.
#[derive(Debug, Clone, Default)]
pub struct Look {
    layers: Vec<Layer>,
    /// None when nothing is shown; several when it can't be told which of some windows it is in.
    targets: Vec<Target>,
    /// Whether another window may lie over it.
    pub under_window: bool,
}

/// What Hyprland has on the screen: asked once for all that is looked at with it.
pub struct Screen {
    hyprland: Instance,
    layers: Vec<Layer>,
    windows: OnceCell<Option<(Vec<Window>, Vec<Monitor>)>>,
}

impl Screen {
    /// As it is now. None when Hyprland doesn't say.
    pub fn now() -> Option<Screen> {
        let hyprland = Instance::find().ok()?;
        Some(Screen {
            layers: hyprland.layers().ok()?,
            hyprland,
            windows: OnceCell::new(),
        })
    }

    /// Whether another surface of the shell's is over the windows in the upper right corner of the free area of
    /// `monitor`, this wide and high. Those that clicks pass through don't count: nothing is asked there.
    pub fn is_corner_taken(&self, monitor: &str, (width, height): (i32, i32)) -> bool {
        let Some((_, monitors)) = self.windows() else {
            return false;
        };
        let Some(on) = monitors.iter().find(|on| on.name == monitor) else {
            return false;
        };
        let right = on.x + on.reserved[0] + free_size(on).0;
        let corner = Area {
            x: (right - width).into(),
            y: (on.y + on.reserved[1]).into(),
            width: width.into(),
            height: height.into(),
        };
        let pid = i64::from(std::process::id());
        self.layers.iter().any(|layer| {
            layer.pid == pid
                && layer.monitor == monitor
                && layer.level >= 3
                && layer.namespace != notes::NAMESPACE
                && !passes_through(&layer.namespace)
                && Area::of_layer(layer).meets(&corner)
        })
    }

    fn windows(&self) -> Option<&(Vec<Window>, Vec<Monitor>)> {
        let ask = || {
            Some((
                self.hyprland.windows().ok()?,
                self.hyprland.monitors().ok()?,
            ))
        };
        self.windows.get_or_init(ask).as_ref()
    }
}

impl Look {
    /// At the approval over the windows.
    pub fn approval(screen: &Screen) -> Look {
        let layers = screen.layers.clone();
        let target = ours(&layers, APPROVAL, None).map(|(area, at)| Target { area, at: Some(at) });
        Look {
            targets: target.into_iter().collect(),
            layers,
            under_window: false,
        }
    }

    /// At `asks`, an approval in a chat, as far as it is scrolled into view. None when Hyprland doesn't
    /// say, or it can't be found.
    pub fn chat(screen: &Screen, asks: &gtk::Box) -> Option<Look> {
        use gtk4_layer_shell::LayerShell;

        let window = asks.root().and_downcast::<gtk::Window>()?;
        let mut drawn = Area::of(asks, &window)?;
        if let Some(scroller) = asks.ancestor(gtk::ScrolledWindow::static_type()) {
            drawn = drawn.within(&Area::of(&scroller, &window)?);
        }
        let layers = screen.layers.clone();
        let (targets, under_window) = if window.is_layer_window() {
            let (surface, at) = ours(&layers, &window.namespace()?, connector(&window).as_deref())?;
            let target = Target {
                area: drawn.moved(surface.x, surface.y),
                at: Some(at),
            };
            (vec![target], false)
        } else {
            let (windows, monitors) = screen.windows()?;
            let size = (window.width().into(), window.height().into());
            in_windows(windows, monitors, &layers, &window.title()?, size, &drawn)
        };
        (!targets.is_empty()).then_some(Look {
            layers,
            targets,
            under_window,
        })
    }

    /// Whether what this looks at is in `window` itself, one of the shell's layers.
    pub fn is_in(&self, window: &ApplicationWindow) -> bool {
        use gtk4_layer_shell::LayerShell;

        let monitor = connector(window.upcast_ref());
        let its = window
            .namespace()
            .and_then(|name| ours(&self.layers, &name, monitor.as_deref()));
        its.is_some_and(|(_, at)| self.targets.iter().any(|target| target.at == Some(at)))
    }

    /// Whether `window`, one of the shell's layers with `drawn` on it, or a menu of it, lies over some of
    /// what this looks at. Not known counts as over it.
    pub fn is_under(&self, window: &ApplicationWindow, drawn: &impl IsA<gtk::Widget>) -> bool {
        window.is_mapped()
            && !self.targets.is_empty()
            && places_in(&self.layers, window.upcast_ref(), drawn)
                .is_none_or(|places| self.targets.iter().any(|target| places.hides(target)))
    }

    /// Whether any of the shell's layers with this name does, all of it taken as drawn: for a moment with
    /// two on one monitor, which can't be told apart.
    pub fn is_under_any(&self, name: &str) -> bool {
        let pid = i64::from(std::process::id());
        let layers = self.layers.iter().enumerate();
        layers
            .filter(|(_, layer)| layer.pid == pid && layer.namespace == name)
            .any(|(at, layer)| {
                let card = Area::of_layer(layer);
                let mut targets = self.targets.iter();
                targets.any(|t| t.at.is_none_or(|under| at > under) && card.meets(&t.area))
            })
    }

    /// The same of `window` alone, a bar or a dock, without its menus.
    fn is_under_bar(&self, window: &ApplicationWindow, drawn: &impl IsA<gtk::Widget>) -> bool {
        // Those are under every approval that has a layer itself.
        let mut targets = self.targets.iter();
        window.is_mapped()
            && targets.any(
                |target| match places_in(&self.layers, window.upcast_ref(), drawn) {
                    Some(places) => places.is_over(target),
                    None => target.at.is_none(),
                },
            )
    }
}

/// Where `drawn`, which is in a window of the shell with this title and this size in GTK, is on the
/// screen: in each of the windows that it may be. And whether another window may lie over it there.
fn in_windows(
    windows: &[Window],
    monitors: &[Monitor],
    layers: &[Layer],
    title: &str,
    (width, height): (f64, f64),
    drawn: &Area,
) -> (Vec<Target>, bool) {
    let pid = i64::from(std::process::id());
    let shows = |window: &Window| {
        let on = |m: &Monitor| {
            [&m.active_workspace, &m.special_workspace]
                .iter()
                .any(|shown| !shown.name.is_empty() && shown.id == window.workspace.id)
        };
        window.mapped && !window.hidden && monitors.iter().any(on)
    };
    // Named workspaces have negative numbers as well.
    let is_special = |window: &Window| {
        let its = |m: &Monitor| m.special_workspace.id == window.workspace.id;
        let mut monitors = monitors
            .iter()
            .filter(|m| !m.special_workspace.name.is_empty());
        monitors.any(its)
    };
    // Without what GTK draws around a window, which Hyprland leaves out.
    let around = |window: &Window| {
        let [w, h] = window.size.map(f64::from);
        (width - w, height - h)
    };
    let off = |window: &Window| {
        let (w, h) = around(window);
        w.abs() + h.abs()
    };
    let its: Vec<&Window> = windows
        .iter()
        .filter(|w| w.pid == pid && w.title == title && shows(w))
        .collect();
    let least = its.iter().map(|w| off(w)).fold(f64::INFINITY, f64::min);
    let mut under = false;
    let targets = its.into_iter().filter(|w| off(w) <= least).map(|window| {
        let (left, top) = around(window);
        let (left, top) = (left.max(0.0), top.max(0.0));
        let [x, y] = window.at.map(f64::from);
        // How much of what is around it is on which side isn't known: as if it was on either.
        let area = Area {
            x: x + drawn.x - left,
            y: y + drawn.y - top,
            width: drawn.width + left,
            height: drawn.height + top,
        };
        under |= windows.iter().any(|other| {
            let [x, y] = other.at.map(f64::from);
            let [width, height] = other.size.map(f64::from);
            let its = Area {
                x,
                y,
                width,
                height,
            };
            // Which of two that float is over the other isn't told, and the click brings the one it is in
            // to the top. A special workspace is over an ordinary one.
            let over = if other.workspace.id == window.workspace.id {
                other.floating && !std::ptr::eq(other, window)
            } else {
                is_special(other) || (other.floating && !is_special(window))
            };
            over && shows(other) && its.meets(&area)
        });
        // Bars and docks aren't over a fullscreen window.
        let monitor = monitors.iter().find(|m| m.id == window.monitor);
        let at = monitor.filter(|_| window.fullscreen & 2 != 0);
        let at = at.and_then(|monitor| {
            let below = |layer: &Layer| layer.monitor == monitor.name && layer.level <= 2;
            layers.iter().rposition(below)
        });
        Target { area, at }
    });
    let targets = targets.collect();
    (targets, under)
}

/// The connector of the monitor `window` is on.
fn connector(window: &gtk::Window) -> Option<gtk::glib::GString> {
    let surface = window.surface()?;
    let monitor = surface.display().monitor_at_surface(&surface)?;
    monitor.connector()
}

/// How far down on the layout `widget` begins and ends, which is in one of the shell's layers, and the connector of its
/// monitor.
pub fn top_and_bottom(widget: &impl IsA<gtk::Widget>) -> Option<(i32, i32, gtk::glib::GString)> {
    use gtk4_layer_shell::LayerShell;

    let window: gtk::Window = widget.root().and_downcast()?;
    let monitor = connector(&window)?;
    let layers = Screen::now()?.layers;
    let (surface, _) = ours(&layers, &window.namespace()?, Some(&monitor))?;
    let area = Area::of(widget, &window)?.moved(surface.x, surface.y);
    let (top, bottom) = (area.y.floor(), (area.y + area.height).ceil());
    Some((top as i32, bottom as i32, monitor))
}

/// Where `window`, one of the shell's layers, has `drawn`, the part of it that isn't clear, and its
/// popovers; and the approval over the windows, if one shows. None when Hyprland doesn't say, or hasn't put
/// it up yet.
pub fn places(window: &gtk::Window, drawn: &impl IsA<gtk::Widget>) -> Option<Places> {
    places_in(&Screen::now()?.layers, window, drawn)
}

/// Where a press isn't elsewhere while `window` shows, as in [`Places::ours`]. Hyprland lists a surface
/// once it's on the screen: no press was on one that isn't there yet. None when Hyprland doesn't say.
pub fn not_elsewhere(window: &gtk::Window, drawn: &impl IsA<gtk::Widget>) -> Option<Vec<Area>> {
    use gtk4_layer_shell::LayerShell;

    let layers = Screen::now()?.layers;
    if ours(&layers, &window.namespace()?, None).is_none() {
        return Some(questions(&layers));
    }
    places_in(&layers, window, drawn).map(|places| places.ours())
}

/// Where the approval, the question for a picture and those of the agent are, of those that show.
fn questions(layers: &[Layer]) -> Vec<Area> {
    [APPROVAL, picture::NAMESPACE, question::NAMESPACE]
        .into_iter()
        .filter_map(|name| ours(layers, name, None))
        .map(|(area, _)| area)
        .collect()
}

/// How high the approval over the windows is, with the room for its shadow; None when none shows.
pub fn approval_height() -> Option<i32> {
    let layers = Screen::now()?.layers;
    ours(&layers, APPROVAL, None).map(|(area, _)| area.height as i32)
}

fn places_in(
    layers: &[Layer],
    window: &gtk::Window,
    drawn: &impl IsA<gtk::Widget>,
) -> Option<Places> {
    use gtk4_layer_shell::LayerShell;

    let (surface, at) = ours(layers, &window.namespace()?, connector(window).as_deref())?;
    let card = Area::of(drawn, window)?.moved(surface.x, surface.y);
    let mut popped = Vec::new();
    for popover in popovers(window.upcast_ref()) {
        let Some(popup) = popover.surface().and_downcast::<gdk::Popup>() else {
            continue;
        };
        let (mut x, mut y) = (surface.x, surface.y);
        // One may have come up from another: each is placed in the one below.
        let mut above = Some(popup.clone());
        while let Some(at) = above {
            x += f64::from(at.position_x());
            y += f64::from(at.position_y());
            above = at.parent().and_downcast();
        }
        popped.push(Area {
            x,
            y,
            width: popup.width().into(),
            height: popup.height().into(),
        });
    }
    let approval = ours(layers, APPROVAL, None).map(|(area, at)| Target { area, at: Some(at) });
    Some(Places {
        card,
        at,
        popped,
        approval,
        picture: ours(layers, picture::NAMESPACE, None).map(|(area, _)| area),
        question: ours(layers, question::NAMESPACE, None).map(|(area, _)| area),
    })
}

/// The shell's layer with this name, on `monitor` if it has several, and its place among `layers`: later
/// is drawn over earlier, on one monitor.
fn ours(layers: &[Layer], name: &str, monitor: Option<&str>) -> Option<(Area, usize)> {
    let pid = i64::from(std::process::id());
    let is_ours = |layer: &Layer| layer.pid == pid && layer.namespace == name;
    let at = layers
        .iter()
        .position(|layer| is_ours(layer) && monitor == Some(layer.monitor.as_str()))
        .or_else(|| layers.iter().position(is_ours))?;
    Some((Area::of_layer(&layers[at]), at))
}

/// The popovers that show, from `widget` down: also those that GTK made, as a field's menu.
fn popovers(widget: &gtk::Widget) -> Vec<gtk::Popover> {
    let mut found = Vec::new();
    let mut child = widget.first_child();
    while let Some(widget) = child {
        // Nothing shows in one that doesn't.
        if widget.is_mapped() {
            found.extend(widget.downcast_ref().cloned());
            found.extend(popovers(&widget));
        }
        child = widget.next_sibling();
    }
    found
}

/// Takes `window` away with `leave` if it, or a menu of it, lies over some of what `look` is at, and says
/// whether it did. Not known counts as over it.
pub fn uncover(
    look: Option<&Look>,
    window: &ApplicationWindow,
    drawn: &impl IsA<gtk::Widget>,
    leave: impl FnOnce(),
) -> bool {
    let covers = window.is_mapped() && look.is_none_or(|look| look.is_under(window, drawn));
    if covers {
        leave();
    }
    covers
}

/// The same for a bar or a dock: its menus close, but it stays itself. It can lie over a chat's window, not
/// over the approval over the windows.
pub fn uncover_menus(
    look: Option<&Look>,
    window: &ApplicationWindow,
    drawn: &impl IsA<gtk::Widget>,
) -> Over {
    let menus = !popovers(window.upcast_ref()).is_empty()
        && uncover(look, window, drawn, || close_menus(window));
    if look.is_some_and(|look| look.is_under_bar(window, drawn)) {
        return Over::Stays(
            "The bar or the dock lies over this. Move this window, then approve it.",
        );
    }
    menus.into()
}

pub fn close_menus(window: &ApplicationWindow) {
    for menu in popovers(window.upcast_ref()) {
        menu.popdown();
    }
}

/// Told of a surface that goes, and of what is drawn on it: see [`Going`].
pub type Goes = Rc<dyn Fn(&ApplicationWindow, &gtk::Widget)>;

/// Who is told that a surface of the shell goes, just before it does: with the surface, and what is drawn
/// on it. What was under it can be seen only from then on.
#[derive(Clone, Default)]
pub struct Going(Rc<RefCell<Option<Goes>>>);

impl Going {
    pub fn connect(&self, goes: Goes) {
        *self.0.borrow_mut() = Some(goes);
    }

    pub fn tell(&self, window: &ApplicationWindow, drawn: &impl IsA<gtk::Widget>) {
        let goes = self.0.borrow().clone();
        if let Some(goes) = goes.filter(|_| window.is_mapped()) {
            goes(window, drawn.upcast_ref());
        }
    }

    /// Hides `window`, all of whose content is drawn, and tells that first.
    pub fn hide(&self, window: &ApplicationWindow) {
        if let Some(drawn) = window.child() {
            self.tell(window, &drawn);
        }
        window.set_visible(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The card opened over an approval, and Hyprland hasn't put it up yet.
    #[test]
    fn a_press_on_a_question_is_not_elsewhere_before_the_card_is_up() {
        let layer = |namespace: &str, pid, x| Layer {
            monitor: "DP-1".into(),
            level: 3,
            at: [x, 40],
            size: [400, 200],
            namespace: namespace.into(),
            pid,
        };
        let me = i64::from(std::process::id());
        let layers = [
            layer("skyarch-bar", me, 0),
            layer(APPROVAL, me, 500),
            layer(picture::NAMESPACE, me + 1, 1000),
        ];
        let area = |x| Area {
            x,
            y: 40.0,
            width: 400.0,
            height: 200.0,
        };
        assert_eq!(questions(&layers), [area(500.0)], "only the shell's own");
        assert_eq!(questions(&layers[..1]), []);
    }

    #[test]
    fn an_approval_is_covered_by_what_is_drawn_over_it() {
        let at = |x, y| Area {
            x,
            y,
            width: 400.0,
            height: 200.0,
        };
        // The card is the third layer.
        let places = |approval, popped: &[Area]| Places {
            card: at(500.0, 300.0),
            at: 2,
            popped: popped.to_vec(),
            approval,
            picture: Some(at(20.0, 30.0)),
            question: None,
        };
        let covers = |area, its, popped: &[Area]| {
            let places = places(
                Some(Target {
                    area,
                    at: Some(its),
                }),
                popped,
            );
            assert!(places.ours().contains(&area), "a press on it");
            assert!(places.ours().contains(&at(20.0, 30.0)), "on the question");
            places.covers()
        };
        assert!(covers(at(500.0, 101.0), 1, &[]), "its last line");
        assert!(!covers(at(500.0, 100.0), 1, &[]), "above the card");
        assert!(!covers(at(900.0, 300.0), 1, &[]), "beside it");
        // It came up after the card.
        assert!(!covers(at(500.0, 300.0), 3, &[]));
        let picker = [at(600.0, 200.0)];
        assert!(covers(at(500.0, 300.0), 3, &picker), "the picker");
        assert!(!places(None, &[at(500.0, 300.0)]).covers());

        // One in the card itself is under the card's menus alone; one in a window under the card, too.
        let asks = at(520.0, 320.0);
        let hides = |at, popped: &[Area]| places(None, popped).hides(&Target { area: asks, at });
        assert!(!hides(Some(2), &[]));
        assert!(hides(Some(2), &picker));
        assert!(hides(None, &[]));
    }

    #[test]
    fn what_covers_more_counts_more() {
        assert_eq!(Over::from(false).max(Over::from(true)), Over::Cleared);
        assert_eq!(Over::Stays("why").max(Over::from(true)), Over::Stays("why"));
    }

    #[test]
    fn a_chat_is_found_in_its_window_and_what_lies_over_it() {
        let me = std::process::id();
        let window = |pid: u32,
                      title: &str,
                      at: [i32; 2],
                      size: [i32; 2],
                      on: i64,
                      floats: bool| {
            let window = serde_json::json!({
                "address": "0x1", "mapped": true, "hidden": false, "at": at, "size": size,
                "workspace": {"id": on, "name": on.to_string()}, "floating": floats, "monitor": 0,
                "class": "", "title": title, "initialClass": "", "initialTitle": "", "pid": pid,
                "xwayland": false, "fullscreen": 0, "focusHistoryID": 0,
            });
            serde_json::from_value::<Window>(window).expect("a window")
        };
        let monitors = |special: &str| {
            let monitor = serde_json::json!({
                "id": 0, "name": "DP-1", "description": "", "width": 1920, "height": 1080,
                "refreshRate": 60.0, "x": 0, "y": 0, "scale": 1.0, "transform": 0, "focused": true,
                "disabled": false, "activeWorkspace": {"id": 1, "name": "1"},
                "specialWorkspace": {"id": if special.is_empty() { 0 } else { -99 }, "name": special},
            });
            [serde_json::from_value::<Monitor>(monitor).expect("a monitor")]
        };
        let drawn = Area {
            x: 20.0,
            y: 100.0,
            width: 400.0,
            height: 200.0,
        };
        let chat = window(me, "skyarch chat", [960, 40], [480, 1000], 1, false);
        let looks = |others: &[Window], special: &str| {
            let mut windows = vec![chat.clone()];
            windows.extend_from_slice(others);
            in_windows(
                &windows,
                &monitors(special),
                &[],
                "skyarch chat",
                (480.0, 1000.0),
                &drawn,
            )
        };
        let its = Target {
            area: drawn.moved(960.0, 40.0),
            at: None,
        };
        // Another chat's window has another size, or is on a workspace that isn't seen.
        let others = [
            window(me, "skyarch chat", [0, 40], [500, 1000], 1, false),
            window(me, "skyarch chat", [0, 40], [480, 1000], 2, false),
            window(me + 1, "skyarch chat", [0, 40], [480, 1000], 1, false),
            window(me, "Set up skyarch", [0, 40], [480, 1000], 1, false),
        ];
        assert_eq!(looks(&others, ""), (vec![its], false));
        // Two that can't be told apart: either may be it.
        let twin = [window(me, "skyarch chat", [0, 40], [480, 1000], 1, false)];
        assert_eq!(looks(&twin, "").0.len(), 2);

        let over = |at, on, floats| window(me + 1, "notes", at, [300, 300], on, floats);
        assert!(looks(&[over([1000, 200], 1, true)], "").1);
        assert!(!looks(&[over([1000, 200], 1, false)], "").1, "tiled");
        assert!(!looks(&[over([1000, 200], 2, true)], "").1, "not seen");
        assert!(!looks(&[over([100, 200], 1, true)], "").1, "beside it");
        assert!(looks(&[over([1000, 200], -99, false)], "special").1);
        assert!(!looks(&[over([1000, 200], -99, false)], "").1);
        // Which of two that float is over the other isn't told.
        let floats = window(me, "skyarch chat", [960, 40], [480, 1000], 1, true);
        let under = |chat: &Window, other: Window, monitors: &[Monitor]| {
            let windows = [chat.clone(), other];
            in_windows(
                &windows,
                monitors,
                &[],
                "skyarch chat",
                (480.0, 1000.0),
                &drawn,
            )
            .1
        };
        assert!(under(&floats, over([1000, 200], 1, true), &monitors("")));
        assert!(!under(&floats, over([1000, 200], 1, false), &monitors("")));
        assert!(!under(&floats, over([100, 200], 1, true), &monitors("")));
        // A named workspace has a negative number, but isn't over the others; an ordinary one isn't over a
        // special one.
        let mut named = monitors("");
        named[0].active_workspace.id = -1337;
        let both = [monitors("")[0].clone(), named[0].clone()];
        assert!(!under(&chat, over([1000, 200], -1337, false), &both));
        let special = window(me, "skyarch chat", [960, 40], [480, 1000], -99, false);
        assert!(!under(
            &special,
            over([1000, 200], 1, true),
            &monitors("special")
        ));

        // Bars are over a chat's window, not over one that is fullscreen; what is on the overlay layer is.
        let layer = |level| Layer {
            monitor: "DP-1".into(),
            level,
            at: [0, 0],
            size: [1920, 38],
            namespace: "skyarch-bar".into(),
            pid: me.into(),
        };
        let layers = [layer(0), layer(2), layer(3)];
        let hidden_by = |chat: &Window, at| {
            let monitors = monitors("");
            let windows = std::slice::from_ref(chat);
            let size = (480.0, 1000.0);
            let (targets, _) =
                in_windows(windows, &monitors, &layers, "skyarch chat", size, &drawn);
            let places = Places {
                card: its.area,
                at,
                popped: Vec::new(),
                approval: None,
                picture: None,
                question: None,
            };
            places.is_over(&targets[0])
        };
        assert!(hidden_by(&chat, 1) && hidden_by(&chat, 2));
        let mut full = chat.clone();
        full.fullscreen = 2;
        assert!(!hidden_by(&full, 1) && hidden_by(&full, 2));
        // The shadow GTK draws around a floating one may be on either side.
        let (targets, _) = in_windows(
            std::slice::from_ref(&chat),
            &monitors(""),
            &[],
            "skyarch chat",
            (500.0, 1010.0),
            &drawn,
        );
        let wide = Area {
            x: 960.0,
            y: 130.0,
            width: 420.0,
            height: 210.0,
        };
        assert_eq!(targets[0].area, wide);
        assert!(
            in_windows(&[], &monitors(""), &[], "skyarch chat", (1.0, 1.0), &drawn)
                .0
                .is_empty()
        );
    }

    #[test]
    fn only_what_is_in_view_counts() {
        let area = |x, y, width, height| Area {
            x,
            y,
            width,
            height,
        };
        let shown = area(0.0, 50.0, 480.0, 500.0);
        let box_at = |y| area(10.0, y, 400.0, 200.0).within(&shown);
        assert_eq!(box_at(450.0), area(10.0, 450.0, 400.0, 100.0));
        assert_eq!(box_at(0.0), area(10.0, 50.0, 400.0, 150.0));
        assert_eq!(box_at(600.0).height, 0.0);
    }

    #[test]
    fn a_layer_is_found_on_its_own_monitor() {
        let layer = |monitor: &str, x: i32, pid: i64| Layer {
            monitor: monitor.into(),
            level: 2,
            at: [x, 0],
            size: [100, 38],
            namespace: "skyarch-bar".into(),
            pid,
        };
        let me = i64::from(std::process::id());
        let layers = [
            layer("DP-1", 0, me + 1),
            layer("DP-1", 5, me),
            layer("DP-2", 1920, me),
        ];
        let at = |monitor| ours(&layers, "skyarch-bar", monitor).map(|(area, at)| (area.x, at));
        assert_eq!(at(Some("DP-2")), Some((1920.0, 2)));
        assert_eq!(at(Some("DP-1")), Some((5.0, 1)), "not another program's");
        assert_eq!(at(None), Some((5.0, 1)));
        assert_eq!(ours(&layers, APPROVAL, None), None);
    }

    #[test]
    fn of_two_with_one_name_either_can_lie_over_an_approval() {
        let layer = |name: &str, x: i32| Layer {
            monitor: "DP-1".into(),
            level: 3,
            at: [x, 0],
            size: [100, 40],
            namespace: name.into(),
            pid: std::process::id().into(),
        };
        let look = |layers: Vec<Layer>| {
            let (area, at) = ours(&layers, APPROVAL, None).unwrap();
            let targets = vec![Target { area, at: Some(at) }];
            Look {
                layers,
                targets,
                under_window: false,
            }
        };
        let over = |first, second| {
            look(vec![
                layer(APPROVAL, 0),
                layer("sign", first),
                layer("sign", second),
            ])
            .is_under_any("sign")
        };
        assert!(over(50, 500) && over(500, 50), "the old one or the new one");
        assert!(!over(500, 700));
        assert!(
            !look(vec![layer("sign", 0), layer(APPROVAL, 0)]).is_under_any("sign"),
            "below"
        );
        assert!(!Look::default().is_under_any("sign"));
    }
}
