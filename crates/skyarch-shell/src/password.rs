//! The window that asks for the person's password when a program wants something only an
//! administrator may do: the shell is polkit's agent for the session (`skyarch_polkit`).
//!
//! A card in the middle of the screen, over everything, with the keyboard for itself. It says what
//! is asked, in the words of the program that owns the action, and which program asks. What is
//! typed goes from the field to polkit's helper and nowhere else: not to the daemon, on a bus or
//! into a log. The field gives AT-SPI bullets only, Hyprland leaves the window out of pictures
//! (config/hypr/skyarch.lua), the daemon covers it in its own besides, and holds the agent's keys
//! back while it is up.
//!
//! The person may be typing something else when it comes up, or their password when the program
//! gives up, or again while the first try is still being checked. So it takes no key until the
//! keyboard was quiet for a moment ([`ARM`]), at first and after each try, and the field says so
//! ([`WAIT`]). One that is no longer needed stays until the typing ends ([`QUIET`]), and with a
//! password begun until the person closes it: the rest must not land in the window behind it. And
//! while it is up the shell opens nothing that takes the keyboard
//! ([`is_up`]), or that rest could land in the Apps menu's search or a chat, and in its history.
//! Hyprland gives no window the keyboard while a layer has it for itself, but another such layer and a
//! menu get it when they open.
//!
//! An approval waits behind it, and can be answered. A yes to one that this lies over doesn't count
//! ([`Password::covers`]): what is typed here can't be taken away for it. As this gets another
//! height, or goes, more of the approval can be read, and it takes no yes for a moment again.
//!
//! On a locked screen nobody sees it, and what is typed there is for the lock screen: it goes, with
//! what was in its field, and asks anew once the screen is unlocked ([`waits`]). It asks anew too when a
//! screen goes, which takes it along ([`Password::screen_gone`]).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{Align, Application, ApplicationWindow, Label, Orientation, glib};
use gtk4_layer_shell::{KeyboardMode, Layer, LayerShell};
use skyarch_hypr::Instance;
use skyarch_polkit::{Desk, End, Person, Places, Secret, Step, agent};
use skyarch_ui::icon;
use skyarch_wayland::Lock;

use crate::approval::{ARM, Detail, capitalized, label};
use crate::conversation::free_area;
use crate::cover::{self, Look, Over};
use crate::fits::OnScreen;
use crate::watch::Fact;

/// The card's width, in layout pixels.
const WIDTH: i32 = 420;
/// The tallest what is known of the program is shown without scrolling.
const DETAIL_HEIGHT: i32 = 220;
/// How long no key was pressed when the person has stopped typing.
const QUIET: Duration = Duration::from_millis(1500);
/// How often that is looked at.
const LOOK: Duration = Duration::from_millis(100);
/// How long to wait before the compositor is asked again about the lock screen.
const ASK_AGAIN: Duration = Duration::from_secs(1);
/// The same after it couldn't be followed.
const RETRY: Duration = Duration::from_secs(5);
/// What the field says while no key counts yet.
const WAIT: &str = "One moment…";

/// The shell's layers that never have the keyboard and stay as they are: the approval's card can be
/// answered meanwhile, and clicks go through the others anyway.
const LEFT: [&str; 5] = [
    "skyarch-approval",
    skyarch_hypr::PASS_THROUGH,
    skyarch_hypr::SIGN,
    skyarch_hypr::LEVEL,
    skyarch_hypr::AGENT_POINTER,
];

type Watcher = Box<dyn Fn(bool)>;
type Locks = Box<dyn Fn()>;
type Uncovered = Rc<RefCell<Option<Box<dyn Fn()>>>>;

thread_local! {
    static UP: Cell<bool> = const { Cell::new(false) };
}

/// Whether the password is being asked for: nothing of the shell's may take the keyboard, whoever
/// opens it.
pub fn is_up() -> bool {
    UP.get()
}

/// Whether what is in `window` takes the pointer: without it no menu of its opens. It looks the
/// same, and clicks on it don't reach what is behind.
fn take_pointer(window: &gtk::Window, takes: bool) {
    let left = |name: glib::GString| LEFT.contains(&name.as_str());
    if !(window.is_layer_window() && window.namespace().is_some_and(left)) {
        window.set_can_target(takes);
    }
}

