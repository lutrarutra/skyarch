//! The agent's own pointer, where it acts: it comes from the last place, a ring shows each click, and a moment
//! after the last it goes. The daemon says where (`Pointed`); the person's pointer is another one and stays theirs.
//! Each request that acts has one.
//!
//! It is a small surface over the windows that never has the keyboard and that clicks go through
//! (`skyarch_hypr::AGENT_POINTER`). It is there only while its window can be seen at that place, and is drawn only
//! within that: the daemon paints it over with the window's picture in what the agent sees. Nothing runs while
//! none shows.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::f64::consts::{FRAC_PI_2, TAU};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, DrawingArea, cairo, gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use skyarch_hypr::{
    AGENT_POINTER, Deed, Instance, POINTER_FADES, POINTER_GLIDES, POINTER_SIZE, POINTER_STAYS,
    Pointed, Spot, pointer_box,
};

use crate::runs::Id;

/// How long a drag takes: as long as the daemon's.
const DRAGS: Duration = Duration::from_millis(190);
/// How long the ring of a click shows.
const RINGS: Duration = Duration::from_millis(450);
/// How often it is looked whether its window is still there.
const LOOK: Duration = Duration::from_millis(100);
/// The ring's radius at first and at last, and that at a place that is known only roughly.
const RING: (f64, f64) = (5.0, 20.0);
const ROUGH_RING: f64 = 29.0;
/// Its shape, from the tip: unlike the person's, which is a black or white arrow with a tail.
const SHAPE: [(f64, f64); 4] = [(0.0, 0.0), (5.8, 17.5), (8.9, 8.9), (17.5, 5.8)];

pub struct Pointers {
    app: Application,
    on: Cell<bool>,
    ones: RefCell<BTreeMap<Id, Rc<One>>>,
}

impl Pointers {
    pub fn new(app: &Application) -> Rc<Pointers> {
        Rc::new(Pointers {
            app: app.clone(),
            on: Cell::new(true),
            ones: RefCell::default(),
        })
    }

    /// Whether they show at all.
    pub fn set_on(&self, on: bool) {
        self.on.set(on);
        if !on {
            self.show(None);
        }
    }

    /// Request `id` acts at a place. With `None` all go at once.
    pub fn show(&self, told: Option<(Id, Pointed)>) {
        let mut ones = self.ones.borrow_mut();
        let Some((id, pointed)) = told.filter(|_| self.on.get()) else {
            ones.values().for_each(|one| one.hide());
            ones.clear();
            return;
        };
        // Those that have gone needn't be kept: each request has a new one.
        ones.retain(|other, one| *other == id || one.window.is_visible());
        ones.entry(id)
            .or_insert_with(|| One::new(&self.app))
            .show(pointed);
    }

    /// The windows or the workspaces are others now.
    pub fn look(&self) {
        for one in self.ones.borrow().values() {
            one.look();
        }
    }
}

/// What it does now.
#[derive(Debug, Clone)]
struct Doing {
    pointed: Pointed,
    spot: Spot,
    /// The monitor's left upper corner.
    corner: [i32; 2],
    /// Since when it is drawn; none before the first time.
    begun: Option<Instant>,
}

struct One {
    window: ApplicationWindow,
    area: DrawingArea,
    doing: RefCell<Option<Doing>>,
    /// It is drawn anew with each frame.
    moving: Cell<bool>,
    /// It is looked at now and then.
    watched: Cell<bool>,
}

