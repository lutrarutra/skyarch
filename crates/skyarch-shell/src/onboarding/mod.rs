//! The first things a person sees of skyarch (docs/onboarding.md): *Install skyarch*, on the live
//! medium, and *Set up skyarch*, at the first login. Opened with `skyarch-shell --install` and
//! `--setup[=page]`; the second also by itself, until it has been gone through.
//!
//! Both are windows of the shell, so the agent can neither click, type nor press keys in them
//! (skyarchd's policy.json, the first two rules). What they know and decide is in `skyarch-setup`,
//! which can be tested without a display: here are only the widgets.
//!
//! `ai.skyarch.Install1` is followed for as long as the shell runs, where there is one: whoever asks
//! it to erase a disk, the person sees that here before they hold the keys.
//!
//! What the setup window remembers is in the GSettings of `ai.skyarch.Setup`.

mod frame;
#[cfg(test)]
mod gallery;
mod graphics;
mod install;
mod notice;
mod offer;
mod passwords;
mod safety;
mod setup;
mod speech;
mod tour;

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, gio, glib};
use skyarch_setup::first::{self, Driver, Remembered, SetupPage};
use skyarch_setup::flow::Page;
use skyarch_setup::install1::{Install1, State, Status, Told};

use crate::later::later;
use crate::watch::Agent;
use install::Install;
use offer::Waiting;
use setup::Setup;
pub use tour::Desk;
use tour::Tour;

/// The settings the setup window keeps.
const SETTINGS: &str = "ai.skyarch.Setup";

type Offer = Box<dyn Fn(&str, Rc<dyn Fn()>)>;

/// Both windows, each made when it is opened and gone when it is closed.
pub struct Onboarding {
    app: Application,
    /// As last reported, for a window opened later.
    agent: RefCell<Agent>,
    setup: RefCell<Option<Rc<Setup>>>,
    installer: Install1,
    /// As last told.
    installing: RefCell<Status>,
    install: RefCell<Option<Rc<Install>>>,
    /// While pages skipped without a network wait for one.
    waiting: RefCell<Option<Rc<Waiting>>>,
    /// While the person is on it.
    tour: RefCell<Option<Rc<Tour>>>,
    /// What it knows of the rest of the shell.
    desk: Box<dyn Fn() -> Desk>,
    /// Shows a line in the conversation with a button, and what that does.
    offer: Offer,
}

impl Onboarding {
    /// `offer` shows a line in the conversation, with a button *Set up* that does what comes with it.
    /// `desk` is asked whenever a tour of the shortcuts begins.
    pub fn new(
        app: &Application,
        offer: impl Fn(&str, Rc<dyn Fn()>) + 'static,
        desk: impl Fn() -> Desk + 'static,
    ) -> Rc<Onboarding> {
        Rc::new(Onboarding {
            app: app.clone(),
            agent: RefCell::default(),
            setup: RefCell::default(),
            installer: Install1::new(),
            installing: RefCell::default(),
            install: RefCell::default(),
            waiting: RefCell::default(),
            tour: RefCell::default(),
            desk: Box::new(desk),
            offer: Box::new(offer),
        })
    }