/// Closes the menus open in `widget`: each has the keyboard for itself.
fn close_menus(widget: &gtk::Widget) {
    let mut child = widget.first_child();
    while let Some(inside) = child {
        if let Some(menu) = inside.downcast_ref::<gtk::Popover>() {
            menu.popdown();
        }
        close_menus(&inside);
        child = inside.next_sibling();
    }
}

pub struct Password {
    window: ApplicationWindow,
    /// Has the card no higher than the screen.
    layout: OnScreen,
    /// What is drawn of the window.
    card: gtk::Box,
    title: Label,
    message: Label,
    detail: Detail,
    /// What the field is for.
    asks: Label,
    /// The field for what mustn't be shown, a new one for each request, and the one for what may: one
    /// of them is there.
    place: gtk::Box,
    hidden: RefCell<gtk::PasswordEntry>,
    open: gtk::Entry,
    notes: gtk::Box,
    more: Label,
    go_on: gtk::Button,
    cancel: Label,
    desk: RefCell<Desk>,
    /// The request shown, and since when.
    shown: Cell<Option<u64>>,
    since: Cell<Instant>,
    /// When the last key was pressed in the window.
    key: Cell<Instant>,
    /// The keys count: the keyboard was quiet since the request came up.
    armed: Cell<bool>,
    /// The person has something to type.
    typing: Cell<bool>,
    /// The compositor told that the lock screen is there.
    locked: Cell<bool>,
    /// Told when it is ([`Password::connect_locked`]).
    locks: RefCell<Option<Locks>>,
    watcher: RefCell<Option<Watcher>>,
    uncovered: Uncovered,
}

impl Password {
    /// The shell is the session's agent from now on.
    pub fn start(app: &Application) -> Rc<Password> {
        let (tell, told) = async_channel::unbounded();
        let desk = Desk::new(Places::default(), move |said| {
            let _ = tell.try_send(said);
        });
        let password = Password::new(app, desk);
        // One made meanwhile, as the bar of a monitor plugged in.
        app.connect_window_added(|_, window| {
            if is_up() {
                take_pointer(window, false);
            }
        });
        let (sender, news) = async_channel::unbounded();
        agent::start(sender);
        let asked = password.clone();
        glib::spawn_future_local(async move {
            while let Ok(news) = news.recv().await {
                asked.desk.borrow_mut().news(news);
                asked.update();
            }
        });
        let answered = password.clone();
        glib::spawn_future_local(async move {
            while let Ok(said) = told.recv().await {
                answered.desk.borrow_mut().told(said);
                answered.update();
            }
        });
        let (sender, changes) = async_channel::unbounded();
        follow_lock(sender);
        let followed = password.clone();
        glib::spawn_future_local(async move {
            while let Ok(locked) = changes.recv().await {
                followed.locked.set(locked);
                followed.update();
                if locked && let Some(locks) = followed.locks.borrow().as_ref() {
                    locks();
                }
            }
        });
        password
    }

