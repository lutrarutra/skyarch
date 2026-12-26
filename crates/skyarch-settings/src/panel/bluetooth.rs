//! Bluetooth in passing: on or off, and the devices that are paired. Pairing is for the page.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Orientation, glib};
use skyarch_system::Error;
use skyarch_system::bluetooth::{Bluetooth, Device, Manager};
use skyarch_system::inputs::{self, Going};
use skyarch_ui::{self as ui, Tone};

use super::{Choice, Question, To, choices, frame};
use crate::bluetooth::{ICON, icon};
use crate::pieces::{Following, Place, Rows, Switch, away, keep};

const PAGE: &str = "bluetooth";

struct BluetoothPanel {
    to: To,
    place: Place,
    manager: RefCell<Option<Manager>>,
    now: RefCell<Bluetooth>,
    /// The devices something is under way with, by their IDs.
    busy: RefCell<Vec<String>>,
    on: Switch,
    question: Question,
    devices: Rows<(Device, bool)>,
    none: gtk::Label,
    following: RefCell<Option<Following>>,
}

pub fn new(to: &To) -> (gtk::Widget, Rc<impl Sized + 'static>) {
    let this = Rc::new_cyclic(|this: &std::rc::Weak<BluetoothPanel>| {
        let toggled = this.clone();
        let on = Switch::new(move |on| {
            if let Some(this) = toggled.upgrade() {
                this.set_on(on);
            }
        });
        ui::speak(on.widget(), "Bluetooth");
        let page = gtk::Box::new(Orientation::Vertical, 8);
        let question = Question::new();
        let devices = Rows::of(choices());
        let none = ui::muted("");
        none.set_wrap(true);
        page.append(&question.root);
        page.append(devices.list());
        page.append(&none);
        BluetoothPanel {
            to: to.clone(),
            place: Place::new(&page),
            manager: RefCell::default(),
            now: RefCell::default(),
            busy: RefCell::default(),
            on,
            question,
            devices,
            none,
            following: RefCell::default(),
        }
    });
    let settings = (PAGE, "Bluetooth settings");
    let control = this.on.widget().upcast_ref();
    let root = frame(to, "Bluetooth", Some(control), this.place.root(), settings);
    this.place.connect_again(&this, BluetoothPanel::follow);
    this.follow();
    (root, this)
}

impl BluetoothPanel {
    fn follow(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        *self.following.borrow_mut() = Some(keep(async move {
            let opened = away(|| Manager::system().map(|manager| (manager.watch(), manager))).await;
            let (heard, manager) = match opened {
                Some(Ok(opened)) => opened,
                Some(Err(error)) => {
                    if let Some(this) = this.upgrade() {
                        this.show(Err(error));
                    }
                    return;
                }
                None => return,
            };
            if let Some(this) = this.upgrade() {
                *this.manager.borrow_mut() = Some(manager);
            }
            while let Ok(now) = heard.recv().await {
                let Some(this) = this.upgrade() else { return };
                this.show(now);
            }
        }));
    }

    fn show(self: &Rc<Self>, now: Result<Bluetooth, Error>) {
        let now = match now {
            Ok(now) => now,
            Err(error) => {
                self.on.widget().set_visible(false);
                return self.place.show_error(ICON, &error);
            }
        };
        let adapter = now.adapter.clone();
        *self.now.borrow_mut() = now;
        self.on.widget().set_visible(adapter.is_some());
        let Some(adapter) = adapter else {
            let why = "This computer has no Bluetooth adapter.";
            return self.place.show_missing(ICON, why);
        };
        self.on.show(adapter.on);
        self.on.widget().set_sensitive(!adapter.blocked);
        let nothing = self.now.borrow().paired.is_empty();
        self.none.set_text(match (adapter.blocked, adapter.on) {
            (true, _) => "Turned off by a key or a switch of this computer.",
            (_, false) => "Bluetooth is off.",
            _ if nothing => "Nothing is paired yet. The Bluetooth settings do that.",
            _ => "",
        });
        self.none.set_visible(!self.none.text().is_empty());
        self.show_devices();
        self.place.show_page();
    }

