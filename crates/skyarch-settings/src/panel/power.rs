//! Power in passing: how full the battery is, for how long, and speed against battery life.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Orientation, glib};
use skyarch_system::power::{Manager, Power};
use skyarch_ui::{self as ui, RadioCards, Row};

use super::{To, frame};
use crate::pieces::{Following, Place, Warning, away, keep, tried};
use crate::power::{PROFILES, about, battery_icon, held_back};

const ICON: &str = "lucide-battery-symbolic";

struct PowerPanel {
    to: To,
    place: Place,
    manager: RefCell<Option<Manager>>,
    now: RefCell<Power>,
    charge: Row,
    bar: gtk::ProgressBar,
    profiles: gtk::Box,
    cards: RadioCards,
    cards_made: Cell<bool>,
    held_back: Warning,
    following: RefCell<Option<Following>>,
}

pub fn new(to: &To) -> (gtk::Widget, Rc<impl Sized + 'static>) {
    let page = gtk::Box::new(Orientation::Vertical, 10);
    let bar = ui::progress("Battery charge");
    let charge = Row::new("Charge", "").with_icon(ICON).under(&bar);
    charge.root().remove_css_class("ui-row");
    page.append(charge.root());
    let profiles = gtk::Box::new(Orientation::Vertical, 10);
    let cards = RadioCards::new("Power profile", Orientation::Vertical);
    let held_back = Warning::default();
    profiles.append(cards.root());
    profiles.append(held_back.root());
    page.append(&profiles);
    let this = Rc::new(PowerPanel {
        to: to.clone(),
        place: Place::new(&page),
        manager: RefCell::default(),
        now: RefCell::default(),
        charge,
        bar,
        profiles,
        cards,
        cards_made: Cell::new(false),
        held_back,
        following: RefCell::default(),
    });
    let chosen = Rc::downgrade(&this);
    this.cards.connect_chosen(move |profile| {
        if let Some(this) = chosen.upgrade() {
            this.choose(profile.to_owned());
        }
    });
    let settings = ("power", "Power settings");
    let root = frame(to, "Power", None, this.place.root(), settings);
    let panel = Rc::downgrade(&this);
    *this.following.borrow_mut() = Some(keep(async move {
        let opened = away(|| Manager::system().map(|manager| (manager.watch(), manager))).await;
        let (heard, manager) = match opened {
            Some(Ok(opened)) => opened,
            Some(Err(error)) => {
                if let Some(this) = panel.upgrade() {
                    this.place.show_error(ICON, &error);
                }
                return;
            }
            None => return,
        };
        if let Some(this) = panel.upgrade() {
            *this.manager.borrow_mut() = Some(manager);
        }
        while let Ok(now) = heard.recv().await {
            let Some(this) = panel.upgrade() else { return };
            this.show(now);
        }
    }));
    (root, this)
}

impl PowerPanel {
    fn show(&self, now: Power) {
        if now.battery.is_none() && now.profile.is_none() {
            let why = "This computer has no battery and no power profiles.";
            return self.place.show_missing(ICON, why);
        }
        self.charge.root().set_visible(now.battery.is_some());
        if let Some(battery) = &now.battery {
            self.charge.set_name(&format!("{} %", battery.percent));
            self.charge.set_detail(&about(battery));
            self.charge.set_icon(battery_icon(battery));
            self.bar.set_fraction(f64::from(battery.percent) / 100.0);
        }
        self.profiles.set_visible(now.profile.is_some());
        if let Some(profile) = &now.profile {
            if !self.cards_made.replace(true) {
                for (id, name, about, icon) in PROFILES {
                    if profile.all.iter().any(|one| one == id) {
                        self.cards.add(id, name, about, icon);
                    }
                }
            }
            self.cards.choose(Some(&profile.now));
            self.held_back.show(held_back(profile).unwrap_or_default());
        }
        *self.now.borrow_mut() = now;
        self.place.show_page();
    }

    fn choose(self: &Rc<Self>, profile: String) {
        let Some(manager) = self.manager.borrow().clone() else {
            return;
        };
        let this = self.clone();
        glib::spawn_future_local(async move {
            let set = move || manager.set_profile(&profile);
            if !tried(this.to.toasts.clone(), set).await {
                // Back to what is true.
                let now = this.now.borrow().clone();
                this.show(now);
            }
        });
    }
}
