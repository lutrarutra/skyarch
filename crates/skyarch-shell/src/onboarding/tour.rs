//! The tour of the shortcuts: a window along the screen's edge that shows one at a time, and two windows on a free workspace
//! to practise on. What counts as done, and what is said, is `skyarch_setup::tour`'s to say.
//!
//! The keys do what they always do: nothing here catches them. Hyprland tells besides that they were pressed, by a
//! person's hand (`skyarch_tour` in config/hypr/skyarch.lua), and what came of it is seen in Hyprland's windows.
//!
//! The tour's window is on every workspace and has room of its own, opposite the bar, so it covers neither the windows nor
//! what the shortcuts open. It has the keyboard only while there is nothing to press: once a shortcut is done, or
//! after Tab in a practice window.
//!
//! In the end the windows to practise on go, and the person is back where they were; Hyprland remembers where, should the shell
//! end in the middle.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{Align, Application, ApplicationWindow, Label, Orientation, gdk, gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use skyarch_hypr::{Instance, Window, lua_string};
use skyarch_settings::choose::{Following, Keeper};
use skyarch_setup::tour::{
    AFTER, AGENT, END, Place, Practice, Scene, Stage, Surface, Tour as Steps, Trick, WINDOWS,
};
use skyarch_system::keys::{Family, Keys};
use skyarch_ui::{self as ui, Size, Toasts, Tone, Variant};

use crate::{apart, password, question, shortcuts, tasks};

const NAMESPACE: &str = "skyarch-tour";
/// At the usual text size.
const WIDTH: i32 = 860;
/// What it keeps from the sides of the screen, and the most of its height that it takes.
const BESIDE: i32 = 8;
const MOST: f64 = 0.5;
/// How often the desktop is looked at, and how long it has to do what was asked before that is asked again.
const EVERY: Duration = Duration::from_millis(150);
const SETTLES: Duration = Duration::from_millis(500);
/// The keys were pressed that long ago and nothing came of it.
const LATE: Duration = Duration::from_millis(1500);
/// Something else asked for the keyboard, and comes up within that.
const COMES: Duration = Duration::from_millis(700);
/// The practice windows are gone within that.
const GONE: Duration = Duration::from_millis(200);
const TITLE: &str = "Practice window ";

/// What the tour needs to know of the rest of the shell.
pub struct Desk {
    /// Which of what its shortcuts open is open.
    pub open: Box<dyn Fn() -> Option<Surface>>,
    /// Closes that.
    pub clear: Box<dyn Fn()>,
    pub monitor: Box<dyn Fn() -> Option<gdk::Monitor>>,
    /// Whether the bar is at the bottom.
    pub bar_below: Box<dyn Fn() -> bool>,
}

/// The desktop as Hyprland has it.
struct Seen {
    here: i64,
    windows: Vec<Window>,
}

impl Seen {
    fn now() -> Option<Seen> {
        let hyprland = Instance::find().ok()?;
        let monitors = hyprland.monitors().ok()?;
        Some(Seen {
            here: monitors.iter().find(|m| m.focused)?.active_workspace.id,
            windows: hyprland.windows().ok()?,
        })
    }

    /// The windows to practise on, in their order.
    fn practice(&self) -> Vec<(usize, &Window)> {
        let pid = i64::from(std::process::id());
        let mut ours: Vec<(usize, &Window)> = self
            .windows
            .iter()
            .filter(|w| w.pid == pid && w.mapped)
            .filter_map(|w| Some((w.title.strip_prefix(TITLE)?.parse().ok()?, w)))
            .collect();
        ours.sort_by_key(|(number, _)| *number);
        ours
    }

    fn scene(&self, open: Option<Surface>) -> Scene {
        let practice = |(_, window): (usize, &Window)| Practice {
            address: window.address.0,
            place: if window.workspace.is_closing() {
                Place::Closed
            } else if window.workspace.hidden_from().is_some() {
                Place::Hidden
            } else {
                Place::On(window.workspace.id)
            },
            filled: window.fullscreen > 0,
            floating: window.floating,
            at: window.at,
        };
        Scene {
            here: self.here,
            windows: self.practice().into_iter().map(practice).collect(),
            open,
        }
    }
}

