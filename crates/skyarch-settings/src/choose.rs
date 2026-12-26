//! The shortcuts as the daemon tells them, and the dialog in which the keys of one are chosen by pressing
//! others. The settings' page has it, and the shell's tour of the shortcuts.

use std::cell::{Cell, Ref, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gtk::accessible::{Property, Relation};
use gtk::prelude::*;
use gtk::{Align, Orientation, gio, glib};
use skyarch_system::Error;
use skyarch_system::desktop::Desktop;
use skyarch_system::keys::Keys;
use skyarch_system::shortcuts::{Changes, Needed, Offer, Shortcut, Shortcuts};
use skyarch_ui::{self as ui, Dialog, Toasts, Variant};

pub use crate::pieces::Following;
use crate::pieces::{away, keep, tried};
use crate::press::{For, Press, Pressed};

/// How long keys are waited for: Hyprland's shortcuts don't work meanwhile, but for the one that stops the agent.
const PATIENCE: Duration = Duration::from_secs(20);
const WAITS: &str = "Press the keys that you want, or Escape.";

/// What there is now, and what changes it. Keep it for as long as its [`Following`].
#[derive(Debug)]
pub struct Keeper {
    toasts: Toasts,
    desktop: RefCell<Option<Desktop>>,
    now: RefCell<Shortcuts>,
    /// The applications' names, by their IDs.
    apps: RefCell<HashMap<String, String>>,
    /// The one that was changed last.
    changed: RefCell<Option<String>>,
    choosing: RefCell<Option<Rc<Choosing>>>,
}

impl Keeper {
    pub fn new(toasts: &Toasts) -> Rc<Keeper> {
        Rc::new(Keeper {
            toasts: toasts.clone(),
            desktop: RefCell::default(),
            now: RefCell::default(),
            apps: RefCell::default(),
            changed: RefCell::default(),
            choosing: RefCell::default(),
        })
    }

    /// Follows the daemon from now on. `show` is called whenever there is something new, or no way to know.
    pub fn follow(self: &Rc<Self>, show: impl Fn(Result<(), Error>) + 'static) -> Following {
        let keeper = Rc::downgrade(self);
        keep(async move {
            let opened = away(|| {
                let desktop = Desktop::session()?;
                Ok::<_, Error>((desktop.watch_shortcuts(), desktop))
            });
            let (heard, desktop) = match opened.await {
                Some(Ok(opened)) => opened,
                Some(Err(error)) => return show(Err(error)),
                None => return,
            };
            if let Some(this) = keeper.upgrade() {
                *this.desktop.borrow_mut() = Some(desktop);
            }
            while let Ok(now) = heard.recv().await {
                let apps = away(installed).await.unwrap_or_default();
                let Some(this) = keeper.upgrade() else { return };
                show(now.map(|now| {
                    *this.now.borrow_mut() = now;
                    *this.apps.borrow_mut() = apps.into_iter().collect();
                }));
            }
        })
    }

    pub fn now(&self) -> Ref<'_, Shortcuts> {
        self.now.borrow()
    }

    pub(crate) fn apps(&self) -> Ref<'_, HashMap<String, String>> {
        self.apps.borrow()
    }

    pub(crate) fn take_changed(&self) -> Option<String> {
        self.changed.take()
    }

    /// Whether the dialog is open.
    pub fn is_choosing(&self) -> bool {
        self.choosing.borrow().is_some()
    }

    /// Asks for other keys for `name`: in the place of those at `at`, or besides.
    pub fn choose(self: &Rc<Self>, window: &gtk::Window, name: &str, at: Option<usize>) {
        let now = self.now.borrow();
        let Some(shortcut) = now.find(name) else {
            return;
        };
        let app = shortcut
            .app()
            .and_then(|app| self.apps.borrow().get(app).cloned());
        let title = title(shortcut, app.as_deref());
        let keys = shortcut.keys();
        let has = at.and_then(|at| keys.get(at));
        let about = has.map_or_else(
            || "It is off.".to_owned(),
            |keys| format!("Now it is {}.", keys.words()),
        );
        let choosing = Choosing::new(self, window, &title, &about, (name, at));
        if let (Some(at), Some(has)) = (at, has) {
            if shortcut.app().is_none() && (shortcut.needed == Needed::No || keys.len() > 1) {
                let mut rest = keys.clone();
                rest.remove(at);
                let changes = Changes::from([(name.to_owned(), Some(Keys::written(&rest)))]);
                let words = if keys.len() > 1 {
                    "Take away"
                } else {
                    "Turn off"
                };
                let button = choosing.quiet(words);
                ui::speak(&button, &format!("{words}: {}", has.spoken()));
                choosing.does(&button, changes);
            }
            let more = choosing.quiet("Add other keys");
            let (keeper, parent) = (Rc::downgrade(self), window.downgrade());
            let (name, of) = (name.to_owned(), Rc::downgrade(&choosing));
            more.connect_clicked(move |_| {
                if let (Some(keeper), Some(parent), Some(of)) =
                    (keeper.upgrade(), parent.upgrade(), of.upgrade())
                {
                    of.dialog.close();
                    keeper.choose(&parent, &name, None);
                }
            });
        }
        drop(now);
        choosing.present(self);
    }

    /// Asks for the first keys of `id`, which has none.
    pub(crate) fn choose_first(self: &Rc<Self>, window: &gtk::Window, id: &str, title: &str) {
        Choosing::new(self, window, title, "It has no keys yet.", (id, None)).present(self);
    }

    /// Gives it its first keys back, and asks before others change with it.
    pub fn ask_to_reset(self: &Rc<Self>, window: &gtk::Window, name: &str) {
        let now = self.now.borrow();
        let changes = now.reset(name);
        let others: Vec<String> = changes
            .keys()
            .filter(|other| *other != name)
            .filter_map(|other| Some(self.said(now.find(other)?)))
            .collect();
        drop(now);
        if others.is_empty() {
            return self.change(changes);
        }
        let about = format!(
            "Others have its keys now, and go back too: {}.",
            others.join("; ")
        );
        let keeper = Rc::downgrade(self);
        ui::confirm(
            window,
            "Reset several shortcuts?",
            &about,
            "Reset",
            move || {
                if let Some(keeper) = keeper.upgrade() {
                    keeper.change(changes);
                }
            },
        );
    }

    pub(crate) fn said(&self, shortcut: &Shortcut) -> String {
        let apps = self.apps.borrow();
        let app = shortcut.app().and_then(|app| apps.get(app));
        title(shortcut, app.map(String::as_str))
    }

    /// Has the daemon do it; what it tells then is shown.
    pub(crate) fn change(self: &Rc<Self>, changes: Changes) {
        let name = changes.keys().next().cloned();
        self.change_for(changes, name);
    }

    /// The same, for the sake of the shortcut `name`.
    fn change_for(self: &Rc<Self>, changes: Changes, name: Option<String>) {
        let Some(desktop) = self.desktop.borrow().clone() else {
            return;
        };
        self.changed.replace(name);
        let (keeper, toasts) = (Rc::downgrade(self), self.toasts.clone());
        glib::spawn_future_local(async move {
            if !tried(toasts, move || desktop.change_shortcuts(&changes)).await
                && let Some(keeper) = keeper.upgrade()
            {
                keeper.changed.take();
            }
        });
    }
}