    /// When the shell starts: opens the window that is due. On the live medium that is the one that
    /// installs, and `heard` is told how an install stands (None when that can't be told) and whether
    /// this shell asked for it; on an installed system the setup, if it hasn't been gone through.
    pub fn start(self: &Rc<Self>, heard: impl Fn(Option<&Status>, bool) + 'static) {
        tour::recover();
        let installer = self.installer.clone();
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let asked = installer.clone();
            let here = gio::spawn_blocking(move || asked.is_here()).await;
            // A rehearsal is no medium: it is on a system that is installed.
            let medium = here.unwrap_or(false) && !installer.is_pretended();
            let Some(onboarding) = this.upgrade() else {
                return;
            };
            if medium {
                onboarding.open_install();
            } else {
                onboarding.open_setup_if_due();
            }
            drop(onboarding);
            if !medium && !installer.is_pretended() {
                return;
            }
            let told = installer.follow();
            while let Ok(told) = told.recv().await {
                let Some(this) = this.upgrade() else { return };
                this.told(&told, &heard);
            }
        });
    }

    fn told(self: &Rc<Self>, told: &Told, heard: &impl Fn(Option<&Status>, bool)) {
        if let Told::Status(status) = told {
            let confirm = status.as_ref().and_then(|status| status.confirm.as_ref());
            let ours = confirm.is_some_and(|confirm| self.installer.is_ours(confirm));
            heard(status.as_deref(), ours);
            if let Some(status) = status {
                let before = self.installing.replace(*status.clone()).state;
                // Whoever asked for it: the person sees what the keys would do.
                if status.state == State::Confirm && before != State::Confirm {
                    self.open_install();
                }
            }
        }
        let install = self.install.borrow().clone();
        if let Some(install) = install {
            install.told(told);
        }
    }

    /// Cancels what another program asked for: approvals wait, and the keys are theirs. Only the
    /// first time for one install is `news` for the log.
    pub fn refuse_install(&self, news: bool) {
        if news {
            eprintln!(
                "skyarch-shell: cancelling another program's install: approvals need the keys"
            );
        }
        let installer = self.installer.clone();
        later(
            move || installer.cancel(),
            move |cancelled| {
                if let Err(e) = cancelled
                    && news
                {
                    eprintln!("skyarch-shell: cancelling it: {e}");
                }
            },
        );
    }

    /// Opens the window that installs, on the page the service's state belongs to.
    pub fn open_install(self: &Rc<Self>) {
        let open = self.install.borrow().clone();
        if let Some(install) = open {
            install.present();
            return;
        }
        let install = Install::new(&self.app, &self.installer);
        install.told(&Told::Status(Some(Box::new(
            self.installing.borrow().clone(),
        ))));
        let this = Rc::downgrade(self);
        on_closing(install.window(), move || {
            if let Some(this) = this.upgrade() {
                gone(this.install.take());
            }
        });
        install.present();
        *self.install.borrow_mut() = Some(install);
    }

    /// Not without its settings, which would have it open at every login.
    fn open_setup_if_due(self: &Rc<Self>) {
        let Some(store) = Store::open() else { return };
        let mut remembered = store.read();
        if first::opens_by_itself(&remembered, false) {
            self.open_setup(&[]);
        } else if first::offers_driver(&mut remembered, Driver::here()) {
            store.write(&remembered);
            self.open_setup(&[SetupPage::Graphics]);
        } else {
            self.offer_when_online();
        }
    }

    /// Opens the setup window where the person left it, or on `pages` alone.
    pub fn open_setup(self: &Rc<Self>, pages: &[SetupPage]) {
        // The person comes back to it from there.
        if self.tour.borrow().is_some() {
            return;
        }
        let open = self.setup.borrow().clone();
        if let Some(setup) = open {
            setup.present(pages);
            return;
        }
        let this = Rc::downgrade(self);
        let begin = move || {
            if let Some(this) = this.upgrade() {
                this.begin_tour();
            }
        };
        let setup = Setup::new(&self.app, pages, Rc::new(begin));
        setup.show_agent(&self.agent.borrow());
        // With the window goes all that it follows.
        let this = Rc::downgrade(self);
        on_closing(setup.window(), move || {
            if let Some(this) = this.upgrade() {
                gone(this.setup.take());
                this.offer_when_online();
            }
        });
        *self.setup.borrow_mut() = Some(setup);
    }

    fn begin_tour(self: &Rc<Self>) {
        if self.tour.borrow().is_some() {
            return;
        }
        let this = Rc::downgrade(self);
        let tour = Tour::begin(&self.app, (self.desk)(), move |toured| {
            let Some(this) = this.upgrade() else { return };
            gone(this.tour.take());
            if !toured {
                return;
            }
            let setup = this.setup.borrow().clone();
            if let Some(setup) = setup {
                setup.toured();
            } else if let Some(store) = Store::open() {
                let mut remembered = store.read();
                remembered.toured = true;
                store.write(&remembered);
            }
        });
        *self.tour.borrow_mut() = tour;
    }

    /// The person pressed the keys of the shortcut that the tour is at.
    pub fn practised(&self, shortcut: &str) {
        self.on_tour(|tour| tour.pressed(shortcut));
    }

    /// Hyprland read its configuration again.
    pub fn configured(&self) {
        self.on_tour(Tour::listen_again);
    }

    /// Something else has the keyboard for itself now.
    pub fn let_go(&self) {
        self.on_tour(|tour| tour.let_go());
    }

    fn on_tour(&self, does: impl FnOnce(&Rc<Tour>)) {
        let tour = self.tour.borrow().clone();
        if let Some(tour) = tour {
            does(&tour);
        }
    }

    /// Offers what was skipped without a network, once there is one.
    fn offer_when_online(self: &Rc<Self>) {
        let Some(store) = Store::open() else { return };
        let remembered = store.read();
        if remembered.finished == 0 || remembered.when_online.is_empty() {
            return;
        }
        let this = Rc::downgrade(self);
        let waiting = Waiting::new(move |facts| {
            let mut remembered = store.read();
            let pages = remembered.take_offer(&facts);
            store.write(&remembered);
            let Some(this) = this.upgrade().filter(|_| !pages.is_empty()) else {
                return;
            };
            let names: Vec<&str> = pages.iter().map(|page| page.title()).collect();
            let words = format!("You're online now. Still to set up: {}.", names.join(", "));
            let opened = Rc::downgrade(&this);
            let open: Rc<dyn Fn()> = Rc::new(move || {
                if let Some(this) = opened.upgrade() {
                    this.open_setup(&pages);
                }
            });
            (this.offer)(&words, open);
        });
        waiting.show_agent(&self.agent.borrow());
        *self.waiting.borrow_mut() = Some(waiting);
    }

    pub fn show_agent(&self, agent: &Agent) {
        *self.agent.borrow_mut() = agent.clone();
        if let Some(setup) = self.setup.borrow().as_ref() {
            setup.show_agent(agent);
        }
        let waiting = self.waiting.borrow().clone();
        if let Some(waiting) = waiting {
            waiting.show_agent(agent);
        }
    }
}

