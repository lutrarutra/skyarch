//! Power: the battery, how to weigh speed against it, what happens when nobody uses the computer,
//! and the batteries of other devices.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Orientation, glib};
use skyarch_system::Error;
use skyarch_system::power::{Battery, Manager, Other, Power, Profile, State};
use skyarch_ui::{self as ui, RadioCards, Row, Toasts, Tone};

use crate::idle::IdlePart;
use crate::pieces::{Following, Place, Rows, Switch, away, keep, tried};

/// The page. Keep it for as long as its [`root`](Self::root) is shown.
#[derive(Debug)]
pub struct PowerPage {
    place: Place,
    toasts: Toasts,
    manager: RefCell<Option<Manager>>,
    now: RefCell<Power>,
    battery: gtk::Box,
    charge: Row,
    charge_bar: gtk::ProgressBar,
    health: Row,
    spared: Row,
    spare: Switch,
    profiles: gtk::Box,
    cards: RadioCards,
    /// Which of the cards were made.
    cards_made: Cell<bool>,
    held_back: gtk::Box,
    no_profiles: gtk::Box,
    /// Held for what it follows.
    _idle: Rc<IdlePart>,
    others: gtk::Box,
    others_rows: Rows<Other>,
    following: RefCell<Option<Following>>,
}

pub(crate) const PROFILES: [(&str, &str, &str, &str); 3] = [
    (
        "power-saver",
        "Power saver",
        "Quieter, cooler and longer on the battery",
        "lucide-leaf-symbolic",
    ),
    (
        "balanced",
        "Balanced",
        "Fast when it's needed",
        "lucide-gauge-symbolic",
    ),
    (
        "performance",
        "Performance",
        "As fast as it can, for more power and noise",
        "lucide-rocket-symbolic",
    ),
];

impl PowerPage {
    pub fn new(toasts: &Toasts) -> Rc<PowerPage> {
        let this = Rc::new_cyclic(|this: &std::rc::Weak<PowerPage>| {
            let page = gtk::Box::new(Orientation::Vertical, 12);
            let battery = gtk::Box::new(Orientation::Vertical, 12);
            battery.append(&ui::heading("Battery"));
            let charge_bar = ui::progress("Battery charge");
            let charge = Row::new("Charge", "")
                .with_icon("lucide-battery-symbolic")
                .under(&charge_bar);
            let list = ui::list();
            list.append(charge.root());
            let health = Row::new("Health", "");
            list.append(health.root());
            let toggled = this.clone();
            let spare = Switch::new(move |on| {
                if let Some(this) = toggled.upgrade() {
                    this.set_spared(on);
                }
            });
            let spared = Row::new(
                "Spare the battery",
                "Stops charging before it's full, so that it lasts more years",
            )
            .with(spare.widget());
            list.append(spared.root());
            battery.append(&list);
            page.append(&battery);

            let profiles = gtk::Box::new(Orientation::Vertical, 12);
            profiles.append(&ui::heading("Speed or battery life"));
            let cards = RadioCards::new("Power profile", Orientation::Vertical);
            profiles.append(cards.root());
            let held_back = gtk::Box::new(Orientation::Vertical, 0);
            profiles.append(&held_back);
            page.append(&profiles);
            let no_profiles = ui::notice(
                "This computer has no power profiles, or power-profiles-daemon isn't running.",
                Tone::Plain,
            );
            page.append(&no_profiles);

            let idle = IdlePart::new(toasts);
            page.append(idle.root());

            let others = gtk::Box::new(Orientation::Vertical, 12);
            others.append(&ui::heading("Other devices"));
            let others_rows = Rows::new();
            others.append(others_rows.list());
            page.append(&others);
            PowerPage {
                place: Place::new(&page),
                toasts: toasts.clone(),
                manager: RefCell::default(),
                now: RefCell::default(),
                battery,
                charge,
                charge_bar,
                health,
                spared,
                spare,
                profiles,
                cards,
                cards_made: Cell::new(false),
                held_back,
                no_profiles,
                _idle: idle,
                others,
                others_rows,
                following: RefCell::default(),
            }
        });
        let chosen = Rc::downgrade(&this);
        this.cards.connect_chosen(move |profile| {
            if let Some(this) = chosen.upgrade() {
                let profile = profile.to_owned();
                this.ask(move |manager| manager.set_profile(&profile));
            }
        });
        let page = Rc::downgrade(&this);
        *this.following.borrow_mut() = Some(keep(async move {
            let opened = away(|| Manager::system().map(|manager| (manager.watch(), manager))).await;
            let (heard, manager) = match opened {
                Some(Ok(opened)) => opened,
                Some(Err(error)) => {
                    if let Some(this) = page.upgrade() {
                        this.place.show_error("lucide-battery-symbolic", &error);
                    }
                    return;
                }
                None => return,
            };
            if let Some(this) = page.upgrade() {
                *this.manager.borrow_mut() = Some(manager);
            }
            while let Ok(now) = heard.recv().await {
                let Some(this) = page.upgrade() else { return };
                this.show(now);
            }
        }));
        this
    }

