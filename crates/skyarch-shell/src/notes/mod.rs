//! The notifications of programs: a card for each in the upper right corner for some seconds (`popups`), and all that the
//! person hasn't seen to behind the bell in the bar (`list`), which also has "Do not disturb". What comes, and when it
//! shows, is `skyarch-notify`'s.
//!
//! What they say comes from strangers and is for the person alone:
//!
//! - Agents don't get it. Both surfaces are skyarch's own (`skyarch-notification`, `skyarch-panel`), so skyarchd paints them
//!   over in the pictures that models get and lets no agent click there; the bell says how many there are and nothing of
//!   what is in them; and nothing on the bus gives them out.
//! - None is on the locked screen, nor comes up later because of it: the bell tells.
//! - They are kept in memory only, until the person signs out.
//!
//! What skyarch itself has to say comes from within the shell only (`own`).

mod card;
pub mod list;
mod own;
mod popups;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gtk::prelude::*;
use gtk::{Application, gdk, gio, glib};
use skyarch_apps::App;
use skyarch_notify::{Desk, End, From, Heard, Room, Service, is_ours};
use skyarch_settings::app_icon::AppIcon;

#[allow(unused_imports)] // Until the first message uses them.
pub use self::own::{Act, Own};
use self::popups::Popups;
pub use self::popups::{NAMESPACE, has_keyboard};
use crate::conversation::Elsewhere;
use crate::cover::Look;
use crate::tasks::{Tasks, activation_token};
use crate::watch::Workspaces;
use crate::{overview, password, picture};

/// The setting that has them go to the list only.
pub const QUIET: &str = "do-not-disturb";

/// What the bell says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Bell {
    /// Notifications come to skyarch and not to another program, or there are some all the same.
    pub serves: bool,
    pub missed: usize,
    /// One of those missed is urgent.
    pub urgent: bool,
    pub quiet: bool,
}

type Heeds = RefCell<Vec<Box<dyn Fn()>>>;

pub struct Notes {
    desk: RefCell<Desk>,
    service: Service,
    serves: Cell<bool>,
    /// What skyarch itself said last, each with the number of its place.
    own: RefCell<Vec<Own>>,
    tasks: Rc<Tasks>,
    /// If the schema has the key.
    settings: Option<gio::Settings>,
    popups: Rc<Popups>,
    workspaces: RefCell<Option<Workspaces>>,
    /// How many lists are open.
    listed: Cell<usize>,
    /// Answers begun and not sent.
    drafts: RefCell<HashMap<u32, String>>,
    timer: RefCell<Option<glib::SourceId>>,
    changed: Heeds,
}

impl Notes {
    pub fn new(app: &Application, tasks: &Rc<Tasks>, settings: Option<gio::Settings>) -> Rc<Notes> {
        let (to, heard) = async_channel::unbounded();
        let notes = Rc::new_cyclic(|notes| Notes {
            desk: RefCell::default(),
            service: Service::start(to),
            serves: Cell::default(),
            own: RefCell::default(),
            tasks: tasks.clone(),
            settings,
            popups: Popups::new(app, notes.clone()),
            workspaces: RefCell::default(),
            listed: Cell::default(),
            drafts: RefCell::default(),
            timer: RefCell::default(),
            changed: Heeds::default(),
        });
        if let Some(settings) = &notes.settings {
            let followed = Rc::downgrade(&notes);
            settings.connect_changed(Some(QUIET), move |_, _| {
                if let Some(notes) = followed.upgrade() {
                    notes.room_changed();
                    notes.refresh();
                }
            });
        }
        let hears = Rc::downgrade(&notes);
        glib::spawn_future_local(async move {
            while let Ok(heard) = heard.recv().await {
                let Some(notes) = hears.upgrade() else { return };
                notes.heard(heard);
            }
        });
        notes
    }

    /// Calls `changed` whenever the bell or the list may say something else.
    pub fn connect_changed(&self, changed: impl Fn() + 'static) {
        self.changed.borrow_mut().push(Box::new(changed));
    }

    /// Calls `told` when an answer is about to be written, or isn't any more: the keyboard is there.
    pub fn connect_keyboard(&self, told: impl Fn(bool) + 'static) {
        self.popups.connect_keyboard(told);
    }

    pub fn popups(&self) -> &Popups {
        &self.popups
    }

