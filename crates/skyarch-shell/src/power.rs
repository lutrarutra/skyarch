//! The power menu: Lock, Sleep, Log out, Restart and Shut down, under the button at the bar's end, for the
//! computer's own power button, and as entries of the Apps menu and the overlay's search.
//!
//! What ends the session is asked about once, in the same place, with what it would break off or lose
//! ([`losses`]). After the yes the open windows are asked to close ([`ending`]), so that apps can offer to save.
//! Those that stay open are named, and nothing ends until they are closed, or the person goes on without them.
//!
//! It is the user's alone. No action on the bus and no program's option opens it or does what it does. The
//! daemon refuses the agent's clicks on the layer, as on all of the shell's, and its keys go to windows. A
//! question that comes up under a click isn't answered by it: it takes one only after [`ARM`], and a click counts
//! only when the daemon says that the agent hasn't used the pointer just now ([`client::by_the_user`]).

mod act;
mod client;
mod ending;
pub mod losses;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{Align, Application, ApplicationWindow, Label, Orientation, cairo, gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use skyarch_hypr::Window;
use skyarch_system::updates::{self, Updates};
use skyarch_ui::Variant;

pub use act::{Act, Ask, entries};
use client::Refused;
use ending::{Ending, Step};
use losses::{Kind, Loss, Losses};

use crate::bar::Position;
use crate::tasks::{self, Tasks};
use crate::watch::Agent;
use crate::{closing, cover, password, picture, shortcuts};

/// The gap between the bar and the sheet, and between the sheet and the monitor's side, in layout pixels.
const GAP: i32 = 6;
/// The sheet's width, in layout pixels: of the menu, and of what it asks and tells.
const MENU: i32 = 232;
const QUESTION: i32 = 368;
/// How long something must have been in view before it takes an answer.
const ARM: Duration = Duration::from_millis(600);
/// How often it looks whether the apps have closed.
const LOOKS: Duration = Duration::from_millis(200);
/// How long after logind took it the words stay, if the session goes on all the same.
const GOES: Duration = Duration::from_secs(60);

#[derive(Debug)]
enum Stage {
    Closed,
    Menu,
    Asks(Act),
    /// The apps close. With whether somebody who keeps the computer on is passed over.
    Closing(Act, Ending, bool),
    Goes,
    Refused,
}

type Room = Rc<dyn Fn()>;

pub struct Power {
    window: ApplicationWindow,
    sheet: gtk::Box,
    tasks: Rc<Tasks>,
    stage: RefCell<Stage>,
    /// Counts the stages: what was looked up for one that is gone isn't shown.
    turn: Cell<u64>,
    since: Cell<Instant>,
    /// The last press was a key's, which can't be the agent's. Anything else may be.
    by_key: Cell<bool>,
    /// The key that is held: its repeats answer nothing that came up meanwhile.
    held: Cell<Option<gdk::Key>>,
    position: Cell<Position>,
    agent: RefCell<Agent>,
    /// Which windows are named as still open.
    named: RefCell<Vec<Window>>,
    /// Has what else takes the keyboard go.
    room: RefCell<Option<Room>>,
    /// Whether updates wait to be installed.
    updates: Cell<bool>,
    /// The bars' buttons, which show whether it is open.
    buttons: RefCell<Vec<glib::WeakRef<gtk::ToggleButton>>>,
}

impl Power {
    pub fn new(app: &Application, tasks: &Rc<Tasks>) -> Rc<Power> {
        // Over the whole monitor but the bar, so that a click beside the sheet lands on it and closes it.
        let window = ApplicationWindow::new(app);
        window.add_css_class("power-host");
        window.set_title(Some("skyarch power"));
        window.init_layer_shell();
        window.set_layer(Layer::Overlay);
        window.set_namespace(Some("skyarch-power"));
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        window.set_hide_on_close(true);
        let sheet: gtk::Box = glib::Object::builder()
            .property("orientation", Orientation::Vertical)
            .property("accessible-role", gtk::AccessibleRole::Dialog)
            .build();
        sheet.add_css_class("power");
        sheet.set_halign(Align::End);
        sheet.set_margin_end(GAP);
        sheet.set_vexpand(true);
        let root = gtk::Box::new(Orientation::Vertical, 0);
        root.append(&sheet);
        window.set_child(Some(&root));

        let power = Rc::new(Power {
            window,
            sheet,
            tasks: tasks.clone(),
            stage: RefCell::new(Stage::Closed),
            turn: Cell::default(),
            since: Cell::new(Instant::now()),
            by_key: Cell::default(),
            held: Cell::default(),
            position: Cell::default(),
            agent: RefCell::default(),
            named: RefCell::default(),
            room: RefCell::default(),
            updates: Cell::default(),
            buttons: RefCell::default(),
        });
        power.follow_updates();
        power.follow_input(&root);
        power.tasks.follow_menu(&power.window);
        client::hold_power_key();
        let known = Rc::downgrade(&power);
        in_the_background(client::not_here, move |not_here| {
            if Act::leave_out(not_here)
                && let Some(power) = known.upgrade()
            {
                power.tasks.read_again();
            }
        });
        power
    }