/// A dialog that waits for keys, and asks what to do where something else has them.
#[derive(Debug)]
struct Choosing {
    keeper: std::rc::Weak<Keeper>,
    dialog: Dialog,
    name: String,
    at: Option<usize>,
    /// What was pressed.
    pressed: gtk::Box,
    says: gtk::Label,
    /// The buttons there are while it waits.
    quiet: gtk::CenterBox,
    /// What the first button does; it's there once there is something to ask.
    act: gtk::Button,
    wanted: RefCell<Option<Changes>>,
    press: RefCell<Option<Press>>,
    /// Counts what was pressed, so that an old patience ends nothing.
    turn: Cell<u32>,
}

impl Choosing {
    fn new(
        keeper: &Rc<Keeper>,
        parent: &gtk::Window,
        title: &str,
        about: &str,
        (name, at): (&str, Option<usize>),
    ) -> Rc<Choosing> {
        let dialog = Dialog::new(parent, title, about);
        let pressed = gtk::Box::new(Orientation::Horizontal, 6);
        pressed.set_halign(Align::Center);
        pressed.set_valign(Align::Center);
        let says = gtk::Label::new(Some(WAITS));
        says.set_wrap(true);
        says.set_justify(gtk::Justification::Center);
        says.set_max_width_chars(44);
        let area = gtk::Box::new(Orientation::Vertical, 10);
        area.add_css_class("ui-press");
        let words = gtk::Box::new(Orientation::Vertical, 10);
        words.set_vexpand(true);
        words.set_valign(Align::Center);
        words.append(&pressed);
        words.append(&says);
        area.append(&words);
        pressed.set_visible(false);
        // It has the focus first, so that Enter or Space presses no button by accident.
        area.set_focusable(true);
        area.set_accessible_role(gtk::AccessibleRole::Group);
        area.update_property(&[Property::Label(WAITS)]);
        area.update_relation(&[Relation::DescribedBy(&[says.upcast_ref()])]);
        dialog.body().append(&area);
        let quiet = gtk::CenterBox::new();
        dialog.body().append(&quiet);
        dialog.add_cancel("Cancel");
        let act = dialog.add_action("Swap", Variant::Solid);
        act.set_visible(false);
        let this = Rc::new(Choosing {
            keeper: Rc::downgrade(keeper),
            dialog,
            name: name.to_owned(),
            at,
            pressed,
            says,
            quiet,
            act,
            wanted: RefCell::default(),
            press: RefCell::default(),
            turn: Cell::default(),
        });
        let asked = Rc::downgrade(&this);
        this.act.connect_clicked(move |_| {
            if let Some(this) = asked.upgrade()
                && let Some(changes) = this.wanted.take()
            {
                this.done(changes);
            }
        });
        this
    }

