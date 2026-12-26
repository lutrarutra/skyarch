//! Pictures of the screen for other applications: the question whether one gets it, a card in the
//! middle of the screen (the daemon's `ai.skyarch.Pictures1`, for the desktop portal).
//!
//! The person shares the whole screen, or an area they draw on it, or nothing. For a colour there
//! is no card: they click the place, with a line at the top that says who gets it; Escape or Cancel
//! there is a no at once. Who it is, is what the application says of itself. The daemon
//! takes the picture after the answer, so everything of this is taken off the screen before it is
//! sent. As on the approval card, nothing is answered in the first moment ([`ARM`]), and the
//! keyboard shares nothing: `skyarch-shell --approve`, which any program can run, isn't for this.
//!
//! It makes room for what must not be covered or answered by mistake ([`Pictures::make_room`]): while the
//! installer waits for Super+Y, held, or a card to practise on is up, the question is away, and comes back
//! unanswered. And when the approval card changes, it takes no answer for a moment: a second press on
//! Approve may land here. It is away as well while the password is asked for: a veil would take the
//! keyboard from that window. And a yes to an approval that this lies over takes it away instead of
//! counting ([`Pictures::uncover`]), until that card is another one or gone.
//!
//! The conversation's card stays where it is meanwhile: a press here isn't the person turning away from it
//! ([`took_press`], and [`cover::Places`] for the card), and it gives the veils the keyboard ([`is_veiled`]).
//!
//! What the shell brings up by itself, as the card with an answer, waits until the picture is taken ([`is_taken`]):
//! the daemon makes the shell's cards grey in it, and the colour picked under one would be that grey.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use async_channel::Sender;
use gtk::prelude::*;
use gtk::{Align, Application, ApplicationWindow, Label, Orientation, cairo, gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::approval::{ARM, capitalized, label};
use crate::cover::{self, Look};
use crate::password;
use crate::runs::Id;
use crate::watch::{self, Update, Wanted};
use skyarch_ui::{Variant, button, button_with_icon, speak};

/// The name of all its layers: the daemon waits until none is there.
pub const NAMESPACE: &str = "skyarch-picture";
/// The card's width, in layout pixels.
const WIDTH: i32 = 460;
/// An area less wide or high than this, in layout pixels, was a click.
const SMALLEST: f64 = 4.0;
/// By when Hyprland has told of the press that took the veils down.
const TOLD: Duration = Duration::from_millis(500);

/// An area, in layout pixels: left, top, width, height.
type Area = [i32; 4];

/// The longest that a picture is waited for: the daemon gives itself a little over 6 s.
const TAKEN_WITHIN: Duration = Duration::from_secs(10);

/// See [`Pictures::connect_gone`] and [`Pictures::connect_veiled`].
type Told = Box<dyn Fn()>;

/// What takes every click, over the whole screen.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Veils {
    Never,
    Up,
    Gone(Instant),
}