    fn follow_input(self: &Rc<Self>, root: &gtk::Box) {
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |gesture, _, x, y| {
            let (Some(power), Some(root)) = (weak.upgrade(), gesture.widget()) else {
                return;
            };
            power.by_key.set(false);
            let on_sheet = root
                .pick(x, y, gtk::PickFlags::DEFAULT)
                .is_some_and(|w| w == power.sheet || w.is_ancestor(&power.sheet));
            if !on_sheet {
                power.dismiss();
            }
        });
        root.add_controller(click);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(power) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            power.by_key.set(true);
            let repeats = power.held.replace(Some(key)) == Some(key);
            let forwards = match key {
                gdk::Key::Escape => {
                    // Not twice over by holding it, but it always leaves.
                    power.dismiss();
                    return glib::Propagation::Stop;
                }
                gdk::Key::Down => gtk::DirectionType::TabForward,
                gdk::Key::Up => gtk::DirectionType::TabBackward,
                gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space if repeats => {
                    return glib::Propagation::Stop;
                }
                _ => return glib::Propagation::Proceed,
            };
            power.window.set_focus_visible(true);
            power.window.child_focus(forwards);
            glib::Propagation::Stop
        });
        let weak = Rc::downgrade(self);
        keys.connect_key_released(move |_, _, _, _| {
            if let Some(power) = weak.upgrade() {
                power.held.set(None);
            }
        });
        self.window.add_controller(keys);
    }

    /// Has `room` called before it takes the keyboard.
    pub fn connect_room(&self, room: impl Fn() + 'static) {
        *self.room.borrow_mut() = Some(Rc::new(room));
    }

    /// The button at the bar's end, which opens it on the bar's monitor.
    pub fn button(self: &Rc<Self>, monitor: &gdk::Monitor) -> gtk::ToggleButton {
        let button = gtk::ToggleButton::new();
        button.set_child(Some(&skyarch_ui::icon("lucide-power-symbolic")));
        button.set_valign(Align::Center);
        button.set_focus_on_click(false);
        button.set_tooltip_text(Some("Power"));
        button.update_property(&[gtk::accessible::Property::Label("Power")]);
        skyarch_ui::dress(&button, Variant::Ghost, skyarch_ui::Size::Icon);
        button.add_css_class("power-button");
        button.add_css_class("end");
        let (weak, monitor) = (Rc::downgrade(self), monitor.clone());
        button.connect_clicked(move |button| {
            if let Some(power) = weak.upgrade() {
                power.menu(Some(&monitor));
                button.set_active(power.is_open());
            }
        });
        // It goes with its bar.
        let mut buttons = self.buttons.borrow_mut();
        buttons.retain(|button| button.upgrade().is_some());
        buttons.push(button.downgrade());
        button
    }

    /// Puts it at the bar's end: under it when the bar is at the top, over it at the bottom.
    pub fn set_position(&self, position: Position) {
        self.position.set(position);
        let (align, top, bottom) = match position {
            Position::Top => (Align::Start, GAP, 0),
            Position::Bottom => (Align::End, 0, GAP),
        };
        self.sheet.set_valign(align);
        self.sheet.set_margin_top(top);
        self.sheet.set_margin_bottom(bottom);
    }

    /// What the agents do now: they would be broken off.
    pub fn show_agent(&self, agent: &Agent) {
        *self.agent.borrow_mut() = agent.clone();
    }

    pub fn is_open(&self) -> bool {
        !matches!(*self.stage.borrow(), Stage::Closed)
    }

    /// The user pressed a key for it. It comes up on the monitor in use.
    pub fn asked(self: &Rc<Self>, ask: Ask, monitor: Option<&gdk::Monitor>) {
        match ask {
            Ask::Menu => self.menu(monitor),
            Ask::LogOut => self.choose(Act::LogOut, monitor),
            Ask::Restart => self.choose(Act::Restart, monitor),
        }
    }

    /// Opens the menu, or closes it. While apps close it has the keyboard answer that instead.
    fn menu(self: &Rc<Self>, monitor: Option<&gdk::Monitor>) {
        if self.takes_keyboard() {
            return;
        }
        if self.is_open() {
            return self.close();
        }
        if !self.may_open() {
            return;
        }
        self.place(monitor);
        self.enter(Stage::Menu, "Power");
        self.sheet.set_width_request(MENU);
        for act in Act::offered() {
            let row = gtk::Box::new(Orientation::Horizontal, 10);
            row.append(&skyarch_ui::icon(act.icon()));
            let name = Label::new(Some(act.name()));
            name.set_hexpand(true);
            name.set_xalign(0.0);
            row.append(&name);
            if let Some(keys) = act.keys() {
                let keys = Label::new(Some(&keys));
                keys.add_css_class("keys");
                row.append(&keys);
            }
            let button = gtk::Button::new();
            button.set_child(Some(&row));
            button.add_css_class("choice");
            // Its name alone, and the keys as such.
            button.update_property(&[gtk::accessible::Property::Label(act.name())]);
            if let Some(name) = act.shortcut() {
                let keys = shortcuts::accessible(name);
                button.update_property(&[gtk::accessible::Property::KeyShortcuts(&keys)]);
            }
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                let Some(power) = weak.upgrade() else { return };
                // To lock is no harm, and what ends the session is asked about.
                if act == Act::Sleep {
                    power.if_the_users(move |power| power.does(act, false));
                } else {
                    power.choose(act, None);
                }
            });
            self.sheet.append(&button);
        }
        if self.updates.get() {
            self.sheet.append(&self.about_updates());
        }
        self.present();
        if let Some(first) = self.sheet.first_child() {
            first.grab_focus();
        }
    }

    /// A quiet line under the menu while updates wait, which leads to them.
    fn about_updates(self: &Rc<Self>) -> gtk::Box {
        let row = gtk::Box::new(Orientation::Horizontal, 10);
        row.append(&skyarch_ui::icon("lucide-refresh-cw-symbolic"));
        row.append(&Label::new(Some("Updates are waiting")));
        let button = gtk::Button::new();
        button.set_child(Some(&row));
        button.add_css_class("choice");
        button.add_css_class("updates");
        let weak = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            if let Some(power) = weak.upgrade() {
                power.close();
            }
            tasks::open_settings("updates");
        });
        let part = gtk::Box::new(Orientation::Vertical, 0);
        part.append(&skyarch_ui::separator(Orientation::Horizontal));
        part.append(&button);
        part
    }

    /// Knows from now on whether updates wait: a menu that is open already doesn't change.
    fn follow_updates(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        in_the_background(
            || updates::Daemon.follow(),
            move |told| {
                let Ok(told) = told else { return };
                glib::spawn_future_local(async move {
                    while let Ok(state) = told.recv().await {
                        let Some(power) = weak.upgrade() else { return };
                        let waits =
                            |state: updates::State| state.hold.is_none() && !state.found.is_empty();
                        power.updates.set(state.is_some_and(waits));
                    }
                });
            },
        );
    }

    /// An entry of the Apps menu or the overlay's search was opened.
    pub fn from_entry(self: &Rc<Self>, act: Act, monitor: Option<&gdk::Monitor>) {
        if act != Act::Sleep {
            return self.choose(act, monitor);
        }
        // Where the click or key went isn't known here.
        let (weak, monitor) = (Rc::downgrade(self), monitor.cloned());
        in_the_background(client::by_the_user, move |users| {
            let Some(power) = weak.upgrade() else { return };
            match users {
                Ok(()) => power.does(act, false),
                Err(_) => power.menu(monitor.as_ref()),
            }
        });
    }

    /// Does `act`, or asks about it first.
    fn choose(self: &Rc<Self>, act: Act, monitor: Option<&gdk::Monitor>) {
        if !act.ends() {
            return self.does(act, false);
        }
        if self.takes_keyboard() || matches!(*self.stage.borrow(), Stage::Asks(at) if at == act) {
            return;
        }
        if !self.is_open() {
            if !self.may_open() {
                return;
            }
            self.place(monitor);
        }
        self.look(act, None);
    }

    /// Looks for what `act` breaks off, and asks. With what was shown when the person said yes it goes on
    /// if there is no more than that.
    fn look(self: &Rc<Self>, act: Act, shown: Option<Losses>) {
        if shown.is_none() {
            self.ask(act, None, false);
        }
        let goals = losses::at_work(&self.agent.borrow());
        let mut browsers: Vec<String> = Vec::new();
        for window in self
            .tasks
            .windows()
            .iter()
            .filter(|w| ending::is_browser(w))
        {
            let name = self.name(window);
            if !browsers.contains(&name) {
                browsers.push(name);
            }
        }
        let find = move || client::losses(act, &goals, &browsers);
        self.when(find, move |power, found| {
            let found = found.unwrap_or_else(|why| Losses {
                all: vec![Loss {
                    kind: Kind::Work,
                    words: format!("What else runs isn't known: {why}"),
                }],
                blocked: false,
            });
            match shown {
                Some(shown) if !found.beyond(&shown) => power.close_apps(act, found.blocked),
                shown => power.ask(act, Some(found), shown.is_some()),
            }
        });
    }

    /// Asks about `act`. `more` when something came up after the person said yes.
    fn ask(self: &Rc<Self>, act: Act, found: Option<Losses>, more: bool) {
        let title = format!("{} now?", act.name());
        self.enter(Stage::Asks(act), &title);
        self.asks();
        self.sheet.append(&skyarch_ui::title(&title));
        let known = found.is_some();
        let losses = found.unwrap_or_default();
        let words = match (known, losses.all.is_empty(), more) {
            (false, ..) => "Looking for what still runs…",
            (_, true, _) => "Open apps are closed first, and can ask about what isn't saved.",
            (_, _, true) => "Something else has come up. This would be broken off or lost:",
            _ => "This would be broken off or lost:",
        };
        self.sheet.append(&muted(words));
        if !losses.all.is_empty() {
            let list = skyarch_ui::list();
            list.add_css_class("losses");
            for loss in &losses.all {
                list.append(&row(
                    loss.kind.icon(),
                    &loss.words,
                    loss.kind == Kind::Danger,
                ));
            }
            self.sheet.append(&list);
            let mut words =
                String::from("Open apps are closed first, and can ask about what isn't saved.");
            if losses.blocked {
                words += " As something keeps the computer on, you are asked for your password.";
            }
            self.sheet.append(&muted(&words));
        }
        let actions = skyarch_ui::actions();
        let cancel = self.leaves("Cancel");
        actions.append(&cancel);
        let danger = losses.all.iter().any(|loss| loss.kind == Kind::Danger);
        let variant = match danger {
            true => Variant::Destructive,
            false => Variant::Solid,
        };
        let yes = skyarch_ui::button_with_icon(act.icon(), act.name(), variant);
        yes.set_sensitive(known);
        let (weak, shown) = (Rc::downgrade(self), losses.clone());
        yes.connect_clicked(move |yes| {
            let Some(power) = weak.upgrade() else { return };
            let (shown, yes) = (shown.clone(), yes.clone());
            power.if_the_users(move |power| {
                yes.set_sensitive(false);
                power.look(act, Some(shown));
            });
        });
        actions.append(&yes);
        self.sheet.append(&actions);
        self.present();
        // Enter answers yes, but not to what may leave the computer broken.
        let first = if known && !danger { &yes } else { &cancel };
        first.grab_focus();
        if known {
            let spoken: Vec<&str> = losses.all.iter().map(|loss| loss.words.as_str()).collect();
            let spoken = format!("{title} {words} {}", spoken.join(". "));
            self.sheet
                .announce(&spoken, gtk::AccessibleAnnouncementPriority::High);
        }
    }

    /// The person said yes: the apps are asked to close.
    fn close_apps(self: &Rc<Self>, act: Act, past_blocks: bool) {
        let ending = Ending::new(i64::from(std::process::id()), Instant::now());
        // Those that were closed a moment ago are asked too, and may have a question.
        if let Some(windows) = closing::bring_back() {
            self.tasks.show_windows(windows);
        }
        let open: Vec<Window> = self.tasks.windows().clone();
        tasks::close(&ending.to_close(&open));
        self.enter(Stage::Closing(act, ending, past_blocks), act.doing());
        self.named.borrow_mut().clear();
        self.tell(act, "Closing the open apps…");
        self.present();
        let (weak, turn) = (Rc::downgrade(self), self.turn.get());
        glib::timeout_add_local(LOOKS, move || match weak.upgrade() {
            Some(power) if power.turn.get() == turn => power.go_on(),
            _ => glib::ControlFlow::Break,
        });
    }

    /// Looks how far the apps are.
    fn go_on(self: &Rc<Self>) -> glib::ControlFlow {
        let now = Instant::now();
        let open: Vec<Window> = self.tasks.windows().clone();
        let (act, step, late, past_blocks) = {
            let mut stage = self.stage.borrow_mut();
            let Stage::Closing(act, ending, past_blocks) = &mut *stage else {
                return glib::ControlFlow::Break;
            };
            (
                *act,
                ending.step(&open, now),
                ending.is_late(now),
                *past_blocks,
            )
        };
        match step {
            Step::Go => {
                self.does(act, past_blocks);
                return glib::ControlFlow::Break;
            }
            Step::Quit(processes) => processes.into_iter().for_each(client::quit),
            Step::Wait(left) => {
                let same = {
                    let named = self.named.borrow();
                    named
                        .iter()
                        .map(|w| w.address)
                        .eq(left.iter().map(|w| w.address))
                };
                if late && !same {
                    self.name_open(act, left);
                }
            }
        }
        glib::ControlFlow::Continue
    }

    /// Says which windows are still open, and offers to go on without them. The stage stays.
    fn name_open(self: &Rc<Self>, act: Act, left: Vec<Window>) {
        const MOST: usize = 5;
        skyarch_ui::clear(&self.sheet);
        self.since.set(Instant::now());
        self.sheet.append(&skyarch_ui::title(match left.len() {
            1 => "One window is still open",
            _ => "Some windows are still open",
        }));
        let then = match act {
            Act::LogOut => "You are logged out",
            Act::Restart => "The computer restarts",
            _ => "The computer shuts down",
        };
        let goes_on = match left.len() {
            1 => format!("{then} once it is closed. It may ask about something unsaved."),
            _ => format!("{then} once they are closed. They may ask about something unsaved."),
        };
        self.sheet.append(&muted(&goes_on));
        let list = skyarch_ui::list();
        list.add_css_class("losses");
        for window in left.iter().take(MOST) {
            let name = self.name(window);
            let title = titled(&window.title, &name);
            let words = match title.is_empty() || title == name {
                true => name.clone(),
                false => format!("{name}: {title}"),
            };
            let row = row("lucide-app-window-symbolic", &words, false);
            let show = skyarch_ui::button("Show", Variant::Outline);
            show.set_valign(Align::Center);
            show.update_property(&[gtk::accessible::Property::Label(&format!("Show {words}"))]);
            let (weak, window) = (Rc::downgrade(self), window.clone());
            show.connect_clicked(move |_| {
                if let Some(power) = weak.upgrade() {
                    power.window.set_keyboard_mode(KeyboardMode::None);
                    tasks::focus(&window);
                }
            });
            if let Some(icon) = row.first_child() {
                icon.set_valign(Align::Center);
            }
            row.append(&show);
            list.append(&row);
        }
        if let Some(more) = left.len().checked_sub(MOST).filter(|more| *more > 0) {
            list.append(&muted(&format!("and {more} more")));
        }
        self.sheet.append(&list);
        let actions = skyarch_ui::actions();
        actions.append(&self.leaves("Cancel"));
        let anyway = format!("{} anyway", act.name());
        let anyway = skyarch_ui::button(&anyway, Variant::Destructive);
        let weak = Rc::downgrade(self);
        anyway.connect_clicked(move |anyway| {
            let Some(power) = weak.upgrade() else { return };
            let anyway = anyway.clone();
            power.if_the_users(move |power| {
                anyway.set_sensitive(false);
                if let Stage::Closing(_, ending, _) = &mut *power.stage.borrow_mut() {
                    ending.go_on(Instant::now());
                }
            });
        });
        actions.append(&anyway);
        self.sheet.append(&actions);
        self.passes_beside();
        let names: Vec<String> = left.iter().map(|window| self.name(window)).collect();
        let spoken = format!("Still open: {}", losses::listed(&names));
        self.sheet
            .announce(&spoken, gtk::AccessibleAnnouncementPriority::High);
        *self.named.borrow_mut() = left;
    }

    /// Has it done, and says why if it isn't.
    fn does(self: &Rc<Self>, act: Act, past_blocks: bool) {
        if act.ends() {
            self.enter(Stage::Goes, act.doing());
            self.tell(act, "");
            self.present();
            let (weak, turn) = (Rc::downgrade(self), self.turn.get());
            glib::timeout_add_local_once(GOES, move || {
                if let Some(power) = weak.upgrade()
                    && power.turn.get() == turn
                {
                    power.close();
                }
            });
        } else {
            self.close();
        }
        self.when(
            move || client::act(act, past_blocks),
            move |power, done| {
                if let Err(why) = done {
                    power.refuse(act, why);
                }
            },
        );
    }

    /// Says why it wasn't done. Where somebody keeps the computer from it, it can be done all the same.
    fn refuse(self: &Rc<Self>, act: Act, why: Refused) {
        let title = match act {
            Act::Lock => "The screen isn't locked",
            Act::Sleep => "The computer stays awake",
            Act::LogOut => "You are still logged in",
            Act::Restart => "The computer didn't restart",
            Act::ShutDown => "The computer is still on",
        };
        self.enter(Stage::Refused, title);
        self.asks();
        self.sheet.append(&skyarch_ui::title(title));
        let actions = skyarch_ui::actions();
        let cancel = self.leaves("Close");
        actions.append(&cancel);
        match why {
            Refused::Because(why) => self.sheet.append(&muted(&why)),
            Refused::Blocked(who) => {
                let words = match who.is_empty() {
                    true => "Something keeps it on.".to_owned(),
                    false => "This keeps it on:".to_owned(),
                };
                self.sheet.append(&muted(&words));
                let list = skyarch_ui::list();
                list.add_css_class("losses");
                for who in &who {
                    list.append(&row("lucide-package-symbolic", who, false));
                }
                self.sheet.append(&list);
                let words = "You can go on without waiting for it, with your password.";
                self.sheet.append(&muted(words));
                let anyway = format!("{} anyway", act.name());
                let anyway = skyarch_ui::button(&anyway, Variant::Destructive);
                let weak = Rc::downgrade(self);
                anyway.connect_clicked(move |_| {
                    if let Some(power) = weak.upgrade() {
                        power.if_the_users(move |power| power.does(act, true));
                    }
                });
                actions.append(&anyway);
            }
        }
        self.sheet.append(&actions);
        self.present();
        cancel.grab_focus();
        self.sheet
            .announce(title, gtk::AccessibleAnnouncementPriority::High);
    }

    /// That it is under way, with a way out while there is one.
    fn tell(self: &Rc<Self>, act: Act, about: &str) {
        self.asks();
        let row = gtk::Box::new(Orientation::Horizontal, 10);
        row.append(&skyarch_ui::spinner());
        row.append(&skyarch_ui::title(act.doing()));
        self.sheet.append(&row);
        if !about.is_empty() {
            self.sheet.append(&muted(about));
            let actions = skyarch_ui::actions();
            actions.append(&self.leaves("Cancel"));
            self.sheet.append(&actions);
        }
        self.sheet
            .announce(act.doing(), gtk::AccessibleAnnouncementPriority::High);
    }

    /// A button that leaves it.
    fn leaves(self: &Rc<Self>, words: &str) -> gtk::Button {
        let cancel = skyarch_ui::button(words, Variant::Outline);
        let weak = Rc::downgrade(self);
        cancel.connect_clicked(move |_| {
            if let Some(power) = weak.upgrade() {
                power.close();
            }
        });
        cancel
    }

    /// Goes on with `does` if the press that asked for it was the user's: not one that landed on something that
    /// had only just come up, nor a click that may be the agent's own.
    fn if_the_users(self: &Rc<Self>, does: impl FnOnce(&Rc<Power>) + 'static) {
        if self.since.get().elapsed() < ARM {
            return;
        }
        if self.by_key.take() {
            return does(self);
        }
        self.when(client::by_the_user, move |power, users| match users {
            Ok(()) => does(power),
            Err(why) => power.note(&why),
        });
    }

    /// Says something under all the rest, once.
    fn note(&self, words: &str) {
        if let Some(last) = self.sheet.last_child().filter(|w| w.has_css_class("note")) {
            self.sheet.remove(&last);
        }
        let note = muted(words);
        note.add_css_class("note");
        self.sheet.append(&note);
        self.sheet
            .announce(words, gtk::AccessibleAnnouncementPriority::High);
    }

    /// Calls `then` with what `asks` found out, unless something else shows by then.
    fn when<T: Send + 'static>(
        self: &Rc<Self>,
        asks: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&Rc<Power>, T) + 'static,
    ) {
        let (weak, turn) = (Rc::downgrade(self), self.turn.get());
        in_the_background(asks, move |found| {
            if let Some(power) = weak.upgrade()
                && power.turn.get() == turn
            {
                then(&power, found);
            }
        });
    }

    /// Empties the sheet for `stage`, called `spoken`.
    fn enter(&self, stage: Stage, spoken: &str) {
        self.turn.set(self.turn.get() + 1);
        self.since.set(Instant::now());
        *self.stage.borrow_mut() = stage;
        skyarch_ui::clear(&self.sheet);
        self.sheet.remove_css_class("asks");
        self.sheet
            .update_property(&[gtk::accessible::Property::Label(spoken)]);
    }

    /// The sheet holds words, not the menu's rows.
    fn asks(&self) {
        self.sheet.add_css_class("asks");
        self.sheet.set_width_request(QUESTION);
    }

    /// Shows the sheet as its stage has it: with the keyboard for a question, without while apps close, as
    /// those may ask something themselves.
    fn present(&self) {
        let aside = matches!(*self.stage.borrow(), Stage::Closing(..) | Stage::Goes);
        self.window.set_keyboard_mode(match aside {
            true => KeyboardMode::None,
            false => KeyboardMode::Exclusive,
        });
        if !password::is_up() {
            self.window.present();
        }
        self.window.set_focus_visible(true);
        self.passes_beside();
        self.show_on_buttons(true);
    }

    /// Has clicks beside the sheet reach what is under it while apps close, once it is laid out.
    fn passes_beside(&self) {
        let aside = matches!(*self.stage.borrow(), Stage::Closing(..) | Stage::Goes);
        let Some(surface) = self.window.surface() else {
            return;
        };
        if !aside {
            return surface.set_input_region(None);
        }
        let (sheet, window) = (self.sheet.clone(), self.window.clone());
        self.window.add_tick_callback(move |_, _| {
            let bounds = sheet.compute_bounds(&window);
            let Some(bounds) = bounds.filter(|bounds| bounds.width() > 1.0) else {
                return glib::ControlFlow::Continue;
            };
            let area = cairo::RectangleInt::new(
                bounds.x() as i32,
                bounds.y() as i32,
                bounds.width().ceil() as i32,
                bounds.height().ceil() as i32,
            );
            surface.set_input_region(Some(&cairo::Region::create_rectangle(&area)));
            glib::ControlFlow::Break
        });
    }

    /// While apps close: takes the keyboard to have it answered from there, and says whether they do.
    fn takes_keyboard(&self) -> bool {
        match *self.stage.borrow() {
            Stage::Closing(..) => {
                self.window.set_keyboard_mode(KeyboardMode::Exclusive);
                self.window.set_focus_visible(true);
                // Cancel comes first of the buttons at its end.
                let actions = self.sheet.last_child();
                if let Some(cancel) = actions.and_then(|actions| actions.first_child()) {
                    cancel.grab_focus();
                }
                true
            }
            Stage::Goes => true,
            _ => false,
        }
    }

    /// It would come up over what has the keyboard and must keep it. The rest makes room.
    fn may_open(&self) -> bool {
        if password::is_up() || picture::is_veiled() {
            return false;
        }
        let room = self.room.borrow().clone();
        if let Some(room) = room {
            room();
        }
        true
    }

    fn place(&self, monitor: Option<&gdk::Monitor>) {
        self.window.set_monitor(monitor);
    }

    /// Escape, or a click beside it. While apps close Escape gives the keyboard back to them.
    fn dismiss(&self) {
        let stage = self.stage.borrow();
        match *stage {
            Stage::Closing(..) => self.window.set_keyboard_mode(KeyboardMode::None),
            Stage::Goes => {}
            _ => {
                drop(stage);
                self.close();
            }
        }
    }

    fn close(&self) {
        self.turn.set(self.turn.get() + 1);
        *self.stage.borrow_mut() = Stage::Closed;
        self.named.borrow_mut().clear();
        self.held.set(None);
        self.window.set_visible(false);
        self.show_on_buttons(false);
    }

    fn show_on_buttons(&self, open: bool) {
        for button in self.buttons.borrow().iter().filter_map(|b| b.upgrade()) {
            button.set_active(open);
        }
    }

    /// Something else takes the keyboard: the menu and its question go. What was said yes to goes on.
    pub fn make_room(&self) {
        let under_way = matches!(*self.stage.borrow(), Stage::Closing(..) | Stage::Goes);
        if self.is_open() && !under_way {
            self.close();
        }
    }

    /// The window that asks for the password came up, or went. That polkit asks may be for this.
    pub fn password_changed(&self, up: bool) {
        if up {
            self.make_room();
            self.window.set_visible(false);
        } else if self.is_open() {
            self.present();
        }
    }

    /// Goes where it lies over the approval, and says whether it did.
    pub fn uncover(&self, look: Option<&cover::Look>) -> bool {
        cover::uncover(look, &self.window, &self.sheet, || self.close())
    }

    /// What people call the app of this window.
    fn name(&self, window: &Window) -> String {
        let apps = self.tasks.apps();
        match apps.for_window(&window.class) {
            Some(app) => app.name.clone(),
            None if window.class.is_empty() => window.title.clone(),
            None => window.class.clone(),
        }
    }
}