    fn new(app: &Application, desk: Desk) -> Rc<Password> {
        let window = ApplicationWindow::new(app);
        window.add_css_class("approval");
        window.set_title(Some("skyarch password"));
        window.init_layer_shell();
        window.set_layer(Layer::Overlay);
        // The daemon and Hyprland's rules know it by this name (skyarchd/src/desktop.rs,
        // config/hypr/skyarch.lua).
        window.set_namespace(Some("skyarch-password"));
        window.set_keyboard_mode(KeyboardMode::Exclusive);

        let card: gtk::Box = glib::Object::builder()
            .property("orientation", Orientation::Vertical)
            .property("spacing", 10)
            .property("accessible-role", gtk::AccessibleRole::AlertDialog)
            .build();
        card.add_css_class("approval-card");
        card.add_css_class("password-card");
        card.set_size_request(WIDTH, -1);

        let heading = gtk::Box::new(Orientation::Horizontal, 8);
        let lock = icon("lucide-lock-symbolic");
        lock.add_css_class("lock");
        heading.append(&lock);
        let title = label("", &["title"]);
        heading.append(&title);
        card.append(&heading);
        let message = label("", &["action"]);
        card.append(&message);
        let detail = Detail::new(Some(DETAIL_HEIGHT));
        card.append(&detail.root);

        let asks = label("", &["field-label"]);
        card.append(&asks);
        let place = gtk::Box::new(Orientation::Vertical, 0);
        card.append(&place);
        let open = gtk::Entry::new();
        card.append(&open);
        let notes = gtk::Box::new(Orientation::Vertical, 4);
        card.append(&notes);
        let more = label("", &["hint"]);
        card.append(&more);

        let actions = skyarch_ui::actions();
        actions.add_css_class("actions");
        let (cancel, says) = button("Cancel", "deny", "Esc", "Escape");
        actions.append(&cancel);
        let (go_on, _) = button("Continue", "approve", "Enter", "Enter");
        actions.append(&go_on);
        card.append(&actions);
        let uncovered = Uncovered::default();
        let (laid_out, tell) = (Cell::new(None), uncovered.clone());
        let layout = OnScreen::new(move |laid| {
            if laid_out.replace(Some(laid)).is_some_and(|was| was != laid)
                && let Some(uncovered) = &*tell.borrow()
            {
                uncovered();
            }
        });
        let root = gtk::Box::new(Orientation::Vertical, 0);
        root.set_layout_manager(Some(layout.clone()));
        root.append(&card);
        window.set_child(Some(&root));

        let password = Rc::new(Password {
            window,
            layout,
            card,
            title,
            message,
            detail,
            asks,
            place,
            hidden: RefCell::default(),
            open,
            notes,
            more,
            go_on,
            cancel: says,
            desk: RefCell::new(desk),
            shown: Cell::default(),
            since: Cell::new(Instant::now()),
            key: Cell::new(Instant::now()),
            armed: Cell::default(),
            typing: Cell::default(),
            locked: Cell::default(),
            locks: RefCell::default(),
            watcher: RefCell::default(),
            uncovered,
        });
        password.listen(&cancel);
        password.renew();
        password
    }

    /// Calls `locks` each time that the screen is locked.
    pub fn connect_locked(&self, locks: impl Fn() + 'static) {
        *self.locks.borrow_mut() = Some(Box::new(locks));
    }

    /// A field nobody has used: what was done to the one before, as showing its text, goes with it.
    fn renew(self: &Rc<Self>) {
        let hidden = password_field();
        let weak = Rc::downgrade(self);
        hidden.connect_activate(move |_| {
            if let Some(password) = weak.upgrade() {
                password.answer();
            }
        });
        while let Some(old) = self.place.first_child() {
            self.place.remove(&old);
        }
        self.place.append(&hidden);
        self.hidden.replace(hidden);
    }

    /// The field that is there.
    fn field(&self) -> gtk::Editable {
        if self.open.get_visible() {
            self.open.clone().upcast()
        } else {
            self.hidden.borrow().clone().upcast()
        }
    }

    fn listen(self: &Rc<Self>, cancel: &gtk::Button) {
        // Before the field sees them.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(password) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if !password.pressed() {
                return glib::Propagation::Stop;
            }
            if key == gtk::gdk::Key::Escape {
                password.cancel();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.window.add_controller(keys);

        let weak = Rc::downgrade(self);
        let answer = move || {
            if let Some(password) = weak.upgrade() {
                password.answer();
            }
        };
        self.open.connect_activate({
            let answer = answer.clone();
            move |_| answer()
        });
        self.go_on.connect_clicked(move |_| answer());
        let weak = Rc::downgrade(self);
        cancel.connect_clicked(move |_| {
            if let Some(password) = weak.upgrade() {
                password.cancel();
            }
        });
    }

    /// Calls `watcher` whenever the window comes up (true) or goes.
    pub fn connect_changed(&self, watcher: impl Fn(bool) + 'static) {
        *self.watcher.borrow_mut() = Some(Box::new(watcher));
    }

    /// Calls `uncovered` whenever what lay under the window may be seen: it has another size, or it
    /// has gone.
    pub fn connect_uncovered(&self, uncovered: impl Fn() + 'static) {
        *self.uncovered.borrow_mut() = Some(Box::new(uncovered));
    }

    /// Calls `came` whenever the window has come up: it is over what was there.
    pub fn connect_came(&self, came: impl Fn() + 'static) {
        self.window.connect_map(move |_| came());
    }

    /// Whether it lies over some of the approval that `look` is at. It stays: what is typed in it can't be
    /// taken away.
    pub fn covers(&self, look: Option<&Look>) -> Over {
        if cover::uncover(look, &self.window, &self.card, || {}) {
            Over::Stays(
                "The window that asks for the password lies over this. Answer or close that first.",
            )
        } else {
            Over::Nothing
        }
    }

    fn is_shown(&self) -> bool {
        self.window.is_visible()
    }