/// Calls `act` when the person closes `window`, whichever way. Not when it is destroyed: that is
/// told only once nobody holds it anymore, and whoever keeps it to open it again would wait for that
/// forever, and show a window that is dead.
fn on_closing(window: &ApplicationWindow, act: impl Fn() + 'static) {
    window.connect_close_request(move |_| {
        act();
        glib::Propagation::Proceed
    });
}

/// Lets go of a window that is being closed, once it is off the screen: what its pages end or take
/// back when they are left (a test of the microphone, a card to practise on) needs them until then.
fn gone<T: 'static>(window: Option<Rc<T>>) {
    glib::idle_add_local_once(move || drop(window));
}

/// What the setup window keeps from one login to the next.
#[derive(Debug, Clone)]
struct Store(gio::Settings);

impl Store {
    /// None where the schema isn't installed.
    fn open() -> Option<Store> {
        let installed = gio::SettingsSchemaSource::default()
            .and_then(|source| source.lookup(SETTINGS, true))
            .is_some();
        if !installed {
            eprintln!("skyarch-shell: the {SETTINGS} settings schema isn't installed");
        }
        installed.then(|| Store(gio::Settings::new(SETTINGS)))
    }

    fn read(&self) -> Remembered {
        let list = |key: &str| self.0.strv(key).iter().map(|id| id.to_string()).collect();
        Remembered {
            finished: self.0.uint("finished"),
            skipped: list("skipped"),
            learned: self.0.boolean("safety-learned"),
            when_online: list("when-online"),
            agreed: self.0.uint("agreed"),
            toured: self.0.boolean("shortcuts-toured"),
        }
    }

    fn write(&self, now: &Remembered) {
        let ids = |list: &[String]| -> Vec<String> { list.to_vec() };
        let written = [
            self.0.set_uint("finished", now.finished),
            self.0.set_strv("skipped", ids(&now.skipped)),
            self.0.set_boolean("safety-learned", now.learned),
            self.0.set_strv("when-online", ids(&now.when_online)),
            self.0.set_uint("agreed", now.agreed),
            self.0.set_boolean("shortcuts-toured", now.toured),
        ];
        for error in written.into_iter().filter_map(Result::err) {
            eprintln!("skyarch-shell: keeping what was set up: {error}");
        }
    }
}