thread_local! {
    static VEILS: Cell<Veils> = const { Cell::new(Veils::Never) };
    /// Since when a picture is being taken.
    static TAKEN: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Whether veils are up: they have the keyboard, for Escape.
pub fn is_veiled() -> bool {
    VEILS.get() == Veils::Up
}

/// Whether the picture that the person gave is being taken now: until the daemon no longer lists it, or says
/// why it didn't, or [`TAKEN_WITHIN`].
pub fn is_taken() -> bool {
    TAKEN.get().is_some()
}

/// Whether the press that Hyprland tells of now was on a veil. A colour is picked with the press itself, and the
/// veils may be gone by then.
pub fn took_press() -> bool {
    match VEILS.get() {
        Veils::Never => false,
        Veils::Up => true,
        Veils::Gone(at) => at.elapsed() < TOLD,
    }
}

pub struct Pictures {
    app: Application,
    card: ApplicationWindow,
    action: Label,
    /// What it gets, and what is known of who gets it.
    what: Label,
    more: Label,
    refused: Label,
    /// Over each monitor, while an area is drawn or a colour picked.
    veils: RefCell<Vec<ApplicationWindow>>,
    /// What applications want, oldest first.
    waiting: RefCell<Vec<Wanted>>,
    /// The one asked about, and since when.
    shown: RefCell<Option<Wanted>>,
    since: Cell<Instant>,
    /// It is away, as something else needs the screen.
    held: Cell<bool>,
    /// It was over the approval that is up.
    aside: Cell<bool>,
    /// The question shown was answered: it stays the first until its picture is taken.
    answered: Cell<bool>,
    /// The last answer sent was a no.
    declined: Cell<bool>,
    /// Told each time that something of it has come up ([`Pictures::connect_came`]).
    came: RefCell<Option<Rc<dyn Fn()>>>,
    /// Told each time it goes off the screen ([`Pictures::connect_gone`]).
    gone: RefCell<Option<Told>>,
    /// Told when veils come up or go, and once a picture is taken ([`Pictures::connect_veiled`]).
    veiled: RefCell<Option<Told>>,
    updates: Sender<Update>,
}

impl Pictures {
    pub fn new(app: &Application, updates: Sender<Update>) -> Rc<Pictures> {
        let window = layer(app, "skyarch: a picture of your screen");
        window.set_keyboard_mode(KeyboardMode::None);
        let card: gtk::Box = glib::Object::builder()
            .property("orientation", Orientation::Vertical)
            .property("spacing", 10)
            .property("accessible-role", gtk::AccessibleRole::AlertDialog)
            .build();
        card.add_css_class("approval-card");
        card.set_size_request(WIDTH, -1);

        let heading = gtk::Box::new(Orientation::Horizontal, 8);
        let dot = gtk::Box::new(Orientation::Horizontal, 0);
        dot.add_css_class("dot");
        dot.set_valign(Align::Center);
        heading.append(&dot);
        heading.append(&label("A picture of your screen", &["title"]));
        card.append(&heading);
        let action = label("", &["action"]);
        card.append(&action);
        let what = label("", &["why"]);
        card.append(&what);
        let more = label("", &["hint"]);
        card.append(&more);
        let refused = label("", &["again"]);
        card.append(&refused);

        let actions = skyarch_ui::actions();
        actions.add_css_class("actions");
        let nothing = answer(Some("lucide-x-symbolic"), "Don't share", Variant::Outline);
        let area = answer(None, "Choose an area", Variant::Outline);
        let everything = answer(
            Some("lucide-check-symbolic"),
            "Share the screen",
            Variant::Solid,
        );
        for button in [&nothing, &area, &everything] {
            actions.append(button);
        }
        card.append(&actions);
        window.set_child(Some(&card));

        let pictures = Rc::new(Pictures {
            app: app.clone(),
            card: window,
            action,
            what,
            more,
            refused,
            veils: RefCell::default(),
            waiting: RefCell::default(),
            shown: RefCell::default(),
            since: Cell::new(Instant::now()),
            held: Cell::default(),
            aside: Cell::default(),
            answered: Cell::default(),
            declined: Cell::default(),
            came: RefCell::default(),
            gone: RefCell::default(),
            veiled: RefCell::default(),
            updates,
        });
        for (button, given) in [(nothing, "nothing"), (everything, "everything")] {
            let weak = Rc::downgrade(&pictures);
            button.connect_clicked(move |_| {
                if let Some(pictures) = weak.upgrade() {
                    pictures.give(given, [0; 4]);
                }
            });
        }
        pictures.tells_when_up(&pictures.card);
        let weak = Rc::downgrade(&pictures);
        area.connect_clicked(move |_| {
            if let Some(pictures) = weak.upgrade()
                && pictures.is_armed()
            {
                pictures.card.set_visible(false);
                pictures.draw_over(false);
            }
        });
        pictures
    }

    /// The card's window, for the gallery's pictures.
    /// Whether it shows, or is about to go.
    pub fn is_there(&self) -> bool {
        self.card.is_visible()
    }

    #[cfg(test)]
    pub fn window(&self) -> &ApplicationWindow {
        &self.card
    }

    /// Calls `came` each time that the question or a veil has come up: it is over what was there.
    pub fn connect_came(&self, came: impl Fn() + 'static) {
        *self.came.borrow_mut() = Some(Rc::new(came));
    }

    fn tells_when_up(self: &Rc<Self>, window: &ApplicationWindow) {
        let weak = Rc::downgrade(self);
        window.connect_map(move |_| {
            let came = weak.upgrade().and_then(|its| its.came.borrow().clone());
            if let Some(came) = came {
                came();
            }
        });
    }

    /// Whether the question or a veil is on the screen, or the picture is being taken.
    pub fn is_up(&self) -> bool {
        self.card.is_visible() || !self.veils.borrow().is_empty() || is_taken()
    }

    /// Calls `gone` each time that something of this goes off the screen: what it lay over can be read.
    pub fn connect_gone(&self, gone: impl Fn() + 'static) {
        *self.gone.borrow_mut() = Some(Box::new(gone));
    }

    /// Calls `veiled` each time that veils come up or go ([`is_veiled`]), and once a picture is taken
    /// ([`is_taken`]).
    pub fn connect_veiled(&self, veiled: impl Fn() + 'static) {
        *self.veiled.borrow_mut() = Some(Box::new(veiled));
    }

    /// Something else that takes every click and the keyboard is over the whole screen, or no longer: the frozen
    /// screen of the user's own screenshots.
    pub fn set_veiled(&self, up: bool) {
        self.set_veils(match up {
            true => Veils::Up,
            false => Veils::Gone(Instant::now()),
        });
    }

    fn set_veils(&self, veils: Veils) {
        VEILS.set(veils);
        self.tell_veiled();
    }

    fn tell_veiled(&self) {
        if let Some(veiled) = self.veiled.borrow().as_ref() {
            veiled();
        }
    }

    /// The approvals' card may have changed. Something needs the screen while `held`: the question
    /// goes, and comes back after. Where the approvals' card `changed`, this one takes no answer for
    /// a moment, nor does a veil: the second click on Approve may land on it.
    pub fn make_room(self: &Rc<Self>, held: bool, changed: bool) {
        let comes_back = changed && self.aside.replace(false);
        if self.held.replace(held) != held || comes_back {
            self.ask("");
        } else if changed && self.is_up() {
            self.since.set(Instant::now());
        }
    }

    /// Goes until the approval over the windows is another one, if any of this lies over the approval that
    /// `look` is at, and says whether it did.
    pub fn uncover(&self, look: Option<&Look>) -> bool {
        let over = |window: &ApplicationWindow| {
            window
                .child()
                .is_some_and(|drawn| cover::uncover(look, window, &drawn, || {}))
        };
        // A veil counts as a whole: it takes the clicks on the card, and dims it.
        let covers = over(&self.card) || self.veils.borrow().iter().any(over);
        if covers {
            self.aside.set(true);
            self.take_down();
        }
        covers
    }

    /// The password is asked for, or no longer: the question goes, and comes back after.
    pub fn password_changed(self: &Rc<Self>) {
        self.ask("");
    }

    /// What applications want now, oldest first: asks about the first, or nothing.
    pub fn show(self: &Rc<Self>, waiting: Vec<Wanted>) {
        let more = waiting.len().saturating_sub(1);
        self.more.set_text(&format!("{more} more waiting"));
        self.more.set_visible(more > 0);
        let next = waiting.first().cloned();
        *self.waiting.borrow_mut() = waiting;
        // One that was answered stays the first until its picture is taken: nothing comes up.
        if *self.shown.borrow() == next {
            return;
        }
        *self.shown.borrow_mut() = next;
        self.answered.set(false);
        self.asks_after("");
    }

    /// The picture is taken, or isn't going to be: asks what is asked next, and then what waited may come up.
    fn asks_after(self: &Rc<Self>, refused: &str) {
        let waited = TAKEN.take().is_some();
        self.ask(refused);
        if waited {
            self.tell_veiled();
        }
    }

    /// The screens changed. The compositor closes what was on one that has gone, and GTK doesn't say so; a
    /// new one has no veil yet. So it all comes up anew, and an area drawn halfway begins again.
    pub fn screens_changed(self: &Rc<Self>) {
        self.ask("");
    }

    /// The daemon didn't take the answer to `id`: asks again, saying why. Not after a no, which
    /// gave nothing anyway: the screen stays the person's.
    pub fn not_given(self: &Rc<Self>, id: Id, error: &str) {
        if !self.declined.get() && self.shown.borrow().as_ref().is_some_and(|w| w.id == id) {
            self.answered.set(false);
            self.asks_after(error);
        }
    }

    /// Asks about the one shown, `refused` being why its last answer didn't count. One that was answered isn't
    /// asked again meanwhile.
    fn ask(self: &Rc<Self>, refused: &str) {
        self.take_down();
        if self.answered.get() || self.held.get() || self.aside.get() || password::is_up() {
            return;
        }
        let Some(wanted) = self.shown.borrow().clone() else {
            return;
        };
        self.since.set(Instant::now());
        if wanted.colour {
            self.draw_over(true);
            return;
        }
        let question = format!("{} wants a picture of your screen", who(&wanted));
        self.action.set_text(&question);
        self.what.set_text(&what(&wanted));
        self.refused.set_text(&capitalized(refused));
        self.refused.set_visible(!refused.is_empty());
        self.card
            .update_property(&[gtk::accessible::Property::Label(&question)]);
        // A layer window keeps the size of its largest content unless let shrink.
        self.card.set_default_size(1, 1);
        self.card.present();
    }

    /// Takes all of it off the screen. Nothing that ends with it, such as a drag, answers what is
    /// asked next.
    fn take_down(&self) {
        self.since.set(Instant::now());
        let veils = self.veils.take();
        let was_up = self.card.is_visible() || !veils.is_empty();
        self.card.set_visible(false);
        let veiled = !veils.is_empty();
        for veil in veils {
            veil.destroy();
        }
        if veiled {
            self.set_veils(Veils::Gone(Instant::now()));
        }
        if was_up && let Some(gone) = self.gone.borrow().as_ref() {
            gone();
        }
    }

    fn is_armed(&self) -> bool {
        self.since.get().elapsed() >= ARM
    }

    /// Answers the question shown, once it has been in view for a moment.
    fn give(self: &Rc<Self>, given: &'static str, area: Area) {
        if self.is_armed() {
            self.send(given, area);
        }
    }

    /// Sends the answer to the question shown.
    fn send(self: &Rc<Self>, given: &'static str, area: Area) {
        let Some(id) = self.shown.borrow().as_ref().map(|w| w.id) else {
            return;
        };
        self.is_answered(given);
        watch::give_picture(id, given, area, self.updates.clone());
    }

    /// The question shown got this answer.
    fn is_answered(self: &Rc<Self>, given: &str) {
        self.answered.set(true);
        let declined = given == "nothing";
        self.declined.set(declined);
        // Before the veils go: an answer that waits for that would come up, and be in the picture.
        let since = (!declined).then(Instant::now);
        TAKEN.set(since);
        // First: the picture is taken when none of this is on the screen.
        self.take_down();
        if !declined {
            let weak = Rc::downgrade(self);
            glib::timeout_add_local_once(TAKEN_WITHIN, move || {
                // A daemon that hangs says nothing. Another answer has its own time.
                if TAKEN.get() == since {
                    TAKEN.set(None);
                    if let Some(pictures) = weak.upgrade() {
                        pictures.tell_veiled();
                    }
                }
            });
        }
    }

    /// Puts a veil over each monitor, to draw an area on or to pick a `colour` through.
    fn draw_over(self: &Rc<Self>, colour: bool) {
        let Some(display) = gdk::Display::default() else {
            return;
        };
        for monitor in display.monitors().iter::<gdk::Monitor>().flatten() {
            let veil = self.veil(&monitor, colour);
            self.tells_when_up(&veil);
            self.veils.borrow_mut().push(veil.clone());
            veil.present();
        }
        if !self.veils.borrow().is_empty() {
            self.set_veils(Veils::Up);
        }
    }

    fn veil(self: &Rc<Self>, monitor: &gdk::Monitor, colour: bool) -> ApplicationWindow {
        let window = layer(&self.app, "skyarch: choose what to share");
        window.set_monitor(Some(monitor));
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        window.set_exclusive_zone(-1);
        // It takes every click, so Escape always leaves it.
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        window.set_cursor_from_name(Some("crosshair"));

        let drawn: Rc<Cell<Option<[f64; 4]>>> = Rc::default();
        let canvas = gtk::DrawingArea::new();
        canvas.set_hexpand(true);
        canvas.set_vexpand(true);
        if !colour {
            let drawn = drawn.clone();
            canvas.set_draw_func(move |canvas, cr, width, height| {
                let size = [f64::from(width), f64::from(height)];
                let _ = draw(cr, size, drawn.get(), &canvas.color());
            });
        }
        canvas.add_css_class("picture-area");
        // Read when it is needed: a change of the displays may go back while this is up.
        let origin = {
            let monitor = monitor.clone();
            move || [monitor.geometry().x(), monitor.geometry().y()]
        };
        if colour {
            let click = gtk::GestureClick::new();
            let weak = Rc::downgrade(self);
            click.connect_pressed(move |_, _, x, y| {
                if let Some(pictures) = weak.upgrade() {
                    let [left, top] = origin();
                    let [x, y] = [left + x.floor() as i32, top + y.floor() as i32];
                    pictures.give("point", [x, y, 1, 1]);
                }
            });
            canvas.add_controller(click);
        } else {
            canvas.add_controller(self.drawing(&canvas, &drawn, origin));
        }
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            if key != gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            if let Some(pictures) = weak.upgrade() {
                pictures.leave(colour);
            }
            glib::Propagation::Stop
        });
        window.add_controller(keys);

        let hint = gtk::Box::new(Orientation::Horizontal, 12);
        hint.add_css_class("approval-card");
        hint.set_halign(Align::Center);
        hint.set_valign(Align::Start);
        hint.set_cursor_from_name(Some("default"));
        let shown = self.shown.borrow();
        let who = shown.as_ref().map(who).unwrap_or_default();
        let (text, back) = if colour {
            (format!("Click a colour for {who}"), "Cancel")
        } else {
            (format!("Draw the area that {who} gets"), "Back")
        };
        let text = label(&text, &["action"]);
        text.set_wrap(false);
        hint.append(&text);
        let back = answer(None, back, Variant::Outline);
        let weak = Rc::downgrade(self);
        back.connect_clicked(move |_| {
            if let Some(pictures) = weak.upgrade() {
                pictures.leave(colour);
            }
        });
        hint.append(&back);

        let all = gtk::Overlay::new();
        all.set_child(Some(&canvas));
        all.add_overlay(&hint);
        window.set_child(Some(&all));
        window
    }

    /// Leaves the veil: an area's back to the card, a `colour`'s with a no, from the first moment.
    fn leave(self: &Rc<Self>, colour: bool) {
        if colour {
            self.send("nothing", [0; 4]);
        } else {
            self.ask("");
        }
    }

    /// Drawing an area on `canvas`, whose monitor is at `origin` in the layout: letting go shares it.
    fn drawing(
        self: &Rc<Self>,
        canvas: &gtk::DrawingArea,
        drawn: &Rc<Cell<Option<[f64; 4]>>>,
        origin: impl Fn() -> [i32; 2] + 'static,
    ) -> gtk::GestureDrag {
        let drag = gtk::GestureDrag::new();
        let (to, shown) = (canvas.clone(), drawn.clone());
        drag.connect_drag_update(move |drag, dx, dy| {
            let size = [f64::from(to.width()), f64::from(to.height())];
            shown.set(
                drag.start_point()
                    .map(|(x, y)| between([x, y], [dx, dy], size)),
            );
            to.queue_draw();
        });
        // One that is broken off ends too, right after, and has shared nothing.
        let (to, shown) = (canvas.clone(), drawn.clone());
        drag.connect_cancel(move |_, _| {
            shown.set(None);
            to.queue_draw();
        });
        let weak = Rc::downgrade(self);
        let (to, shown) = (canvas.clone(), drawn.clone());
        drag.connect_drag_end(move |_, _, _| {
            let Some(area) = shown.take() else { return };
            to.queue_draw();
            if let (Some(pictures), Some(area)) = (weak.upgrade(), whole(area, origin())) {
                pictures.give("area", area);
            }
        });
        drag
    }
}

