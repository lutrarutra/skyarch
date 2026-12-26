//! The agent's own pointer, where it acts: it comes from the last place as a hand would move it, a ring shows each
//! click once it is there, and it stays, fainter after a while, until the next or until its request ends or waits for
//! the person. The daemon says where (`Pointed`), when that is done already: nothing waits for the pointer. The
//! person's pointer is another one and stays theirs. Each request that acts has one.
//!
//! It is a small surface over the windows that never has the keyboard and that clicks go through
//! (`skyarch_hypr::AGENT_POINTER`). It is there only while its window can be seen at that place, and is drawn only
//! within that: the daemon paints it over with the window's picture in what the agent sees. Nothing runs while
//! none shows or it rests.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::f64::consts::{FRAC_PI_2, TAU};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, DrawingArea, cairo, gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use skyarch_hypr::{
    AGENT_POINTER, Deed, Instance, POINTER_DRAGS, POINTER_FADES, POINTER_SIZE, POINTER_STAYS,
    POINTER_TAKES_HOLD, Pointed, Spot, along, glide, pointer_box,
};

use crate::runs::Id;

/// How long one that wasn't there takes to be seen in full, on its way.
const APPEARS: Duration = Duration::from_millis(80);
/// How much of it is seen after a while at rest.
const RESTS: f64 = 0.55;
/// How long the ring of a click shows.
const RINGS: Duration = Duration::from_millis(450);
/// How often it is looked whether its window is still there, and for how long after a deed or a change. Later only
/// where the compositor tells of something.
const LOOK: Duration = Duration::from_millis(100);
const LOOKS: Duration = Duration::from_secs(2);
/// So many requests that ended are remembered: what one did last may be told after its end.
const ENDED: usize = 16;
/// The ring's radius at first and at last, and that at a place that is known only roughly.
const RING: (f64, f64) = (5.0, 20.0);
const ROUGH_RING: f64 = 29.0;
/// Its shape, from the tip: unlike the person's, which is a black or white arrow with a tail.
const SHAPE: [(f64, f64); 4] = [(0.0, 0.0), (5.8, 17.5), (8.9, 8.9), (17.5, 5.8)];

pub struct Pointers {
    app: Application,
    on: Cell<bool>,
    ones: RefCell<BTreeMap<Id, Rc<One>>>,
    ended: RefCell<VecDeque<Id>>,
}