pub struct Tour {
    app: Application,
    desk: Desk,
    window: ApplicationWindow,
    width: i32,
    most: i32,
    /// As high as it was so far: the practice windows don't change with each line.
    height: Cell<i32>,
    scroller: gtk::ScrolledWindow,
    body: gtk::Box,
    number: Label,
    title: Label,
    about: Label,
    keys: gtk::Box,
    says: gtk::Box,
    /// What is said now.
    said: RefCell<(String, Tone)>,
    change: gtk::Button,
    default: gtk::Button,
    settings: gtk::Button,
    end: gtk::Button,
    back: gtk::Button,
    next: gtk::Button,
    steps: RefCell<Steps>,
    /// A workspace to try to go to.
    other: Option<i64>,
    practice: RefCell<Vec<(usize, ApplicationWindow)>>,
    /// Those that can hold the dialog for other keys.
    here: RefCell<Vec<usize>>,
    keeper: Rc<Keeper>,
    _following: Following,
    /// The dialog for other keys was open.
    chose: Cell<bool>,
    /// When the windows were last put in their places.
    put: Cell<Option<Instant>>,
    pressed: Cell<Option<Instant>>,
    has_keyboard: Cell<bool>,
    /// The person pressed Tab in a practice window.
    wanted: Cell<bool>,
    gave: Cell<Option<Instant>>,
    over: Cell<bool>,
    ended: Box<dyn Fn(bool)>,
}

impl Tour {
    /// Begins it on a free workspace. `ended` is told whether the person came to its end. None without a workspace or Hyprland.
    pub fn begin(
        app: &Application,
        desk: Desk,
        ended: impl Fn(bool) + 'static,
    ) -> Option<Rc<Tour>> {
        let home = apart::next()?;
        let other = apart::next_beside(&[home]);
        remember(home)?;
        let tour = Tour::new(app, desk, home, other, Box::new(ended));
        for number in 1..=WINDOWS {
            tour.add_window(number);
        }
        tour.show();
        tour.window.present();
        let weak = Rc::downgrade(&tour);
        glib::spawn_future_local(async move {
            loop {
                glib::timeout_future(EVERY).await;
                if weak.upgrade().is_none_or(|tour| tour.over.get()) {
                    return;
                }
                let seen = gio::spawn_blocking(Seen::now).await.ok().flatten();
                let Some(tour) = weak.upgrade().filter(|tour| !tour.over.get()) else {
                    return;
                };
                if let Some(seen) = seen {
                    tour.look(&seen);
                }
            }
        });
        Some(tour)
    }

    fn new(
        app: &Application,
        desk: Desk,
        home: i64,
        other: Option<i64>,
        ended: Box<dyn Fn(bool)>,
    ) -> Rc<Tour> {
        let window = ApplicationWindow::new(app);
        window.set_title(Some("Tour of the shortcuts"));
        window.add_css_class("tour");
        window.init_layer_shell();
        window.set_namespace(Some(NAMESPACE));
        window.set_layer(Layer::Top);
        window.set_keyboard_mode(KeyboardMode::None);
        let edge = if (desk.bar_below)() {
            Edge::Top
        } else {
            Edge::Bottom
        };
        window.set_anchor(edge, true);
        window.set_margin(edge, BESIDE);
        window.auto_exclusive_zone_enable();
        let monitor = (desk.monitor)();
        window.set_monitor(monitor.as_ref());
        let (wide, high) = monitor.map_or((WIDTH, 800), |monitor| {
            (monitor.geometry().width(), monitor.geometry().height())
        });
        let width = (f64::from(WIDTH) * ui::text_scale().max(1.0)) as i32;
        let width = width.min(wide - 2 * BESIDE);
        let most = (f64::from(high) * MOST) as i32;

        let number = ui::muted("");
        let title = ui::page_title("");
        let about = ui::muted("");
        let texts = gtk::Box::new(Orientation::Vertical, 4);
        for text in [&number, &title, &about] {
            texts.append(text);
        }
        let keys = gtk::Box::new(Orientation::Vertical, 4);
        keys.set_valign(Align::Center);
        let says = gtk::Box::new(Orientation::Vertical, 0);
        let body = gtk::Box::new(Orientation::Vertical, 10);
        body.append(&ui::fold(&texts, &keys));
        body.append(&says);
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&body)
            .build();