    pub fn bell(&self) -> Bell {
        let (missed, urgent) = self.desk.borrow().missed();
        Bell {
            serves: self.serves.get() || !self.desk.borrow().is_empty(),
            missed,
            urgent,
            quiet: self.is_quiet(),
        }
    }

    pub fn is_quiet(&self) -> bool {
        (self.settings.as_ref()).is_some_and(|settings| settings.boolean(QUIET))
    }

    fn set_quiet(&self, quiet: bool) {
        if let Some(settings) = &self.settings
            && let Err(e) = settings.set_boolean(QUIET, quiet)
        {
            eprintln!("skyarch-shell: do not disturb stays as it was: {e}");
        }
    }

    pub fn show_workspaces(self: &Rc<Self>, workspaces: &Workspaces) {
        *self.workspaces.borrow_mut() = Some(workspaces.clone());
        self.look_again();
    }

    /// Something came up, went or became fullscreen: there may be room now, or none any more.
    pub fn look_again(self: &Rc<Self>) {
        let looks = {
            let desk = self.desk.borrow();
            desk.waits() || !desk.up().is_empty()
        };
        if looks {
            self.room_changed();
            self.refresh();
        }
    }

    /// The screen is locked: what was on it isn't there when it is unlocked, whoever does that.
    pub fn locked(self: &Rc<Self>) {
        self.popups.let_go();
        let room = Room {
            locked: true,
            ..self.desk.borrow().room()
        };
        let ends = self.desk.borrow_mut().set_room(room, Instant::now());
        self.tell(ends);
        self.refresh();
    }

    /// The popups go if they lie over some of an approval, and come back when that is answered.
    pub fn uncover(self: &Rc<Self>, look: Option<&Look>) -> bool {
        self.popups.uncover(look)
    }

    /// The person turned to something else.
    pub fn elsewhere(&self, what: &Elsewhere) {
        self.popups.elsewhere(what);
    }

    fn heard(self: &Rc<Self>, heard: Heard) {
        match heard {
            Heard::Serves => self.serves.set(true),
            Heard::Came(note) => {
                self.drafts.borrow_mut().remove(&note.id);
                self.room_changed();
                let mut ends = self.desk.borrow_mut().came(*note, Instant::now());
                if self.listed.get() > 0 {
                    ends.extend(self.desk.borrow_mut().looked());
                }
                self.tell(ends);
            }
            Heard::Gone(id) => {
                self.drafts.borrow_mut().remove(&id);
                self.desk.borrow_mut().gone(id);
            }
            Heard::Left(ids) => self.desk.borrow_mut().left(&ids),
        }
        self.refresh();
    }

    fn room_changed(&self) {
        let room = Room {
            quiet: self.is_quiet(),
            locked: overview::is_locked(),
            full: self.is_full(),
            busy: password::is_up()
                || picture::is_veiled()
                || overview::is_open()
                || self.popups.is_place_taken(self.desk.borrow().up().len()),
        };
        let ends = self.desk.borrow_mut().set_room(room, Instant::now());
        self.tell(ends);
    }

    /// Whether a window is fullscreen on the monitor that the person uses.
    fn is_full(&self) -> bool {
        let workspaces = self.workspaces.borrow();
        let Some(workspaces) = &*workspaces else {
            return false;
        };
        let its = workspaces.monitors.get(&workspaces.focused);
        let shown = |window: &skyarch_hypr::Window| {
            window.workspace.name == workspaces.current
                || its.is_some_and(|its| its.active == window.workspace.id)
        };
        let windows = self.tasks.windows();
        windows
            .iter()
            .any(|window| window.fullscreen & 2 != 0 && shown(window))
    }

    /// The monitor that the person uses.
    fn monitor(&self) -> Option<gdk::Monitor> {
        let workspaces = self.workspaces.borrow();
        let focused = &workspaces.as_ref()?.focused;
        let monitors = gdk::Display::default()?.monitors();
        let mut monitors = monitors.iter::<gdk::Monitor>().flatten();
        monitors.find(|monitor| {
            monitor
                .connector()
                .is_some_and(|name| name == focused.as_str())
        })
    }

    fn tell(&self, ends: Vec<End>) {
        for End(id, why) in ends {
            self.service.closed(id, why);
        }
    }