    /// Notes that a key was pressed; whether it counts.
    fn pressed(&self) -> bool {
        self.look();
        self.key.set(Instant::now());
        // Nothing is asked any more: Esc closes it, and what else is typed is for nobody.
        self.armed.get() || self.shown.get().is_none()
    }

    /// Takes keys from now on, if it is time.
    fn look(&self) {
        let quiet = self.key.get().elapsed();
        if !self.armed.get() && self.typing.get() && counts(self.since.get().elapsed(), quiet) {
            self.armed.set(true);
            self.show_armed();
        }
    }

    /// No key counts until the keyboard was quiet, and the field says so.
    fn disarm(self: &Rc<Self>) {
        self.since.set(Instant::now());
        self.armed.set(false);
        self.show_armed();
        let since = self.since.get();
        let password = self.clone();
        glib::timeout_add_local(LOOK, move || {
            // Another wait took over, or there is nothing to wait for.
            if password.since.get() != since || !password.typing.get() {
                return glib::ControlFlow::Break;
            }
            password.look();
            match password.armed.get() {
                true => glib::ControlFlow::Break,
                false => glib::ControlFlow::Continue,
            }
        });
    }

    fn show_armed(&self) {
        let armed = self.armed.get();
        let says = (!armed).then_some(WAIT);
        self.hidden.borrow().set_placeholder_text(says);
        self.open.set_placeholder_text(says);
        self.go_on.set_sensitive(armed && self.typing.get());
    }

    /// Hands what is in the field to polkit's helper, and empties the field.
    fn answer(self: &Rc<Self>) {
        if !self.armed.get() || !self.typing.get() {
            return;
        }
        let field = self.field();
        let secret = Secret::new(String::from(field.text()));
        field.set_text("");
        if let Some(secret) = secret {
            self.desk.borrow_mut().answer(secret);
            self.update();
        } else {
            self.note(
                "That is too long, or has a character that no password can have.",
                true,
            );
        }
    }

    fn cancel(self: &Rc<Self>) {
        if self.shown.get().is_none() {
            self.hide();
            return;
        }
        self.desk.borrow_mut().cancel();
        self.update();
    }

    /// Shows what the desk has now.
    fn update(self: &Rc<Self>) {
        let desk = self.desk.borrow();
        let Some(view) = desk.view() else {
            drop(desk);
            self.gone();
            // One that would have stayed for the typing to end, or one put away before.
            if self.locked.get() || !self.is_shown() {
                self.hide();
            }
            return;
        };
        match waits(self.locked.get(), self.is_shown(), is_locked) {
            Waits::No => {}
            unless => {
                drop(desk);
                self.put_away();
                if unless == Waits::AndAsks {
                    let password = self.clone();
                    glib::timeout_add_local_once(ASK_AGAIN, move || password.update());
                }
                return;
            }
        }
        let new = self.shown.replace(Some(view.id)) != Some(view.id);
        if new {
            self.empty();
            self.renew();
            self.cancel.set_text("Cancel");
            let person = &view.request.person;
            self.title.set_text(&title(person));
            self.message.set_text(&if view.request.message.is_empty() {
                "A program wants to do what only an administrator may".to_owned()
            } else {
                capitalized(&view.request.message)
            });
            let facts: Vec<Fact> = view.request.facts().into_iter().map(fact).collect();
            self.detail.set(&facts, "");
            self.window
                .update_property(&[gtk::accessible::Property::Label(&format!(
                    "{}: {}",
                    self.title.text(),
                    self.message.text()
                ))]);
        }
        let (asks, hidden) = match view.step {
            Step::Question { text, hidden } => (text.clone(), *hidden),
            _ => (field_label(&view.request.person), true),
        };
        let checking = *view.step == Step::Checking;
        if !checking {
            self.asks.set_text(&asks);
            let label = [gtk::accessible::Property::Label(&asks)];
            self.hidden.borrow().update_property(&label);
            self.open.update_property(&label);
            self.place.set_visible(hidden);
            self.open.set_visible(!hidden);
        }
        let asks_again = !self.typing.replace(!checking) && !checking;
        // Not made insensitive, which would take the keyboard from it.
        self.hidden.borrow().set_editable(!checking);
        self.open.set_editable(!checking);
        if new || asks_again {
            // Also after a try: what was typed meanwhile may be the end of another, and half a
            // password would count as a wrong one.
            self.disarm();
        } else {
            self.show_armed();
        }
        self.clear_notes();
        for note in view.notes {
            self.note(&note.text, note.wrong);
        }
        if checking {
            self.note("Checking…", false);
        }
        self.more.set_text(&format!("{} more waiting", view.more));
        self.more.set_visible(view.more > 0);
        drop(desk);

        // What is open lets go of the keyboard before this takes it.
        if !is_up() {
            self.tell(true);
        }
        // However narrow the screen is, there is nothing else to show there.
        self.layout
            .set_room(free_area(None).map(|(_, height)| (i32::MAX, height)));
        // A layer window keeps the size of its largest content unless let shrink.
        self.window.set_default_size(1, 1);
        self.window.present();
        self.field().grab_focus();
    }