    /// Where the keys are pressed.
    fn area(&self) -> Option<gtk::Widget> {
        self.says.parent()?.parent()
    }

    /// A button beside waiting.
    fn quiet(&self, words: &str) -> gtk::Button {
        let button = ui::button(words, Variant::Ghost);
        let beside = self.quiet.center_widget().and_downcast::<gtk::Box>();
        let beside = beside.unwrap_or_else(|| {
            let new = gtk::Box::new(Orientation::Horizontal, 8);
            self.quiet.set_center_widget(Some(&new));
            new
        });
        beside.append(&button);
        button
    }

    fn does(self: &Rc<Self>, button: &gtk::Button, changes: Changes) {
        let this = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.done(changes.clone());
            }
        });
    }

    fn present(self: &Rc<Self>, keeper: &Rc<Keeper>) {
        *keeper.choosing.borrow_mut() = Some(self.clone());
        let window = self.dialog.window();
        let this = Rc::downgrade(self);
        window.connect_unrealize(move |_| {
            // Hyprland has its shortcuts again, however the dialog went.
            let Some(this) = this.upgrade() else { return };
            this.press.take();
            this.turn.set(this.turn.get() + 1);
            let Some(keeper) = this.keeper.upgrade() else {
                return;
            };
            let is_this = keeper
                .choosing
                .borrow()
                .as_ref()
                .is_some_and(|c| Rc::ptr_eq(c, &this));
            if is_this {
                keeper.choosing.take();
            }
        });
        self.dialog.present();
        if let Some(area) = self.area() {
            area.grab_focus();
        }
        self.wait();
    }

    fn wait(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        let press = Press::listen(self.dialog.window(), For::Shortcut, move |keys| {
            if let Some(this) = this.upgrade() {
                this.pressed(keys);
            }
        });
        *self.press.borrow_mut() = Some(press);
        self.be_patient();
    }

    /// Closes it if nothing more is pressed for a while.
    fn be_patient(self: &Rc<Self>) {
        let turn = self.turn.get() + 1;
        self.turn.set(turn);
        let this = Rc::downgrade(self);
        glib::timeout_add_local_once(PATIENCE, move || {
            if let Some(this) = this.upgrade()
                && this.turn.get() == turn
                && this.press.borrow().is_some()
            {
                this.dialog.close();
            }
        });
    }

    fn pressed(self: &Rc<Self>, pressed: Pressed) {
        self.be_patient();
        let Some(keeper) = self.keeper.upgrade() else {
            return;
        };
        let Some(keys) = pressed.keys() else {
            return self.say("That key has no name. Press others, or Escape.");
        };
        let offer = keeper.now.borrow().offer(&self.name, self.at, &keys);
        let shown = keeper
            .now
            .borrow()
            .find(&self.name)
            .and_then(|one| one.fitting(&keys).ok());
        let shown = shown.unwrap_or_else(|| keys.clone());
        ui::clear(&self.pressed);
        self.pressed.append(&caps(&shown));
        self.pressed.set_visible(true);
        let missed = shown.missed();
        match offer {
            Offer::Same => self.dialog.close(),
            Offer::Refused(why) | Offer::Taken(why) => {
                self.say(&format!("{why} Press others, or Escape."))
            }
            Offer::Free(changes) => match missed {
                None => self.done(changes),
                Some(missed) => self.ask(&missed, "Use them", changes),
            },
            Offer::Swap { by, gets, changes } => {
                let by = changes
                    .keys()
                    .find(|name| **name != self.name)
                    .and_then(|name| keeper.now.borrow().find(name).map(|one| keeper.said(one)))
                    .unwrap_or(by);
                let (then, act) = match gets {
                    Some(gets) => (format!("Swapped, that one gets {}.", gets.words()), "Swap"),
                    None => ("That one loses them.".to_owned(), "Use them here"),
                };
                let missed = missed
                    .map(|missed| format!(" {missed}"))
                    .unwrap_or_default();
                let words = format!("{} is used already: {by}. {then}{missed}", shown.words());
                self.ask(&words, act, changes);
            }
        }
    }

    /// Says it, and goes on waiting.
    fn say(&self, words: &str) {
        self.says.set_text(words);
        self.says
            .announce(words, gtk::AccessibleAnnouncementPriority::High);
    }

    /// Waits no more, and asks.
    fn ask(self: &Rc<Self>, words: &str, act: &str, changes: Changes) {
        self.press.take();
        self.say(words);
        self.quiet.set_visible(false);
        self.act.set_label(act);
        self.act.set_visible(true);
        self.act.grab_focus();
        *self.wanted.borrow_mut() = Some(changes);
        // For other keys after all.
        let again = ui::button("Other keys", Variant::Ghost);
        self.quiet.set_center_widget(Some(&again));
        self.quiet.set_visible(true);
        let this = Rc::downgrade(self);
        again.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.wanted.take();
                this.act.set_visible(false);
                this.quiet.set_visible(false);
                this.pressed.set_visible(false);
                this.says.set_text(WAITS);
                if let Some(area) = this.area() {
                    area.grab_focus();
                }
                this.wait();
            }
        });
    }

    fn done(&self, changes: Changes) {
        self.press.take();
        self.dialog.close();
        if let Some(keeper) = self.keeper.upgrade() {
            // Its own row is the one to go back to.
            keeper.change_for(changes, Some(self.name.clone()));
        }
    }
}

/// The keys' caps, side by side.
pub(crate) fn caps(keys: &Keys) -> gtk::Box {
    let caps = gtk::Box::new(Orientation::Horizontal, 4);
    for cap in keys.caps() {
        caps.append(&ui::key(&cap));
    }
    caps
}

pub(crate) fn title(shortcut: &Shortcut, app: Option<&str>) -> String {
    app.map_or_else(|| shortcut.description.clone(), |app| format!("Open {app}"))
}

/// The applications that show in the menu, by ID and name.
fn installed() -> Vec<(String, String)> {
    let apps = gio::AppInfo::all()
        .into_iter()
        .filter(AppInfoExt::should_show);
    apps.filter_map(|app| Some((app.id()?.to_string(), app.name().to_string())))
        .collect()
}