    /// Shows how it stands now.
    fn refresh(self: &Rc<Self>) {
        self.popups.show(self);
        if let Some(before) = self.timer.take() {
            before.remove();
        }
        if let Some(next) = self.desk.borrow().next() {
            let notes = Rc::downgrade(self);
            let left = next.saturating_duration_since(Instant::now());
            let timer = glib::timeout_add_local_once(left, move || {
                let Some(notes) = notes.upgrade() else { return };
                // Gone once it has run: never removed again.
                notes.timer.take();
                let ends = notes.desk.borrow_mut().tick(Instant::now());
                notes.tell(ends);
                notes.refresh();
            });
            self.timer.replace(Some(timer));
        }
        for changed in self.changed.borrow().iter() {
            changed();
        }
    }

    fn hold(self: &Rc<Self>, held: bool) {
        self.desk.borrow_mut().hold(held, Instant::now());
        self.refresh();
    }

    /// The person puts the card in the corner away.
    fn close(self: &Rc<Self>, id: u32) {
        let own = self
            .desk
            .borrow()
            .get(id)
            .is_some_and(|kept| kept.note.from.own);
        match own {
            true => self.put_down(id),
            false => self.dismiss(&[id]),
        }
    }

    fn put_down(self: &Rc<Self>, id: u32) {
        self.desk.borrow_mut().put_down(id);
        self.refresh();
    }

    fn dismiss(self: &Rc<Self>, ids: &[u32]) {
        for id in ids {
            self.drafts.borrow_mut().remove(id);
            let ends = self.desk.borrow_mut().dismiss(*id);
            self.tell(ends);
        }
        self.refresh();
    }

    fn clear(self: &Rc<Self>) {
        self.drafts.borrow_mut().clear();
        let ends = self.desk.borrow_mut().clear();
        self.tell(ends);
        self.refresh();
    }

    fn list_opened(self: &Rc<Self>) {
        self.listed.set(self.listed.get() + 1);
        let ends = self.desk.borrow_mut().looked();
        self.tell(ends);
        self.refresh();
    }

    fn list_closed(&self) {
        self.listed.set(self.listed.get().saturating_sub(1));
    }

    /// A press on one of its buttons.
    fn press(self: &Rc<Self>, id: u32, key: &str) {
        if self.press_own(id, key) {
            return;
        }
        // For this press, and so before anything else happens.
        let token = activation_token().map(String::from);
        self.service.pressed(id, key, token);
        self.used(id);
    }

    /// A press on the notification itself: what its program does then, or else the program comes to the front.
    fn open(self: &Rc<Self>, id: u32) {
        let (default, from) = {
            let desk = self.desk.borrow();
            let Some(kept) = desk.get(id) else { return };
            (kept.note.default.clone(), kept.note.from.clone())
        };
        if from.own {
            return self.put_down(id);
        }
        if let Some(key) = default {
            return self.press(id, &key);
        }
        if let Some(app) = self.app(&from) {
            let entries = self.tasks.entries();
            match entries.iter().find(|entry| entry.key == app.id) {
                Some(entry) => self.tasks.activate(entry),
                None => {
                    self.tasks.launch(&app, false);
                }
            }
        }
        self.dismiss(&[id]);
    }

    fn answer(self: &Rc<Self>, id: u32, words: &str) {
        let words = words.trim();
        if words.is_empty() {
            return;
        }
        self.service.answered(id, words.to_owned());
        self.drafts.borrow_mut().remove(&id);
        self.used(id);
    }

    fn used(self: &Rc<Self>, id: u32) {
        let ends = self.desk.borrow_mut().used(id);
        self.tell(ends);
        self.refresh();
    }

    fn draft(&self, id: u32) -> Option<String> {
        self.drafts.borrow().get(&id).cloned()
    }

    fn app(&self, from: &From) -> Option<App> {
        let apps = self.tasks.apps();
        let named = |name: &String| {
            let id = format!("{name}.desktop");
            let known =
                (!name.is_empty()).then(|| apps.by_id(&id).or_else(|| apps.for_window(name)));
            known.flatten().cloned()
        };
        named(&from.entry).or_else(|| named(&from.program))
    }

    /// What people call the program, and its icon.
    fn who(&self, from: &From) -> (String, AppIcon) {
        if from.own {
            return ("skyarch".to_owned(), AppIcon::named("skyarch"));
        }
        // A desktop entry can say anything too.
        if let Some(app) = self.app(from).filter(|app| !is_ours(&app.name)) {
            return (app.name.clone(), AppIcon::of(&app));
        }
        let name = [&from.name, &from.program, &from.entry]
            .into_iter()
            .find(|name| !name.is_empty());
        let name = name.map_or("An app", |name| name).to_owned();
        (name, AppIcon::default())
    }
}