    pub fn root(&self) -> &gtk::Widget {
        self.place.root()
    }

    fn show(&self, now: Power) {
        self.battery.set_visible(now.battery.is_some());
        if let Some(battery) = &now.battery {
            self.show_battery(battery);
        }
        self.profiles.set_visible(now.profile.is_some());
        self.no_profiles.set_visible(now.profile.is_none());
        if let Some(profile) = &now.profile {
            self.show_profile(profile);
        }
        self.others.set_visible(!now.others.is_empty());
        self.others_rows.show(now.others.clone(), |other| {
            let percent = ui::muted(&format!("{} %", other.percent));
            Row::new(&other.name, "")
                .with(&percent)
                .root()
                .clone()
                .upcast()
        });
        *self.now.borrow_mut() = now;
        self.place.show_page();
    }

    fn show_battery(&self, battery: &Battery) {
        self.charge.set_name(&format!("{} %", battery.percent));
        self.charge.set_detail(&about(battery));
        self.charge.set_icon(battery_icon(battery));
        self.charge_bar
            .set_fraction(f64::from(battery.percent) / 100.0);
        self.health.root().set_visible(battery.health > 0);
        self.health.set_detail(&format!(
            "Holds {} % of what it did when it was new",
            battery.health
        ));
        self.spared.root().set_visible(battery.spared.is_some());
        self.spare.show(battery.spared.unwrap_or(false));
    }

    fn show_profile(&self, profile: &Profile) {
        if !self.cards_made.replace(true) {
            for (id, name, about, icon) in PROFILES {
                if profile.all.iter().any(|one| one == id) {
                    self.cards.add(id, name, about, icon);
                }
            }
        }
        self.cards.choose(Some(&profile.now));
        ui::clear(&self.held_back);
        if let Some(why) = held_back(profile) {
            self.held_back.append(&ui::notice(why, Tone::Warning));
        }
    }

    fn set_spared(self: &Rc<Self>, on: bool) {
        self.ask(move |manager| manager.set_spared(on));
    }

    fn ask(self: &Rc<Self>, work: impl FnOnce(&Manager) -> Result<(), Error> + Send + 'static) {
        let Some(manager) = self.manager.borrow().clone() else {
            return;
        };
        let this = self.clone();
        glib::spawn_future_local(async move {
            if !tried(this.toasts.clone(), move || work(&manager)).await {
                // Back to what is true.
                let now = this.now.borrow().clone();
                this.show(now);
            }
        });
    }
}

/// Why the computer is held back, if it is.
pub(crate) fn held_back(profile: &Profile) -> Option<&'static str> {
    Some(match profile.held_back.as_str() {
        "" => return None,
        "lap-detected" => "Held back while the computer is on a lap, so as not to burn it.",
        "high-operating-temperature" => "Held back until the computer has cooled down.",
        _ => "The computer holds its speed back at the moment.",
    })
}

pub(crate) fn battery_icon(battery: &Battery) -> &'static str {
    match battery.state {
        State::Charging => "lucide-battery-charging-symbolic",
        State::Full | State::Waiting => "lucide-plug-symbolic",
        State::Discharging => "lucide-battery-symbolic",
    }
}

pub(crate) fn about(battery: &Battery) -> String {
    let time = match (battery.minutes / 60, battery.minutes % 60) {
        (0, 0) => String::new(),
        (0, minutes) => format!("{minutes} min"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    };
    match (battery.state, time.is_empty()) {
        (State::Charging, true) => "Charging".into(),
        (State::Charging, false) => format!("Charging, full in {time}"),
        (State::Discharging, true) => "On battery".into(),
        (State::Discharging, false) => format!("On battery, {time} left"),
        (State::Full, _) => "Full".into(),
        (State::Waiting, _) => "Plugged in, not charging".into(),
    }
}