    /// Nothing is asked any more: the window goes, but not from under the person's typing.
    fn gone(self: &Rc<Self>) {
        if self.shown.take().is_none() {
            return;
        }
        let begun = !self.field().text().is_empty();
        let end = self.desk.borrow().last();
        let stays = stays(end, begun, self.key.get().elapsed());
        self.typing.set(false);
        self.armed.set(false);
        self.empty();
        if stays == Stays::No {
            self.hide();
            return;
        }
        let hidden = self.hidden.borrow();
        hidden.set_editable(false);
        hidden.set_placeholder_text(None);
        self.open.set_editable(false);
        self.open.set_placeholder_text(None);
        self.go_on.set_sensitive(false);
        self.cancel.set_text("Close");
        self.clear_notes();
        self.note(
            match end {
                End::Done => "That was right.",
                End::Failed => "That didn't match three times. The program has to ask again.",
                End::Dismissed | End::Withdrawn => "The program no longer asks for it.",
            },
            end == End::Failed,
        );
        if stays == Stays::UntilClosed {
            return;
        }
        let password = self.clone();
        glib::timeout_add_local(LOOK, move || {
            // Another request took the window over.
            if password.shown.get().is_some() || !password.is_shown() {
                return glib::ControlFlow::Break;
            }
            if password.key.get().elapsed() < QUIET {
                return glib::ControlFlow::Continue;
            }
            password.hide();
            glib::ControlFlow::Break
        });
    }

    /// Takes the window off a locked screen. What is asked is asked anew after that, as if it had only
    /// then come.
    fn put_away(&self) {
        self.shown.set(None);
        self.typing.set(false);
        self.armed.set(false);
        self.empty();
        self.hide();
    }

    /// A screen has gone. The compositor closes the window with the one it was on, and GTK doesn't say so:
    /// it comes up anew, and what is asked is asked as if it had only then come.
    pub fn screen_gone(self: &Rc<Self>) {
        // One that is away comes up by itself.
        if !self.is_shown() {
            return;
        }
        self.window.set_visible(false);
        if self.shown.take().is_none() {
            // It is there for the typing to end.
            self.window.present();
            return;
        }
        self.typing.set(false);
        self.armed.set(false);
        self.empty();
        self.update();
    }

    /// On a locked screen the others get the keyboard back only once it is unlocked: until then it is
    /// the lock screen's.
    fn hide(&self) {
        let was_shown = self.is_shown();
        self.window.set_visible(false);
        if was_shown && let Some(uncovered) = &*self.uncovered.borrow() {
            uncovered();
        }
        if is_up() && !self.locked.get() {
            self.tell(false);
        }
    }

    fn tell(&self, up: bool) {
        UP.set(up);
        for window in self
            .window
            .application()
            .iter()
            .flat_map(|app| app.windows())
        {
            if window == *self.window.upcast_ref::<gtk::Window>() {
                continue;
            }
            take_pointer(&window, !up);
            if up {
                close_menus(window.upcast_ref());
            }
        }
        if let Some(watcher) = &*self.watcher.borrow() {
            watcher(up);
        }
    }

    fn empty(&self) {
        self.hidden.borrow().set_text("");
        self.open.set_text("");
    }

    fn clear_notes(&self) {
        while let Some(child) = self.notes.first_child() {
            self.notes.remove(&child);
        }
        self.notes.set_visible(false);
    }

    fn note(&self, text: &str, wrong: bool) {
        let class = if wrong { "wrong" } else { "hint" };
        self.notes.append(&label(&capitalized(text), &[class]));
        self.notes.set_visible(true);
    }
}