impl One {
    fn new(app: &Application) -> Rc<One> {
        let window = ApplicationWindow::new(app);
        window.add_css_class("agent-pointer");
        window.set_title(Some("skyarch pointer"));
        window.init_layer_shell();
        window.set_namespace(Some(AGENT_POINTER));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);
        // From the monitor's corner, whatever the bar keeps free.
        window.set_exclusive_zone(-1);
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Top, true);
        window.set_default_size(POINTER_SIZE, POINTER_SIZE);
        window.set_can_target(false);
        window.connect_map(crate::conversation::pass_through);
        let area: DrawingArea = glib::Object::builder()
            .property("accessible-role", gtk::AccessibleRole::Presentation)
            .build();
        area.set_content_width(POINTER_SIZE);
        area.set_content_height(POINTER_SIZE);
        window.set_child(Some(&area));
        let one = Rc::new(One {
            window,
            area,
            doing: RefCell::default(),
            moving: Cell::default(),
            watched: Cell::default(),
        });
        let drawn = Rc::downgrade(&one);
        one.area.set_draw_func(move |area, context, _, _| {
            let one = drawn.upgrade();
            if let Some(doing) = one.and_then(|one| one.doing.borrow().clone()) {
                // What can't be drawn is not worth more than its absence.
                let _ = draw(context, &area.color(), &doing, skyarch_ui::moves(area));
            }
        });
        one
    }

    fn show(self: &Rc<Self>, pointed: Pointed) {
        let Some((spot, monitor)) = seen(&pointed) else {
            return self.hide();
        };
        let corner = monitor.geometry();
        let on_it = self.window.monitor().as_ref() == Some(&monitor);
        if !on_it {
            // A surface can't go to another monitor.
            self.window.set_visible(false);
            self.window.set_monitor(Some(&monitor));
        }
        *self.doing.borrow_mut() = Some(Doing {
            pointed,
            spot,
            corner: [corner.x(), corner.y()],
            begun: self.window.is_mapped().then(Instant::now),
        });
        self.put();
        self.window.present();
        self.moves();
        self.watch();
    }

    fn hide(&self) {
        self.doing.take();
        self.window.set_visible(false);
    }

    /// Hides it if its window can't be seen there any more, and goes with one that was moved.
    fn look(&self) {
        let Some(mut doing) = self.doing.borrow().clone() else {
            return;
        };
        match seen(&doing.pointed) {
            Some((spot, _)) if spot.monitor == doing.spot.monitor => {
                if spot != doing.spot {
                    doing.spot = spot;
                    *self.doing.borrow_mut() = Some(doing);
                    self.put();
                    self.area.queue_draw();
                }
            }
            _ => self.hide(),
        }
    }

    /// Looks now and then for as long as it shows, and has it fade when its time is over.
    fn watch(self: &Rc<Self>) {
        if self.watched.replace(true) {
            return;
        }
        let this = self.clone();
        let mut last = Instant::now();
        glib::timeout_add_local(LOOK, move || {
            this.look();
            let doing = this.doing.borrow().clone();
            let Some(doing) = doing else {
                this.watched.set(false);
                return glib::ControlFlow::Break;
            };
            match doing.begun {
                Some(begun) => {
                    last = Instant::now();
                    let moves = skyarch_ui::moves(&this.area);
                    if Look::of(&doing.pointed, begun.elapsed(), moves).is_none_or(|l| l.moving) {
                        this.moves();
                    }
                }
                // Nothing is drawn, as while the screen is locked.
                None if last.elapsed() > POINTER_STAYS => this.hide(),
                None => {}
            }
            glib::ControlFlow::Continue
        });
    }

    /// Draws it with each frame for as long as something of it moves.
    fn moves(self: &Rc<Self>) {
        if self.moving.replace(true) {
            return;
        }
        let this = self.clone();
        self.area.add_tick_callback(move |area, _| {
            let goes_on = this.step(skyarch_ui::moves(area));
            this.moving.set(goes_on);
            match goes_on {
                true => glib::ControlFlow::Continue,
                false => glib::ControlFlow::Break,
            }
        });
    }

    /// One frame. Whether the next is another.
    fn step(&self, moves: bool) -> bool {
        let look = match self.doing.borrow_mut().as_mut() {
            Some(doing) => {
                let begun = *doing.begun.get_or_insert_with(Instant::now);
                Look::of(&doing.pointed, begun.elapsed(), moves)
            }
            None => return false,
        };
        let Some(look) = look else {
            self.hide();
            return false;
        };
        self.put();
        self.area.queue_draw();
        look.moving
    }

    /// Has the surface where it is to be now.
    fn put(&self) {
        let doing = self.doing.borrow();
        let Some(doing) = doing.as_ref() else { return };
        let [x, y, ..] = pointer_box(doing.place(skyarch_ui::moves(&self.area)));
        for (edge, margin) in [
            (Edge::Left, x - doing.corner[0]),
            (Edge::Top, y - doing.corner[1]),
        ] {
            if self.window.margin(edge) != margin {
                self.window.set_margin(edge, margin);
            }
        }
    }
}

/// Where a pointer is seen, and that monitor.
fn seen(pointed: &Pointed) -> Option<(Spot, gdk::Monitor)> {
    let hyprland = Instance::find().ok()?;
    let (monitors, windows) = (hyprland.monitors().ok()?, hyprland.windows().ok()?);
    let spot = pointed.spot(&monitors, &windows, &hyprland.layers().ok()?)?;
    let known = gdk::Display::default()?.monitors();
    let mut known = known.iter::<gdk::Monitor>().flatten();
    let monitor = known.find(|m| m.connector().is_some_and(|name| name == spot.monitor))?;
    Some((spot, monitor))
}