/// A layer window over all others, named so that the daemon knows it.
fn layer(app: &Application, title: &str) -> ApplicationWindow {
    let window = ApplicationWindow::new(app);
    window.add_css_class("approval");
    window.set_title(Some(title));
    window.init_layer_shell();
    window.set_layer(Layer::Overlay);
    window.set_namespace(Some(NAMESPACE));
    window
}

/// Who wants it, in quotes as it is the application's word. One the portal doesn't know has no name.
fn who(wanted: &Wanted) -> String {
    if wanted.app.is_empty() {
        "An unknown application".to_owned()
    } else {
        format!("“{}”", wanted.app)
    }
}

/// What it gets, and how far its name goes.
fn what(wanted: &Wanted) -> String {
    let gets =
        "It gets one picture, taken when you answer, with your chats and skyarch's cards covered.";
    if wanted.app.is_empty() {
        gets.to_owned()
    } else {
        format!("The name is what the application says it is. {gets}")
    }
}

/// The area between `start` and `moved` from there, in a monitor of that `size`: left, top, width
/// and height.
fn between(start: [f64; 2], moved: [f64; 2], size: [f64; 2]) -> [f64; 4] {
    let along = |i: usize| {
        let end = (start[i] + moved[i]).clamp(0.0, size[i]);
        (start[i].min(end), (start[i] - end).abs())
    };
    let ((x, width), (y, height)) = (along(0), along(1));
    [x, y, width, height]
}