        let change = ui::button("Change", Variant::Outline);
        let default = ui::button("Default", Variant::Ghost);
        let settings = ui::button("Open Settings", Variant::Outline);
        let end = ui::button("End the tour", Variant::Ghost);
        let back = ui::button_with_icon("lucide-arrow-left-symbolic", "Back", Variant::Outline);
        let next = ui::button("Skip", Variant::Outline);
        let left = gtk::Box::new(Orientation::Horizontal, 8);
        for button in [&change, &default, &settings] {
            left.append(button);
        }
        let right = ui::actions();
        for button in [&end, &back, &next] {
            right.append(button);
        }
        let card = gtk::Box::new(Orientation::Vertical, 12);
        card.add_css_class("tour-card");
        card.append(&scroller);
        card.append(&ui::fold(&left, &right));
        let toasts = Toasts::new(&card);
        window.set_child(Some(toasts.root()));
        window.set_default_size(width, 1);

        let keeper = Keeper::new(&toasts);
        let tour = Rc::new_cyclic(|this: &std::rc::Weak<Tour>| {
            let told = this.clone();
            let following = keeper.follow(move |_| {
                if let Some(tour) = told.upgrade() {
                    tour.show();
                }
            });
            Tour {
                app: app.clone(),
                desk,
                window,
                width,
                most,
                height: Cell::default(),
                scroller,
                body,
                number,
                title,
                about,
                keys,
                says,
                said: RefCell::default(),
                change,
                default,
                settings,
                end,
                back,
                next,
                steps: RefCell::new(Steps::new(home)),
                other,
                practice: RefCell::default(),
                here: RefCell::default(),
                keeper,
                _following: following,
                chose: Cell::default(),
                put: Cell::default(),
                pressed: Cell::default(),
                has_keyboard: Cell::default(),
                wanted: Cell::default(),
                gave: Cell::default(),
                over: Cell::default(),
                ended,
            }
        });
        tour.connect();
        tour
    }

    fn connect(self: &Rc<Self>) {
        let on = |button: &gtk::Button, act: fn(&Rc<Tour>)| {
            let this = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    act(&this);
                }
            });
        };
        on(&self.next, Tour::advance);
        on(&self.back, |tour| {
            tour.steps.borrow_mut().back();
            tour.moved();
        });
        on(&self.end, |tour| tour.finish(false, false));
        on(&self.settings, |tour| tour.finish(true, true));
        on(&self.change, |tour| {
            let shown = tour.trick().and_then(|trick| shown(trick, None));
            tour.ask(|keeper, window, trick| {
                keeper.choose(window, trick.shortcut(), shown.map(|(at, ..)| at));
            });
        });
        on(&self.default, |tour| {
            tour.ask(|keeper, window, trick| keeper.ask_to_reset(window, trick.shortcut()));
        });
        // The keys as they are, whoever changed them.
        let this = Rc::downgrade(self);
        shortcuts::follow(&self.keys, move |_| {
            if let Some(this) = this.upgrade() {
                this.show();
            }
        });
        let keys = gtk::EventControllerKey::new();
        let this = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape
                && let Some(this) = this.upgrade()
                && this.wanted.replace(false)
            {
                // Back to the window to practise on.
                this.set_keyboard(false);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.window.add_controller(keys);
    }

    fn trick(&self) -> Option<Trick> {
        self.steps.borrow().trick()
    }

    /// Opens a window to practise on. The application is the shell, so no agent reaches it.
    fn add_window(self: &Rc<Self>, number: usize) {
        let window = ApplicationWindow::new(&self.app);
        window.set_title(Some(&format!("{TITLE}{number}")));
        window.add_css_class("practice");
        let words = gtk::Box::new(Orientation::Vertical, 6);
        words.set_valign(Align::Center);
        words.set_halign(Align::Center);
        let name = ui::page_title(&format!("{TITLE}{number}"));
        let about = ui::muted("It is empty, so nothing in it can get lost.");
        let tab = ui::detail("Tab leads to the tour's buttons.");
        for text in [&name, &about, &tab] {
            text.set_justify(gtk::Justification::Center);
            text.set_xalign(0.5);
            words.append(text);
        }
        window.set_child(Some(&ui::scrolled(&words)));
        window.set_default_size(420, 320);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let this = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            if matches!(key, gdk::Key::Tab | gdk::Key::ISO_Left_Tab)
                && let Some(this) = this.upgrade()
            {
                this.wanted.set(true);
                this.set_keyboard(true);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        let this = Rc::downgrade(self);
        window.connect_close_request(move |_| {
            if let Some(this) = this.upgrade() {
                this.practice.borrow_mut().retain(|(one, _)| *one != number);
            }
            glib::Propagation::Proceed
        });
        window.present();
        self.practice.borrow_mut().push((number, window));
    }

    // What the person does.

    /// Hyprland says that they pressed the keys of the shortcut with this name.
    pub fn pressed(self: &Rc<Self>, shortcut: &str) {
        let before = self.steps.borrow().stage();
        self.steps.borrow_mut().pressed(shortcut);
        if self.steps.borrow().is_waited_for() {
            self.pressed.set(Some(Instant::now()));
        }
        if self.steps.borrow().stage() != before {
            self.show();
        }
    }

    /// Hyprland read its configuration again, and knows nothing of the tour any more.
    pub fn listen_again(self: &Rc<Self>) {
        self.steps.borrow_mut().again();
        self.show();
    }

    fn advance(self: &Rc<Self>) {
        if self.trick().is_none() {
            return self.finish(true, false);
        }
        self.steps.borrow_mut().advance();
        self.moved();
    }

    /// Another shortcut is shown.
    fn moved(self: &Rc<Self>) {
        listen(None);
        (self.desk.clear)();
        self.put.set(None);
        self.wanted.set(false);
        self.show();
        self.set_keyboard(self.trick().is_none());
    }

    /// Does something about the keys of this shortcut, over a window that is seen.
    fn ask(self: &Rc<Self>, does: impl FnOnce(&Rc<Keeper>, &gtk::Window, Trick)) {
        let here = self.here.borrow().first().copied();
        let practice = self.practice.borrow();
        let window = practice.iter().find(|(number, _)| Some(*number) == here);
        if let (Some((_, window)), Some(trick)) = (window, self.trick()) {
            self.set_keyboard(false);
            self.gave.set(Some(Instant::now()));
            does(&self.keeper, window.upcast_ref(), trick);
        }
    }

    // What the desktop does.

    fn look(self: &Rc<Self>, seen: &Seen) {
        let practice = seen.practice();
        let here = practice
            .iter()
            .filter(|(_, w)| w.workspace.id == seen.here && !w.workspace.is_away())
            .map(|(number, _)| *number)
            .collect();
        if self.here.replace(here).is_empty() != self.here.borrow().is_empty() {
            self.show_buttons();
        }
        if self.keeper.is_choosing() {
            // The keys that were pressed for it aren't the ones asked for.
            if !self.chose.replace(true) {
                listen(None);
                // Where there is little room the dialog is over it.
                self.window.set_layer(Layer::Bottom);
                self.say("Press the keys that you want instead.", Tone::Accent);
            }
            return;
        }
        if self.chose.take() {
            self.window.set_layer(Layer::Top);
            self.steps.borrow_mut().again();
            self.show();
        }
        let scene = seen.scene((self.desk.open)());
        let stage = self.steps.borrow().stage();
        if let Some(trick) = self.trick() {
            if stage == Stage::Preparing {
                let begins = self.steps.borrow().can_begin(&scene);
                if begins {
                    self.asks(trick, scene, seen);
                } else {
                    self.prepare(trick, &scene, &practice);
                }
            } else {
                if self.steps.borrow_mut().show(scene) {
                    self.show();
                }
                if self.steps.borrow().is_waited_for()
                    && self.pressed.get().is_some_and(|at| at.elapsed() > LATE)
                {
                    self.say(trick.hint(), Tone::Warning);
                }
            }
        }
        self.share_keyboard();
    }

    fn asks(self: &Rc<Self>, trick: Trick, scene: Scene, seen: &Seen) {
        listen(Some(trick.shortcut()));
        // One of them has the focus, so the keys are for it.
        let practice = seen.practice();
        let there = |w: &&Window| !w.workspace.is_away() && w.workspace.id == seen.here;
        let mut there = practice.iter().map(|(_, w)| *w).filter(there);
        if !there.clone().any(|w| w.has_focus())
            && let Some(window) = there.next()
        {
            tasks::focus(window);
        }
        self.pressed.set(None);
        self.wanted.set(false);
        self.steps.borrow_mut().begin(scene);
        self.show();
    }

    /// Puts everything where the shortcut begins.
    fn prepare(self: &Rc<Self>, trick: Trick, scene: &Scene, practice: &[(usize, &Window)]) {
        if self.put.get().is_some_and(|at| at.elapsed() < SETTLES) {
            return;
        }
        self.put.set(Some(Instant::now()));
        let Ok(hyprland) = Instance::find() else {
            return;
        };
        if scene.open.is_some() {
            (self.desk.clear)();
        }
        let home = self.steps.borrow().home();
        if scene.here != home && trick != Trick::Map {
            tasks::go_to(&home.to_string());
        }
        for number in 1..=WINDOWS {
            if !self.practice.borrow().iter().any(|(one, _)| *one == number) {
                self.add_window(number);
            }
        }
        let mut ready = practice.len() == WINDOWS;
        for ((number, window), now) in practice.iter().zip(&scene.windows) {
            let done = match now.place {
                // A new one is simpler than to bring this back, and leaves alone what the person closed.
                Place::Closed => {
                    let closed = self.take_window(*number);
                    closed.iter().for_each(ApplicationWindow::destroy);
                    Ok(())
                }
                _ if now.filled => hyprland.maximize(window.address, false),
                _ if now.floating => hyprland.float(window.address, false),
                Place::On(there) if there == home => continue,
                Place::On(_) if trick == Trick::Map => continue,
                Place::On(_) | Place::Hidden => hyprland.move_to(window.address, home),
            };
            ready = false;
            if let Err(e) = done {
                eprintln!("skyarch-shell: a window of the tour: {e}");
            }
        }
        // There is one to bring back only once it was closed.
        if ready
            && trick == Trick::Reopen
            && scene.here == home
            && let Some((_, window)) = practice.last()
            && let Err(e) = hyprland.eval(&format!(
                "skyarch_close({})",
                lua_string(&window.address.to_string())
            ))
        {
            eprintln!("skyarch-shell: closing a window of the tour: {e}");
        }
    }

    fn take_window(&self, number: usize) -> Option<ApplicationWindow> {
        let mut practice = self.practice.borrow_mut();
        let at = practice.iter().position(|(one, _)| *one == number)?;
        Some(practice.remove(at).1)
    }

    // The keyboard.

    /// Something else of the shell's that has the keyboard for itself is about to come up.
    pub fn let_go(&self) {
        self.gave.set(Some(Instant::now()));
        self.set_keyboard(false);
    }

    fn share_keyboard(&self) {
        let steps = self.steps.borrow();
        let idle = match steps.stage() {
            _ if steps.trick().is_none() => true,
            Stage::Done => true,
            // No keys lead back from a hidden window, and an empty workspace has none to type in.
            Stage::Back => matches!(steps.trick(), Some(Trick::Hide | Trick::Workspace)),
            Stage::Preparing | Stage::Asked => false,
        };
        let elsewhere = (self.desk.open)().is_some()
            || password::is_up()
            || question::has_keyboard()
            || self.gave.get().is_some_and(|at| at.elapsed() < COMES);
        drop(steps);
        let has = (idle || self.wanted.get()) && !elsewhere;
        // What closed as it was given may have taken it along to a window: asked for again, it comes.
        let lost = has && self.has_keyboard.get() && !self.window.is_active();
        self.set_keyboard(has && !lost);
    }

    fn set_keyboard(&self, has: bool) {
        if self.has_keyboard.replace(has) == has {
            return;
        }
        self.window.set_keyboard_mode(if has {
            KeyboardMode::Exclusive
        } else {
            KeyboardMode::None
        });
        if has {
            self.window.set_focus_visible(true);
            self.next.grab_focus();
        }
    }

    // What is shown.

    fn show(&self) {
        let steps = self.steps.borrow();
        ui::clear(&self.keys);
        let Some(trick) = steps.trick() else {
            let count = steps.count();
            drop(steps);
            self.number.set_text(&match count {
                0 => String::new(),
                count => format!("You tried {count} of {}.", Trick::ALL.len()),
            });
            self.number.set_visible(count > 0);
            self.title.set_text(END);
            self.about.set_text(&format!("{AFTER} {AGENT}"));
            self.say("", Tone::Plain);
            self.show_buttons();
            return self.fit();
        };
        let stage = steps.stage();
        self.number.set_visible(true);
        self.number
            .set_text(&format!("{} of {}", steps.number(), Trick::ALL.len()));
        self.title.set_text(trick.title());
        self.about.set_text(trick.about());
        let other = self.other.filter(|_| !matches!(trick, Trick::Map));
        let keys = shown(trick, other);
        if let Some((at, caps, _)) = &keys {
            let caps: Vec<&str> = caps.iter().map(String::as_str).collect();
            let line = super::frame::keys(&caps);
            line.add_css_class("large");
            self.keys.append(&line);
            let all = shortcuts::all(trick.shortcut());
            let more = all.iter().enumerate().filter(|(one, _)| one != at);
            let more: Vec<String> = more.map(|(_, keys)| keys.words()).collect();
            if !more.is_empty() {
                self.keys
                    .append(&ui::detail(&format!("or {}", more.join(", "))));
            }
        }
        let (words, tone) = match (stage, &keys) {
            (Stage::Asked | Stage::Preparing, None) => (
                "It has no keys now. Choose some with Change, or skip it.".to_owned(),
                Tone::Warning,
            ),
            (Stage::Preparing, _) => ("One moment…".to_owned(), Tone::Plain),
            (Stage::Asked, Some((.., taps))) => (trick.ask(*taps).to_owned(), Tone::Accent),
            (Stage::Back | Stage::Done, _) => {
                let home = steps.home();
                let back = shown(Trick::Workspace, Some(home)).filter(|_| (1..=10).contains(&home));
                let back = back.map(|(_, caps, _)| caps.join(" "));
                (steps.praise(back.as_deref()), Tone::Good)
            }
        };
        drop(steps);
        self.say(&words, tone);
        self.show_buttons();
        self.fit();
    }

    fn say(&self, words: &str, tone: Tone) {
        let now = (words.to_owned(), tone);
        if *self.said.borrow() == now {
            return;
        }
        self.said.replace(now);
        ui::clear(&self.says);
        if words.is_empty() {
            return;
        }
        self.says.append(&ui::notice(words, tone));
        self.says
            .announce(words, gtk::AccessibleAnnouncementPriority::Medium);
        self.fit();
    }

    fn show_buttons(&self) {
        let steps = self.steps.borrow();
        let trick = steps.trick();
        let did = matches!(steps.stage(), Stage::Back | Stage::Done);
        let now = self.keeper.now();
        let known = trick.and_then(|trick| now.find(trick.shortcut()));
        let over = !self.here.borrow().is_empty();
        self.change.set_visible(trick.is_some());
        self.change.set_sensitive(known.is_some() && over);
        self.default
            .set_visible(known.is_some_and(|one| one.is_changed()));
        self.default.set_sensitive(over);
        if let Some(trick) = trick {
            ui::speak(&self.change, &format!("Change the keys: {}", trick.title()));
            ui::speak(
                &self.default,
                &format!("Its first keys again: {}", trick.title()),
            );
        }
        self.settings.set_visible(trick.is_none());
        self.end.set_visible(trick.is_some());
        self.back.set_visible(steps.can_go_back());
        let (words, variant) = match trick {
            None => ("Done", Variant::Solid),
            Some(_) if did => ("Next", Variant::Solid),
            Some(_) => ("Skip", Variant::Outline),
        };
        self.next.set_label(words);
        ui::dress(&self.next, variant, Size::Medium);
    }

    /// As high as what it says, up to a part of the screen; then that scrolls.
    fn fit(&self) {
        // Its padding, and the card's (theme.css).
        const SIDES: i32 = 2 * 18;
        let (_, high, ..) = self.body.measure(Orientation::Vertical, self.width - SIDES);
        let height = high.min(self.most).max(self.height.get());
        self.height.set(height);
        self.scroller.set_size_request(-1, height);
    }

    // The end.

    /// Ends it, and puts everything back; then opens the settings, where that is wanted.
    fn finish(self: &Rc<Self>, toured: bool, to_settings: bool) {
        if self.over.replace(true) {
            return;
        }
        // Before the person's own windows are seen again, so that these don't change their size for it.
        self.window.set_visible(false);
        for (_, window) in self.practice.take() {
            window.destroy();
        }
        listen(None);
        // Once those are gone: whatever window goes has Hyprland look for another one for the keyboard.
        let this = self.clone();
        glib::timeout_add_local_once(GONE, move || {
            eval("skyarch_tour_ends()");
            this.window.destroy();
            (this.ended)(toured);
            if to_settings {
                tasks::open_settings("shortcuts");
            }
        });
    }
}