/// Quiet words that wrap at the sheet's width.
fn muted(words: &str) -> Label {
    let label = skyarch_ui::muted(words);
    label.set_wrap(true);
    label.set_natural_wrap_mode(gtk::NaturalWrapMode::None);
    label.set_max_width_chars(1);
    label.set_hexpand(true);
    label
}

/// `title` without the app's name at its end, which many put there.
fn titled<'a>(title: &'a str, name: &str) -> &'a str {
    let title = title.trim();
    let short = title.strip_suffix(name).map(str::trim_end);
    let short = short.and_then(|short| short.strip_suffix(['-', '–', '—']));
    short.map_or(title, str::trim_end)
}

fn row(icon: &str, words: &str, danger: bool) -> gtk::Box {
    let row = gtk::Box::new(Orientation::Horizontal, 10);
    row.add_css_class("loss");
    if danger {
        row.add_css_class("danger");
    }
    let icon = skyarch_ui::icon(icon);
    icon.set_valign(Align::Start);
    row.append(&icon);
    let words = Label::new(Some(words));
    words.set_wrap(true);
    words.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    words.set_natural_wrap_mode(gtk::NaturalWrapMode::None);
    words.set_xalign(0.0);
    words.set_hexpand(true);
    words.set_max_width_chars(1);
    row.append(&words);
    row
}

/// Calls `then` here with what `asks` returns on a thread of its own.
pub fn in_the_background<T: Send + 'static>(
    asks: impl FnOnce() -> T + Send + 'static,
    then: impl FnOnce(T) + 'static,
) {
    let (sender, answer) = async_channel::bounded(1);
    std::thread::spawn(move || sender.send_blocking(asks()));
    glib::spawn_future_local(async move {
        if let Ok(found) = answer.recv().await {
            then(found);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::titled;

    #[test]
    fn a_windows_title_doesnt_say_the_apps_name_twice() {
        assert_eq!(titled("a.txt - Text Editor", "Text Editor"), "a.txt");
        assert_eq!(
            titled("News — Mozilla Firefox", "Firefox"),
            "News — Mozilla Firefox"
        );
        assert_eq!(titled("Text Editor", "Text Editor"), "Text Editor");
    }
}