/// `area` of the monitor at `origin` in whole pixels of the layout; `None` for a click.
fn whole([x, y, width, height]: [f64; 4], origin: [i32; 2]) -> Option<Area> {
    if width < SMALLEST || height < SMALLEST {
        return None;
    }
    let (left, top) = (x.round() as i32, y.round() as i32);
    let (right, bottom) = ((x + width).round() as i32, (y + height).round() as i32);
    Some([
        origin[0] + left,
        origin[1] + top,
        right - left,
        bottom - top,
    ])
}

/// Dims the screen, of that `size`, but for the area `drawn`, which has an outline in `line`.
fn draw(
    cr: &cairo::Context,
    [width, height]: [f64; 2],
    drawn: Option<[f64; 4]>,
    line: &gdk::RGBA,
) -> Result<(), cairo::Error> {
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.35);
    cr.rectangle(0.0, 0.0, width, height);
    if let Some([x, y, w, h]) = drawn {
        cr.rectangle(x, y, w, h);
        cr.set_fill_rule(cairo::FillRule::EvenOdd);
        cr.fill()?;
        cr.set_source_color(line);
        cr.set_line_width(2.0);
        cr.rectangle(x - 1.0, y - 1.0, w + 2.0, h + 2.0);
        return cr.stroke();
    }
    cr.fill()
}