/// The keys to show for it, in which place they are among its keys, and whether they are one key tapped. Of a row of digits that is
/// `digit`, where that has a key.
fn shown(trick: Trick, digit: Option<i64>) -> Option<(usize, Vec<String>, bool)> {
    let all = shortcuts::all(trick.shortcut());
    let tap = all.iter().position(Keys::is_tap);
    let at = tap.filter(|_| trick == Trick::Apps).unwrap_or(0);
    let keys = all.get(at)?;
    let mut caps = keys.caps();
    if keys.family() == Some(Family::Digits)
        && let (Some(digit), Some(last)) = (digit.filter(|d| (1..=10).contains(d)), caps.last_mut())
    {
        *last = (digit % 10).to_string();
    }
    Some((at, caps, keys.is_tap()))
}

/// Has Hyprland tell of the keys of `shortcut`, and of no other.
fn listen(shortcut: Option<&str>) {
    let name = shortcut.map_or("nil".to_owned(), lua_string);
    eval(&format!("skyarch_tour({name})"));
}

/// Goes to the tour's workspace, and has Hyprland remember where the person was.
fn remember(home: i64) -> Option<()> {
    let hyprland = Instance::find().ok()?;
    let monitors = hyprland.monitors().ok()?;
    let from = lua_string(&monitors.iter().find(|m| m.focused)?.active_workspace.name);
    let windows = hyprland.windows().ok()?;
    let front = windows.iter().find(|w| w.has_focus());
    let front = front.map_or("nil".into(), |w| lua_string(&w.address.to_string()));
    if let Err(e) = hyprland.eval(&format!("skyarch_tour_from({from}, {front})")) {
        eprintln!("skyarch-shell: the tour of the shortcuts: {e}");
        return None;
    }
    tasks::go_to(&home.to_string());
    Some(())
}

/// Brings the person back from a tour in which the shell ended.
pub fn recover() {
    if let Ok(hyprland) = Instance::find() {
        // An error where Hyprland runs without skyarch's configuration, and nothing then.
        let _ = hyprland.eval("if skyarch_tour_ends then skyarch_tour_ends() end");
    }
}

fn eval(code: &str) {
    if let Ok(hyprland) = Instance::find()
        && let Err(e) = hyprland.eval(code)
    {
        eprintln!("skyarch-shell: the tour of the shortcuts: {e}");
    }
}