impl Doing {
    fn look(&self, moves: bool) -> Option<Look> {
        let shown = self.begun.map_or(Duration::ZERO, |begun| begun.elapsed());
        Look::of(&self.pointed, shown, moves)
    }

    /// Where it points to now: on its way, or at rest where its window is.
    fn place(&self, moves: bool) -> [i32; 2] {
        let way = self.look(moves).map_or(1.0, |look| look.way);
        match self.pointed.from {
            Some(from) if way < 1.0 => {
                let to = self.pointed.to;
                [0, 1].map(|i| from[i] + (f64::from(to[i] - from[i]) * way).round() as i32)
            }
            _ => self.spot.place,
        }
    }
}

/// How it looks at a moment.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Look {
    /// How far it is on its way, from 0 to 1.
    way: f64,
    /// How far the click's ring is, from 0 to 1.
    ring: Option<f64>,
    /// How much of it is seen: it fades at the end.
    strength: f64,
    /// Whether it looks different a moment later.
    moving: bool,
}

impl Look {
    /// So long after it began; none once it is over. With less motion it is there at once, its ring stays as it
    /// is, and it goes without fading.
    fn of(pointed: &Pointed, shown: Duration, moves: bool) -> Option<Look> {
        let drags = pointed.deed == Deed::Drag;
        let takes = match pointed.from {
            Some(from) if moves && from != pointed.to => match drags {
                true => DRAGS,
                false => POINTER_GLIDES,
            },
            _ => Duration::ZERO,
        };
        if shown < takes {
            let part = shown.as_secs_f64() / takes.as_secs_f64();
            return Some(Look {
                // A drag goes as evenly as the pointer that does it.
                way: if drags {
                    part
                } else {
                    1.0 - (1.0 - part).powi(3)
                },
                ring: None,
                strength: 1.0,
                moving: true,
            });
        }
        let there = shown - takes;
        let ring = (pointed.deed != Deed::Move && there < RINGS)
            .then(|| there.as_secs_f64() / RINGS.as_secs_f64());
        let fading = there.saturating_sub(POINTER_STAYS);
        if fading >= POINTER_FADES || (!moves && !fading.is_zero()) {
            return None;
        }
        Some(Look {
            way: 1.0,
            ring,
            strength: 1.0 - fading.as_secs_f64() / POINTER_FADES.as_secs_f64(),
            moving: ring.is_some() || !fading.is_zero(),
        })
    }
}