/// Whether the window has to wait for the screen to be unlocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Waits {
    No,
    /// The compositor tells when it is.
    UntilTold,
    /// It has to be asked again: it tells of a lock only once the lock screen is drawn.
    AndAsks,
}

/// `told`: the compositor said that the lock screen is there. It is asked with `is_locked` only before
/// the window comes up: one that is `up` goes when it tells.
fn waits(told: bool, up: bool, is_locked: impl Fn() -> bool) -> Waits {
    match told {
        true => Waits::UntilTold,
        false if !up && is_locked() => Waits::AndAsks,
        false => Waits::No,
    }
}

/// Whether Hyprland is locked, which it is from the moment that a program asks for it. Not known is as
/// not locked: otherwise no password could be typed under another compositor.
fn is_locked() -> bool {
    Instance::find()
        .and_then(|hyprland| hyprland.locked())
        .unwrap_or(false)
}

/// Tells `changes` of each time the screen is locked (`true`) or unlocked, from a thread of its own.
fn follow_lock(changes: async_channel::Sender<bool>) {
    let follow = move || {
        let mut said = String::new();
        let watch = || -> skyarch_wayland::Result<()> {
            let (mut lock, mut now) = Lock::follow(None)?;
            while changes.send_blocking(now).is_ok() {
                now = lock.wait()?;
            }
            Ok(())
        };
        while let Err(e) = watch() {
            if changes.send_blocking(false).is_err() {
                return;
            }
            let e = e.to_string();
            if e != said {
                eprintln!("skyarch-shell: not known whether the screen is locked: {e}");
                said = e;
            }
            thread::sleep(RETRY);
        }
    };
    if let Err(e) = thread::Builder::new().name("lock".into()).spawn(follow) {
        eprintln!("skyarch-shell: not known whether the screen is locked: {e}");
    }
}

/// How long the window stays when nothing is asked any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stays {
    No,
    /// Until the person has stopped typing.
    UntilQuiet,
    UntilClosed,
}

/// `begun`: there is something in the field. The last key was pressed `quiet` ago.
fn stays(end: End, begun: bool, quiet: Duration) -> Stays {
    match end {
        // It is what they want.
        End::Dismissed => Stays::No,
        // They may be thinking how it goes on.
        _ if begun => Stays::UntilClosed,
        _ if quiet < QUIET => Stays::UntilQuiet,
        _ => Stays::No,
    }
}

/// A field for a password. GTK's has "Show Text" in its menu, and what it shows a program could read
/// through AT-SPI: here neither the menu nor anything else can do that.
fn password_field() -> gtk::PasswordEntry {
    let field = gtk::PasswordEntry::new();
    if let Some(text) = field.delegate().and_downcast::<gtk::Text>() {
        text.set_extra_menu(None::<&gtk::gio::MenuModel>);
        text.action_set_enabled("misc.toggle-visibility", false);
        text.connect_visibility_notify(|text| {
            if text.property::<bool>("visibility") {
                text.set_visibility(false);
            }
        });
    }
    field
}

/// Whether a key counts in a window that came up `up` ago, the key before it `quiet` ago.
fn counts(up: Duration, quiet: Duration) -> bool {
    up >= ARM && quiet >= ARM
}

fn title(person: &Person) -> String {
    match person {
        Person { me: true, .. } => "Needs your password".into(),
        Person { uid: 0, .. } => "Needs the administrator's password".into(),
        Person { name, .. } => format!("Needs the password of {name}"),
    }
}

fn field_label(person: &Person) -> String {
    if person.me {
        "Your password".into()
    } else {
        format!("Password of {}", person.name)
    }
}

fn fact(fact: skyarch_polkit::Fact) -> Fact {
    Fact {
        about: fact.about.into(),
        text: fact.text,
        care: fact.care,
    }
}