    fn show_devices(self: &Rc<Self>) {
        let now = self.now.borrow().clone();
        let on = now.adapter.is_some_and(|adapter| adapter.on);
        let busy = self.busy.borrow().clone();
        let devices = now.paired.into_iter().filter(|_| on).map(|device| {
            let busy = busy.iter().any(|id| id == device.id());
            (device, busy)
        });
        let devices: Vec<_> = devices.collect();
        self.devices.list().set_visible(!devices.is_empty());
        self.devices
            .show(devices, |(device, busy)| self.row(device, *busy));
    }

    fn row(self: &Rc<Self>, device: &Device, busy: bool) -> gtk::Widget {
        let choice = Choice {
            icon: icon(device.kind),
            name: &device.name,
            detail: &match (busy, device.connected, device.battery) {
                (true, ..) => "One moment".to_owned(),
                (_, true, Some(battery)) => format!("Connected, battery {battery} %"),
                (_, true, None) => "Connected".to_owned(),
                _ => "Not connected".to_owned(),
            },
            on: None,
            end: match (busy, device.connected) {
                (true, _) => Some(ui::spinner().upcast()),
                (_, true) => Some(ui::icon("lucide-check-symbolic").upcast()),
                _ => None,
            },
        };
        let button = choice.button();
        let word = if device.connected {
            "Disconnect"
        } else {
            "Connect"
        };
        button.set_tooltip_text(Some(word));
        ui::speak(&button, &format!("{word}: {}", device.name));
        button.set_sensitive(!busy);
        let (this, device) = (Rc::downgrade(self), device.clone());
        button.connect_clicked(move |_| {
            let Some(this) = this.upgrade() else { return };
            match device.connected {
                false => this.act(&device, Manager::connect),
                true => this.part_with(&device),
            }
        });
        button.upcast()
    }

    /// Disconnects a device; asks first if nothing is left to type or to point with.
    fn part_with(self: &Rc<Self>, device: &Device) {
        let Some(lost) = inputs::lost(Going::One(&device.address)).words() else {
            return self.act(device, Manager::disconnect);
        };
        let (this, gone) = (Rc::downgrade(self), device.clone());
        let words = format!("No other {lost} is connected.");
        self.question.ask(&words, "Disconnect", move |yes| {
            if let Some(this) = this.upgrade().filter(|_| yes) {
                this.act(&gone, Manager::disconnect);
            }
        });
    }

    fn act(self: &Rc<Self>, device: &Device, work: fn(&Manager, &Device) -> Result<(), Error>) {
        let Some(manager) = self.manager.borrow().clone() else {
            return;
        };
        let id = device.id().to_owned();
        self.busy.borrow_mut().push(id.clone());
        self.show_devices();
        let (this, device) = (self.clone(), device.clone());
        glib::spawn_future_local(async move {
            let done = away(move || work(&manager, &device)).await;
            this.busy.borrow_mut().retain(|busy| *busy != id);
            this.show_devices();
            if let Some(Err(error)) = done {
                this.to.toasts.show(&error.to_string(), Tone::Bad);
            }
        });
    }

    /// Turns Bluetooth on or off; asks first if nothing is left to type or to point with.
    fn set_on(self: &Rc<Self>, on: bool) {
        let lost = inputs::lost(Going::AllBluetooth).words();
        let Some(lost) = lost.filter(|_| !on) else {
            return self.switch(on);
        };
        // On until the person said so once more.
        self.on.show(true);
        let this = Rc::downgrade(self);
        let words = format!("No other {lost} is connected.");
        self.question.ask(&words, "Turn off", move |yes| {
            if let Some(this) = this.upgrade().filter(|_| yes) {
                this.on.show(false);
                this.switch(false);
            }
        });
    }

    fn switch(self: &Rc<Self>, on: bool) {
        let adapter = self.now.borrow().adapter.clone();
        if let (Some(manager), Some(adapter)) = (self.manager.borrow().clone(), adapter) {
            let this = self.clone();
            glib::spawn_future_local(async move {
                if let Some(Err(error)) = away(move || manager.set_on(&adapter, on)).await {
                    this.on.show(!on);
                    this.to.toasts.show(&error.to_string(), Tone::Bad);
                }
            });
        }
    }
}