impl Pointers {
    pub fn new(app: &Application) -> Rc<Pointers> {
        Rc::new(Pointers {
            app: app.clone(),
            on: Cell::new(true),
            ones: RefCell::default(),
            ended: RefCell::default(),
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
        let one = ones.entry(id).or_insert_with(|| One::new(&self.app));
        one.show(pointed);
        if self.ended.borrow().contains(&id) {
            one.goes(POINTER_STAYS);
        }
    }

    /// Request `id` is over: its pointer goes, though not before its last deed could be seen.
    pub fn over(&self, id: Id) {
        let mut ended = self.ended.borrow_mut();
        ended.push_back(id);
        if ended.len() > ENDED {
            ended.pop_front();
        }
        if let Some(one) = self.ones.borrow().get(&id) {
            one.goes(POINTER_STAYS);
        }
    }

    /// Request `id` waits for the person: its pointer goes until it acts again.
    pub fn waits(&self, id: Id) {
        if let Some(one) = self.ones.borrow().get(&id) {
            one.goes(RINGS);
        }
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
    path: Path,
    /// It wasn't there before.
    appears: bool,
    told: Instant,
    /// Since when it is drawn; none before the first time.
    begun: Option<Instant>,
    /// How long it had been drawn at the last frame.
    shown: Duration,
    ends: Option<Ends>,
}

/// It goes.
#[derive(Debug, Clone, Copy)]
struct Ends {
    since: Instant,
    /// It is seen for at least so long where its last deed was.
    stays: Duration,
}

struct One {
    window: ApplicationWindow,
    area: DrawingArea,
    doing: RefCell<Option<Doing>>,
    /// It is drawn anew with each frame.
    moving: Cell<bool>,
    /// It is looked at now and then, and until when.
    watched: Cell<bool>,
    until: Cell<Instant>,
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
            until: Cell::new(Instant::now()),
        });
        let drawn = Rc::downgrade(&one);
        one.area.set_draw_func(move |area, context, _, _| {
            let one = drawn.upgrade();
            if let Some(doing) = one.as_ref().and_then(|one| one.doing.borrow().clone()) {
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
        let there = self.window.is_mapped();
        let path = match self.doing.borrow().as_ref().filter(|_| there) {
            Some(doing) => doing.goes_on(&pointed, skyarch_ui::moves(&self.area)),
            None => Path::new(&pointed),
        };
        let told = Instant::now();
        *self.doing.borrow_mut() = Some(Doing {
            pointed,
            spot,
            corner: [corner.x(), corner.y()],
            path,
            appears: !there,
            told,
            begun: there.then_some(told),
            shown: Duration::ZERO,
            ends: None,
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

    /// Has it fade once it has been where its last deed was for `stays`, and now if it has.
    fn goes(self: &Rc<Self>, stays: Duration) {
        if let Some(doing) = self.doing.borrow_mut().as_mut() {
            let since = Instant::now();
            doing.ends.get_or_insert(Ends { since, stays });
        }
        self.watch();
    }

    /// Hides it if its window can't be seen there any more, and goes with one that was moved.
    fn look(self: &Rc<Self>) {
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
                    // It may go on moving, of which the compositor doesn't tell.
                    self.watch();
                }
            }
            _ => self.hide(),
        }
    }

    /// Looks now and then for a while, and has it fade when its time is over.
    fn watch(self: &Rc<Self>) {
        self.until.set(Instant::now() + LOOKS);
        if self.watched.replace(true) {
            return;
        }
        let this = self.clone();
        glib::timeout_add_local(LOOK, move || {
            this.look();
            let goes_on = this.watched_on();
            this.watched.set(goes_on);
            match goes_on {
                true => glib::ControlFlow::Continue,
                false => glib::ControlFlow::Break,
            }
        });
    }

    /// Has it move if it is time for that. Whether to look again.
    fn watched_on(self: &Rc<Self>) -> bool {
        let doing = self.doing.borrow().clone();
        let Some(doing) = doing else {
            return false;
        };
        let moves = skyarch_ui::moves(&self.area);
        match doing.begun {
            Some(begun) => match doing.look(begun.elapsed(), moves) {
                Some(look) => {
                    if look.moving {
                        self.moves();
                    }
                    // Without motion it goes by itself.
                    look.moving
                        || doing.ends.is_some()
                        || !moves
                        || Instant::now() < self.until.get()
                }
                None => {
                    self.hide();
                    false
                }
            },
            // Nothing is drawn, as while the screen is locked.
            None if doing.told.elapsed() > POINTER_STAYS => {
                self.hide();
                false
            }
            None => true,
        }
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
        // The time that this frame is for: those of the frames are as even as the frames.
        let clock = self.area.frame_clock();
        let late = clock.map_or(0, |clock| glib::monotonic_time() - clock.frame_time());
        let late = Duration::from_micros(u64::try_from(late).unwrap_or_default());
        let now = Instant::now();
        let now = now.checked_sub(late.min(LOOK)).unwrap_or(now);
        let look = match self.doing.borrow_mut().as_mut() {
            Some(doing) => {
                let begun = *doing.begun.get_or_insert_with(|| {
                    // It took a moment to be there, and is to arrive no later for that.
                    doing.path.hurry(now.saturating_duration_since(doing.told));
                    now
                });
                doing.shown = now.saturating_duration_since(begun);
                doing.look(doing.shown, moves)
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

/// The way it takes: to where it is to be without a halt, then along with a drag.
#[derive(Debug, Clone)]
struct Path {
    legs: Vec<Leg>,
    /// How far along the legs it begins, and how fast it is there, in layout pixels and those a second.
    start: f64,
    speed: f64,
    glides: Duration,
    drag: Option<Leg>,
}

#[derive(Debug, Clone, Copy)]
struct Leg {
    ends: [[i32; 2]; 2],
    /// A drag's.
    straight: bool,
}

impl Leg {
    fn length(&self) -> f64 {
        let [from, to] = self.ends;
        f64::from(to[0] - from[0]).hypot(f64::from(to[1] - from[1]))
    }

    fn at(&self, part: f64) -> [i32; 2] {
        along(self.ends, part, self.straight)
    }
}

impl Path {
    /// For one that wasn't there.
    fn new(pointed: &Pointed) -> Path {
        let from = pointed.was.or(pointed.from).unwrap_or(pointed.to);
        Path::on(Vec::new(), 0.0, 0.0, from, pointed)
    }

    /// Along the `legs` first, from `start` and at `speed`, then from `from` to where `pointed` says.
    fn on(mut legs: Vec<Leg>, start: f64, speed: f64, from: [i32; 2], pointed: &Pointed) -> Path {
        let drag = pointed.from.filter(|_| pointed.deed == Deed::Drag);
        let leg = |from, to, straight| Leg {
            ends: [from, to],
            straight,
        };
        legs.push(leg(from, drag.unwrap_or(pointed.to), false));
        legs.retain(|leg| leg.length() > 0.0);
        let left = legs.iter().map(Leg::length).sum::<f64>() - start;
        let glides = glide(left);
        Path {
            legs,
            start,
            speed,
            glides: match drag {
                Some(_) => glides.min(POINTER_TAKES_HOLD),
                None => glides,
            },
            drag: drag.map(|from| leg(from, pointed.to, true)),
        }
    }

    fn takes(&self) -> Duration {
        self.glides + self.drag.map_or(Duration::ZERO, |_| POINTER_DRAGS)
    }

    /// Takes so much less time, though never so little that it jumps.
    fn hurry(&mut self, late: Duration) {
        let least = self.glides.min(POINTER_TAKES_HOLD);
        self.glides = self.glides.saturating_sub(late).max(least);
    }

    /// How far along the legs it is after `shown`, and how fast: slow at both ends, or as fast at first as it was.
    fn far(&self, shown: Duration) -> (f64, f64) {
        let left = self.legs.iter().map(Leg::length).sum::<f64>() - self.start;
        let takes = self.glides.as_secs_f64();
        if shown >= self.glides {
            return (self.start + left, 0.0);
        }
        let t = shown.as_secs_f64() / takes;
        // Faster, it would go past the end and come back.
        let first = (self.speed * takes).min(3.0 * left);
        let gone = left * t * t * (3.0 - 2.0 * t) + first * t * (1.0 - t).powi(2);
        let speed = left * 6.0 * t * (1.0 - t) + first * (1.0 - t) * (1.0 - 3.0 * t);
        (self.start + gone, speed / takes)
    }

    /// The leg it is on at `far`, and how far on that.
    fn leg(&self, mut far: f64) -> Option<(usize, f64)> {
        for (i, leg) in self.legs.iter().enumerate() {
            let length = leg.length();
            if far <= length || i + 1 == self.legs.len() {
                return Some((i, far.min(length)));
            }
            far -= length;
        }
        None
    }

    /// Where it is after `shown`; none once it is there.
    fn place(&self, shown: Duration) -> Option<[i32; 2]> {
        if shown < self.glides {
            let (i, far) = self.leg(self.far(shown).0)?;
            return Some(self.legs[i].at(far / self.legs[i].length()));
        }
        // As evenly as the pointer that does it.
        let part = (shown - self.glides).as_secs_f64() / POINTER_DRAGS.as_secs_f64();
        let drag = self.drag.filter(|_| part < 1.0)?;
        Some(drag.at(part))
    }

    fn drags(&self, shown: Duration) -> bool {
        self.drag.is_some() && shown >= self.glides && shown < self.takes()
    }

    /// The way from where it is after `shown` to where `pointed` says, through where it was to go before: that was
    /// done too, and the daemon knows this way. None if it is there already.
    fn goes_on(&self, shown: Duration, pointed: &Pointed) -> Option<Path> {
        let drags = self.drags(shown);
        let (far, speed) = match self.drag.filter(|_| drags) {
            Some(drag) => {
                let speed = drag.length() / POINTER_DRAGS.as_secs_f64();
                (speed * (shown - self.glides).as_secs_f64(), speed)
            }
            None if shown < self.glides => self.far(shown),
            None => return None,
        };
        let (mut legs, start) = match drags {
            true => (Vec::new(), far),
            false => {
                let (i, on) = self.leg(far)?;
                (self.legs[i..].to_vec(), on)
            }
        };
        legs.extend(self.drag);
        let from = legs.last()?.ends[1];
        Some(Path::on(legs, start, speed, from, pointed))
    }
}

impl Doing {
    /// Where it points to now: on its way, or at rest where its window is.
    fn place(&self, moves: bool) -> [i32; 2] {
        let way = self.path.place(self.shown).filter(|_| moves);
        way.unwrap_or(self.spot.place)
    }

    /// The way to what is told now, from where it is.
    fn goes_on(&self, pointed: &Pointed, moves: bool) -> Path {
        // Since the last frame it hasn't moved.
        let on = self.path.goes_on(self.shown, pointed).filter(|_| moves);
        on.unwrap_or_else(|| Path::on(Vec::new(), 0.0, 0.0, self.spot.place, pointed))
    }

    /// How it looks so long after it began; none once it is over. With less motion it is there at once, its ring
    /// stays as it is, and it goes a moment later without fading.
    fn look(&self, shown: Duration, moves: bool) -> Option<Look> {
        let ring = |there: Duration| {
            (self.pointed.deed != Deed::Move && there < RINGS)
                .then(|| there.as_secs_f64() / RINGS.as_secs_f64())
        };
        if !moves {
            return (shown <= POINTER_STAYS).then(|| Look {
                drags: false,
                ring: ring(shown),
                strength: 1.0,
                moving: shown < RINGS && self.pointed.deed != Deed::Move,
            });
        }
        let part = |of: Duration, all: Duration| (of.as_secs_f64() / all.as_secs_f64()).min(1.0);
        let takes = self.path.takes();
        let appeared = match self.appears && !takes.is_zero() {
            true => part(shown, APPEARS),
            false => 1.0,
        };
        let Some(there) = shown.checked_sub(takes) else {
            return Some(Look {
                drags: self.path.drags(shown),
                ring: None,
                strength: appeared,
                moving: true,
            });
        };
        let faints = part(there.saturating_sub(POINTER_STAYS), POINTER_FADES);
        let begun = self.begun.unwrap_or(self.told);
        let goes = self.ends.and_then(|ends| {
            let at = ends.since.saturating_duration_since(begun);
            shown.checked_sub(at.max(takes + ends.stays))
        });
        if goes.is_some_and(|goes| goes >= POINTER_FADES) {
            return None;
        }
        let left = goes.map_or(1.0, |goes| 1.0 - part(goes, POINTER_FADES));
        let ring = ring(there);
        Some(Look {
            drags: false,
            ring,
            strength: appeared * (1.0 - (1.0 - RESTS) * faints) * left,
            moving: ring.is_some() || (faints > 0.0 && faints < 1.0) || goes.is_some(),
        })
    }
}

/// How it looks at a moment.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Look {
    /// It goes along with a drag.
    drags: bool,
    /// How far the click's ring is, from 0 to 1.
    ring: Option<f64>,
    /// How much of it is seen.
    strength: f64,
    /// Whether it looks different a moment later.
    moving: bool,
}

fn draw(
    context: &cairo::Context,
    accent: &gdk::RGBA,
    doing: &Doing,
    moves: bool,
) -> Result<(), cairo::Error> {
    let Some(look) = doing.look(doing.shown, moves) else {
        return Ok(());
    };
    if !moves || doing.path.place(doing.shown).is_none() {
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

    if look.drags {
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

    const MS: fn(u64) -> Duration = Duration::from_millis;

    fn pointed(deed: Deed, from: Option<[i32; 2]>) -> Pointed {
        Pointed {
            deed,
            from,
            was: None,
            to: [300, 200],
            window: skyarch_hypr::Address(1),
            at: [0, 0],
            size: [800, 600],
            rough: false,
        }
    }

    fn doing(pointed: Pointed) -> Doing {
        let now = Instant::now();
        Doing {
            path: Path::new(&pointed),
            spot: Spot {
                monitor: "DP-1".into(),
                place: pointed.to,
                drawn: pointer_box(pointed.to),
            },
            pointed,
            corner: [0, 0],
            appears: false,
            told: now,
            begun: Some(now),
            shown: Duration::ZERO,
            ends: None,
        }
    }

    fn at(doing: &Doing, ms: u64) -> Option<Look> {
        doing.look(MS(ms), true)
    }

    #[test]
    fn it_comes_rings_and_rests_until_its_request_is_over() {
        let mut click = doing(pointed(Deed::Left, Some([100, 100])));
        let on_its_way = at(&click, 80).unwrap();
        assert!(on_its_way.moving && click.path.place(MS(80)).is_some());
        assert_eq!(on_its_way.ring, None, "the click shows where it is");
        let there = at(&click, 290).unwrap();
        assert!(there.ring.is_some() && there.moving && click.path.place(MS(290)).is_none());
        let rests = at(&click, 1000).unwrap();
        assert_eq!((rests.ring, rests.strength), (None, 1.0));
        assert!(!rests.moving, "nothing is drawn meanwhile");
        let faints = at(&click, 1750).unwrap();
        assert!(faints.moving && faints.strength < 1.0 && faints.strength > RESTS);
        let faint = at(&click, 600_000).unwrap();
        assert!(!faint.moving && (faint.strength - RESTS).abs() < 1e-9);

        // Over in the meantime, it fades from then on.
        let ends = |after: u64, stays| {
            let since = click.told + MS(after);
            Some(Ends { since, stays })
        };
        let late = ends(5000, POINTER_STAYS);
        // Over right after the click, that is still to be seen.
        let soon = ends(20, POINTER_STAYS);
        click.ends = late;
        assert_eq!(at(&click, 4900).unwrap().strength, faint.strength);
        let fades = at(&click, 5100).unwrap();
        assert!(fades.moving && fades.strength < faint.strength);
        assert_eq!(at(&click, 5200), None);
        click.ends = soon;
        assert_eq!(at(&click, 1500).unwrap().strength, 1.0);
        assert_eq!(at(&click, 1900), None);
    }

    #[test]
    fn it_goes_slowly_at_both_ends_and_arrives_in_time() {
        let mut far = pointed(Deed::Left, Some([100, 200]));
        far.to = [1500, 900];
        let path = Path::new(&far);
        assert_eq!(path.takes(), skyarch_hypr::POINTER_GLIDES);
        // As far with each frame of a 60 Hz screen as a way that isn't mostly done in two or three.
        let places: Vec<_> = (0..18)
            .map(|i| path.place(MS(i * 16)).unwrap_or(far.to))
            .collect();
        let steps: Vec<f64> = places
            .windows(2)
            .map(|p| f64::from(p[1][0] - p[0][0]).hypot(f64::from(p[1][1] - p[0][1])))
            .collect();
        let all: f64 = steps.iter().sum();
        assert!(steps.iter().all(|step| *step < all / 9.0), "{steps:?}");
        assert!(steps[0] < 40.0 && steps[16] < 40.0, "{steps:?}");
        // One that had to be put up first is a little faster.
        let mut late = path.clone();
        late.hurry(MS(60));
        assert_eq!(late.takes(), path.takes() - MS(60));
        late.hurry(MS(5000));
        assert_eq!(late.takes(), POINTER_TAKES_HOLD);
    }

    #[test]
    fn what_comes_on_its_way_is_gone_on_to_without_a_jump() {
        let first = pointed(Deed::Left, Some([1000, 200]));
        let path = Path::new(&first);
        let shown = MS(100);
        let mut next = pointed(Deed::Left, Some(first.to));
        next.to = [300, 700];
        let on = path.goes_on(shown, &next).unwrap();
        assert_eq!(on.place(Duration::ZERO), path.place(shown));
        // Nor does it halt.
        let speeds = [path.far(shown).1, on.far(Duration::ZERO).1];
        assert!(
            (speeds[0] - speeds[1]).abs() < 1.0 && speeds[1] > 1000.0,
            "{speeds:?}"
        );
        // It is on the ways that the daemon was told, and there in time.
        let ways = [first.way(), next.way()].concat();
        for ms in 0..=280 {
            let place = on.place(MS(ms)).unwrap_or(next.to);
            let [x, y, w, h] = pointer_box(place);
            let holds = |b: &[i32; 4]| {
                x >= b[0] && y >= b[1] && x + w <= b[0] + b[2] && y + h <= b[1] + b[3]
            };
            assert!(ways.iter().any(holds), "{place:?} after {ms} ms");
        }
        assert!(on.takes() <= skyarch_hypr::POINTER_GLIDES);
        assert!(path.goes_on(MS(400), &next).is_none(), "it was there");
    }

    #[test]
    fn a_move_has_no_ring_and_what_was_there_already_no_way() {
        let moved = doing(pointed(Deed::Move, Some([100, 100])));
        assert!((0..1700).all(|ms| at(&moved, ms).unwrap().ring.is_none()));
        let again = doing(pointed(Deed::Right, Some([300, 200])));
        assert_eq!(again.path.takes(), Duration::ZERO);
        assert_eq!(at(&again, 0).unwrap().ring, Some(0.0));
        let mut appears = doing(pointed(Deed::Left, Some([200, 200])));
        appears.appears = true;
        assert_eq!(at(&appears, 0).unwrap().strength, 0.0);
        assert_eq!(at(&appears, 90).unwrap().strength, 1.0);
    }

    #[test]
    fn a_drag_is_come_to_goes_evenly_and_ends_with_a_ring() {
        let mut told = pointed(Deed::Drag, Some([100, 100]));
        told.was = Some([600, 500]);
        let drag = doing(told.clone());
        assert_eq!(drag.path.place(Duration::ZERO), Some([600, 500]));
        assert!(!at(&drag, 50).unwrap().drags, "nothing is held yet");
        let held = POINTER_TAKES_HOLD.as_millis() as u64;
        assert_eq!(drag.path.place(MS(held)), Some([100, 100]));
        assert!(at(&drag, held).unwrap().drags);
        assert_eq!(drag.path.place(MS(held + 95)), Some([200, 150]));
        assert!(at(&drag, held + 200).unwrap().ring.is_some());
        // Gone on from in the middle of it.
        let mut next = pointed(Deed::Left, Some(told.to));
        next.to = [700, 200];
        let on = drag.path.goes_on(MS(held + 95), &next).unwrap();
        assert_eq!(on.place(Duration::ZERO), Some([200, 150]));
    }

    #[test]
    fn with_less_motion_it_is_there_at_once_and_goes_by_itself() {
        let click = doing(pointed(Deed::Left, Some([100, 100])));
        assert_eq!(click.place(false), [300, 200]);
        assert_eq!(click.look(MS(1390), false).unwrap().strength, 1.0);
        assert_eq!(click.look(MS(1410), false), None);
    }

    #[test]
    fn once_there_it_is_where_its_window_is() {
        let mut click = doing(pointed(Deed::Left, Some([100, 100])));
        click.spot.place = [310, 220];
        assert_eq!(click.place(true), [100, 100]);
        click.shown = MS(500);
        assert_eq!(click.place(true), [310, 220]);
        // From there it goes on.
        let mut next = pointed(Deed::Left, Some([300, 200]));
        next.to = [500, 200];
        let on = click.goes_on(&next, true);
        assert_eq!(on.place(Duration::ZERO), Some([310, 220]));
    }
}