/// A button to answer with, and on it the key that does the same; and its text.
fn button(text: &str, class: &str, key: &str, shortcut: &str) -> (gtk::Button, Label) {
    let content = gtk::Box::new(Orientation::Horizontal, 6);
    let says = Label::new(Some(text));
    content.append(&says);
    let cap = Label::new(Some(key));
    cap.add_css_class("key");
    cap.set_valign(Align::Center);
    content.append(&cap);
    let button = gtk::Button::new();
    button.update_property(&[
        gtk::accessible::Property::Label(text),
        gtk::accessible::Property::KeyShortcuts(shortcut),
    ]);
    button.set_child(Some(&content));
    button.add_css_class(class);
    button.set_focus_on_click(false);
    (button, says)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_meant_for_another_window_dont_count() {
        let long = Duration::from_secs(60);
        assert!(counts(ARM, long));
        assert!(!counts(ARM / 2, long), "it has only just come up");
        assert!(!counts(long, ARM / 2), "the person is still typing");
    }

    /// A line less, and more of an approval behind it can be read: the approval is told. Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn it_tells_when_it_gets_smaller_and_when_it_goes() {
        gtk::init().expect("a display");
        let app = Application::new(None::<&str>, gtk::gio::ApplicationFlags::NON_UNIQUE);
        app.register(gtk::gio::Cancellable::NONE).expect("an app");
        let password = Password::new(&app, Desk::new(Places::default(), |_| {}));
        let told = Rc::new(Cell::new(0));
        let count = told.clone();
        password.connect_uncovered(move || count.set(count.get() + 1));
        let wait = skyarch_ui::picture::wait;
        password.note("That didn't match.", true);
        password.window.present();
        wait(400);
        let (before, height) = (told.get(), password.window.height());
        password.clear_notes();
        password.window.set_default_size(1, 1);
        wait(400);
        assert!(password.window.height() < height);
        let smaller = told.get();
        assert!(smaller > before);
        wait(400);
        assert_eq!(told.get(), smaller, "nothing changed");
        password.hide();
        assert_eq!(told.get(), smaller + 1);
        password.hide();
        assert_eq!(told.get(), smaller + 1, "it was gone");
    }

    /// The one that is there only for the typing to end comes up anew. Where something was asked, what was
    /// typed is gone. Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn it_comes_up_anew_without_what_was_typed_when_a_screen_goes() {
        gtk::init().expect("a display");
        let app = Application::new(None::<&str>, gtk::gio::ApplicationFlags::NON_UNIQUE);
        app.register(gtk::gio::Cancellable::NONE).expect("an app");
        let password = Password::new(&app, Desk::new(Places::default(), |_| {}));
        password.screen_gone();
        assert!(!password.is_shown(), "it wasn't there");
        password.window.present();
        skyarch_ui::picture::wait(200);
        let maps = Rc::new(Cell::new(0));
        let count = maps.clone();
        password
            .window
            .connect_map(move |_| count.set(count.get() + 1));
        password.screen_gone();
        assert!(password.is_shown() && maps.get() == 1);

        // polkit no longer asks it by then: nothing takes its place.
        password.shown.set(Some(1));
        password.tell(true);
        password.hidden.borrow().set_text("hunter");
        password.screen_gone();
        assert!(password.hidden.borrow().text().is_empty());
        assert!(!password.is_shown() && !is_up());
    }

    #[test]
    fn it_waits_for_the_screen_to_be_unlocked() {
        let hyprland = |locked: bool| move || locked;
        assert_eq!(waits(false, false, hyprland(false)), Waits::No);
        assert_eq!(waits(true, true, hyprland(true)), Waits::UntilTold);
        assert_eq!(waits(true, false, hyprland(true)), Waits::UntilTold);
        // Asked for a moment after Super+L.
        assert_eq!(waits(false, false, hyprland(true)), Waits::AndAsks);
        assert_eq!(waits(false, true, || panic!("asked for each")), Waits::No);
    }

    #[test]
    fn it_goes_only_when_nothing_is_typed_any_more() {
        let long = Duration::from_secs(60);
        for end in [End::Done, End::Failed, End::Withdrawn] {
            assert_eq!(stays(end, false, QUIET / 2), Stays::UntilQuiet);
            assert_eq!(stays(end, false, long), Stays::No);
        }
        // A password begun, and the person thinks.
        assert_eq!(stays(End::Withdrawn, true, long), Stays::UntilClosed);
        assert_eq!(stays(End::Dismissed, true, Duration::ZERO), Stays::No);
    }

    #[test]
    fn it_says_whose_password_it_wants() {
        let person = |uid, me| Person {
            name: "sky".into(),
            uid,
            me,
        };
        assert_eq!(title(&person(1000, true)), "Needs your password");
        assert_eq!(field_label(&person(1000, true)), "Your password");
        assert_eq!(
            title(&person(0, false)),
            "Needs the administrator's password"
        );
        assert_eq!(title(&person(1001, false)), "Needs the password of sky");
        assert_eq!(field_label(&person(1001, false)), "Password of sky");
    }
}