/// A button of the kit that leaves the focus where it is.
fn answer(icon: Option<&str>, text: &str, variant: Variant) -> gtk::Button {
    let button = match icon {
        Some(icon) => button_with_icon(icon, text, variant),
        None => button(text, variant),
    };
    speak(&button, text);
    button.set_focus_on_click(false);
    button
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// As if a picture was being taken, or no longer.
    pub fn taken(now: bool) {
        TAKEN.set(now.then(Instant::now));
    }

    #[test]
    fn an_area_is_drawn_in_any_direction_and_stays_on_its_monitor() {
        let size = [1920.0, 1080.0];
        assert_eq!(
            between([100.0, 200.0], [50.0, 60.0], size),
            [100.0, 200.0, 50.0, 60.0]
        );
        assert_eq!(
            between([100.0, 200.0], [-150.0, -60.0], size),
            [0.0, 140.0, 100.0, 60.0]
        );
        // On the monitor beside another.
        assert_eq!(
            whole([10.4, 20.0, 100.2, 50.0], [1920, 0]),
            Some([1930, 20, 101, 50])
        );
        assert_eq!(whole([10.0, 20.0, 1.0, 50.0], [0, 0]), None);
    }

    /// A press on a veil is known for one, also when it takes the veil down. Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn a_press_on_a_veil_is_no_press_elsewhere() {
        gtk::init().expect("a display");
        let app = Application::new(None::<&str>, gtk::gio::ApplicationFlags::NON_UNIQUE);
        app.register(gtk::gio::Cancellable::NONE).expect("an app");
        let (updates, _told) = async_channel::unbounded();
        let pictures = Pictures::new(&app, updates);
        let told = Rc::new(RefCell::new(Vec::new()));
        let heard = told.clone();
        pictures.connect_veiled(move || heard.borrow_mut().push(is_veiled()));
        assert!(!took_press());
        pictures.draw_over(true);
        assert!(is_veiled() && took_press());
        pictures.take_down();
        assert!(!is_veiled() && took_press(), "this press");
        assert_eq!(*told.borrow(), [true, false]);
        skyarch_ui::picture::wait(TOLD.as_millis() as u64 + 50);
        assert!(!took_press(), "a later one");
        // Nothing was up.
        pictures.take_down();
        assert_eq!(told.borrow().len(), 2);
    }

    /// The question and a veil come up anew when the screens change, but not once it is answered. Needs a
    /// display.
    #[test]
    #[ignore = "needs a display"]
    fn the_question_comes_up_anew_when_the_screens_change() {
        gtk::init().expect("a display");
        let app = Application::new(None::<&str>, gtk::gio::ApplicationFlags::NON_UNIQUE);
        app.register(gtk::gio::Cancellable::NONE).expect("an app");
        let (updates, _told) = async_channel::unbounded();
        let pictures = Pictures::new(&app, updates);
        pictures.screens_changed();
        assert!(!pictures.card.is_visible(), "nothing is asked");
        let wanted = |number, colour| Wanted {
            id: crate::runs::nth(number),
            colour,
            app: String::new(),
        };
        let maps = Rc::new(Cell::new(0));
        let count = maps.clone();
        pictures
            .card
            .connect_map(move |_| count.set(count.get() + 1));
        pictures.show(vec![wanted(1, false)]);
        pictures.screens_changed();
        assert!(pictures.card.is_visible() && maps.get() == 2);

        pictures.show(vec![wanted(2, true)]);
        let veil = pictures.veils.borrow()[0].clone();
        pictures.screens_changed();
        assert!(is_veiled() && pictures.veils.borrow()[0] != veil);

        // As `send` does, which would tell the daemon.
        pictures.is_answered("point");
        pictures.screens_changed();
        assert!(!is_veiled() && !pictures.card.is_visible());
        // It isn't taken for an answer to the next.
        pictures.show(vec![wanted(3, false)]);
        assert!(pictures.card.is_visible());
        pictures.take_down();
    }

    /// Nothing comes up by itself from the answer until the picture is taken. Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn a_picture_is_being_taken_until_the_daemon_is_done() {
        gtk::init().expect("a display");
        let app = Application::new(None::<&str>, gtk::gio::ApplicationFlags::NON_UNIQUE);
        app.register(gtk::gio::Cancellable::NONE).expect("an app");
        let (updates, _told) = async_channel::unbounded();
        let pictures = Pictures::new(&app, updates);
        let told = Rc::new(RefCell::new(Vec::new()));
        let heard = told.clone();
        pictures.connect_veiled(move || heard.borrow_mut().push((is_veiled(), is_taken())));
        let id = crate::runs::nth;
        let wanted = |number| Wanted {
            id: id(number),
            colour: true,
            app: String::new(),
        };
        pictures.show(vec![wanted(1)]);
        pictures.is_answered("point");
        // Still listed, or the password is asked for and gone again: it isn't asked anew.
        pictures.show(vec![wanted(1)]);
        pictures.password_changed();
        assert!(pictures.is_up() && !is_veiled());
        assert_eq!(*told.borrow(), [(true, false), (false, true)]);
        // Taken; and the same where the daemon went.
        pictures.show(Vec::new());
        assert!(!pictures.is_up());
        assert_eq!(told.take().last(), Some(&(false, false)));

        // Another waits: its veil is there before anything else can be.
        pictures.show(vec![wanted(2), wanted(3)]);
        pictures.is_answered("point");
        told.take();
        pictures.show(vec![wanted(3)]);
        assert!(!is_taken() && told.take().iter().all(|(veiled, _)| *veiled));

        // Not taken: asked again. And after a no there is nothing to wait for.
        pictures.is_answered("point");
        pictures.not_given(id(3), "it hung");
        assert!(!is_taken() && is_veiled());
        pictures.is_answered("nothing");
        assert!(!pictures.is_up());
    }
}