fn draw(
    context: &cairo::Context,
    accent: &gdk::RGBA,
    doing: &Doing,
    moves: bool,
) -> Result<(), cairo::Error> {
    let Some(look) = doing.look(moves) else {
        return Ok(());
    };
    if look.way >= 1.0 {
        // Nothing past its window's edge.
        let [left, top, ..] = pointer_box(doing.spot.place);
        let [x, y, width, height] = doing.spot.drawn.map(f64::from);
        context.rectangle(x - f64::from(left), y - f64::from(top), width, height);
        context.clip();
    }
    let middle = f64::from(POINTER_SIZE) / 2.0;
    context.translate(middle, middle);
    let ink = |strength: f64| {
        let [red, green, blue] = [accent.red(), accent.green(), accent.blue()].map(f64::from);
        context.set_source_rgba(red, green, blue, strength * look.strength);
    };
    let white = |strength: f64| context.set_source_rgba(1.0, 1.0, 1.0, strength * look.strength);

    let pressed = doing.pointed.deed == Deed::Drag && look.way < 1.0;
    if pressed {
        ink(0.35);
        context.arc(0.0, 0.0, RING.0 * 2.0, 0.0, TAU);
        context.fill()?;
    }
    if let Some(ring) = look.ring {
        let widest = if doing.pointed.rough {
            ROUGH_RING
        } else {
            RING.1
        };
        let (radius, strength) = match moves {
            true => (
                RING.0 + (widest - RING.0) * (1.0 - (1.0 - ring).powi(2)),
                1.0 - ring,
            ),
            false => (widest * 0.75, 0.8),
        };
        // Which button, by what of it is filled: nothing for the left, the right half, the middle.
        ink(strength * 0.45);
        match doing.pointed.deed {
            Deed::Right => context.arc(0.0, 0.0, radius, -FRAC_PI_2, FRAC_PI_2),
            Deed::Middle => context.arc(0.0, 0.0, radius / 2.0, 0.0, TAU),
            _ => {}
        }
        context.fill()?;
        // Seen on what has the accent's colour too.
        white(strength * 0.6);
        context.set_line_width(4.5);
        context.arc(0.0, 0.0, radius, 0.0, TAU);
        context.stroke_preserve()?;
        ink(strength);
        context.set_line_width(2.5);
        context.stroke()?;
    }

    context.set_line_join(cairo::LineJoin::Round);
    let mut points = SHAPE.into_iter();
    if let Some((x, y)) = points.next() {
        context.move_to(x, y);
    }
    for (x, y) in points {
        context.line_to(x, y);
    }
    context.close_path();
    context.set_source_rgba(0.0, 0.0, 0.0, 0.25 * look.strength);
    context.set_line_width(4.5);
    context.stroke_preserve()?;
    white(1.0);
    context.set_line_width(3.0);
    context.stroke_preserve()?;
    ink(1.0);
    context.fill()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pointed(deed: Deed, from: Option<[i32; 2]>) -> Pointed {
        Pointed {
            deed,
            from,
            to: [300, 200],
            window: skyarch_hypr::Address(1),
            at: [0, 0],
            size: [800, 600],
            rough: false,
        }
    }

    fn at(pointed: &Pointed, ms: u64, moves: bool) -> Option<Look> {
        Look::of(pointed, Duration::from_millis(ms), moves)
    }

    #[test]
    fn it_comes_rings_rests_and_goes() {
        let click = pointed(Deed::Left, Some([100, 100]));
        let on_its_way = at(&click, 80, true).unwrap();
        assert!(
            on_its_way.way > 0.5 && on_its_way.way < 1.0,
            "fast at first"
        );
        assert_eq!(on_its_way.ring, None, "the click shows where it is");
        let there = at(&click, 170, true).unwrap();
        assert!(there.way == 1.0 && there.ring.is_some() && there.moving);
        let rests = at(&click, 900, true).unwrap();
        assert_eq!((rests.ring, rests.strength), (None, 1.0));
        assert!(!rests.moving, "nothing is drawn meanwhile");
        let fades = at(&click, 1660, true).unwrap();
        assert!(fades.moving && fades.strength < 1.0);
        assert_eq!(at(&click, 1800, true), None);
    }

    #[test]
    fn a_move_has_no_ring_and_what_comes_from_nowhere_no_way() {
        let moved = pointed(Deed::Move, Some([100, 100]));
        assert!((0..1700).all(|ms| at(&moved, ms, true).unwrap().ring.is_none()));
        let appears = at(&pointed(Deed::Right, None), 0, true).unwrap();
        assert_eq!((appears.way, appears.ring), (1.0, Some(0.0)));
    }

    #[test]
    fn a_drag_goes_evenly_and_ends_with_a_ring() {
        let drag = pointed(Deed::Drag, Some([100, 100]));
        let half = at(&drag, 95, true).unwrap();
        assert!((half.way - 0.5).abs() < 0.01 && half.ring.is_none());
        assert!(at(&drag, 200, true).unwrap().ring.is_some());
    }

    #[test]
    fn with_less_motion_it_is_there_at_once() {
        let click = pointed(Deed::Left, Some([100, 100]));
        assert_eq!(at(&click, 0, false).unwrap().way, 1.0);
        assert_eq!(at(&click, 1390, false).unwrap().strength, 1.0);
        assert_eq!(at(&click, 1410, false), None);
    }

    #[test]
    fn on_its_way_it_is_where_the_daemon_takes_it_to_be() {
        let mut doing = Doing {
            pointed: pointed(Deed::Drag, Some([100, 100])),
            spot: Spot {
                monitor: "DP-1".into(),
                place: [310, 220],
                drawn: [278, 188, 64, 64],
            },
            corner: [0, 0],
            begun: None,
        };
        assert_eq!(doing.place(true), [100, 100]);
        let way = doing.pointed.way();
        doing.begun = Instant::now().checked_sub(DRAGS / 2);
        let [x, y, width, height] = pointer_box(doing.place(true));
        assert!(way.iter().any(|w| {
            x >= w[0] && y >= w[1] && x + width <= w[0] + w[2] && y + height <= w[1] + w[3]
        }));
        // Once there it is where its window is by now.
        doing.begun = Instant::now().checked_sub(DRAGS * 2);
        assert_eq!(doing.place(true), [310, 220]);
    }
}
