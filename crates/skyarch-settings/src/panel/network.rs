//! Networks in passing: Wi-Fi on or off, and those that can be joined with a press.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Orientation, gio, glib};
use skyarch_system::Error;
use skyarch_system::network::{
    Internet, Link, Manager, Network, Networks, NotJoined, Stopper, Wired, stopper,
};
use skyarch_ui::{self as ui, Tone};

use super::{Choice, To, choices, frame};
use crate::network::{SCAN, about, asks_again, bars};
use crate::pieces::{Following, Place, Rows, Switch, Warning, away, keep};

const PAGE: &str = "network";
/// The most networks shown; the page has all.
const MOST: usize = 8;

struct NetworkPanel {
    to: To,
    place: Place,
    manager: RefCell<Option<Manager>>,
    now: RefCell<Networks>,
    /// The network being joined, by its ID, and what stops that.
    joining: RefCell<Option<(String, Stopper)>>,
    on: Switch,
    warning: Warning,
    cables: Rows<Wired>,
    networks: Rows<(Network, bool)>,
    none: gtk::Label,
    following: RefCell<Vec<Following>>,
}

pub fn new(to: &To) -> (gtk::Widget, Rc<impl Sized + 'static>) {
    let this = Rc::new_cyclic(|this: &std::rc::Weak<NetworkPanel>| {
        let toggled = this.clone();
        let on = Switch::new(move |on| {
            if let Some(this) = toggled.upgrade() {
                this.set_wifi(on);
            }
        });
        ui::speak(on.widget(), "Wi-Fi");
        let page = gtk::Box::new(Orientation::Vertical, 8);
        let warning = Warning::default();
        let (cables, networks) = (Rows::of(choices()), Rows::of(choices()));
        let none = ui::muted("");
        none.set_wrap(true);
        page.append(warning.root());
        page.append(cables.list());
        page.append(networks.list());
        page.append(&none);
        NetworkPanel {
            to: to.clone(),
            place: Place::new(&page),
            manager: RefCell::default(),
            now: RefCell::default(),
            joining: RefCell::default(),
            on,
            warning,
            cables,
            networks,
            none,
            following: RefCell::default(),
        }
    });
    let settings = (PAGE, "Network settings");
    let control = this.on.widget().upcast_ref();
    let root = frame(to, "Network", Some(control), this.place.root(), settings);
    this.place.connect_again(&this, NetworkPanel::follow);
    this.follow();
    (root, this)
}

impl NetworkPanel {
    fn follow(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        let following = keep(async move {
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
        });
        let this = Rc::downgrade(self);
        let looking = keep(async move {
            // The first time once it's known whether there is a card.
            glib::timeout_future_seconds(1).await;
            while let Some(this) = this.upgrade() {
                this.scan();
                drop(this);
                glib::timeout_future_seconds(SCAN).await;
            }
        });
        *self.following.borrow_mut() = vec![following, looking];
    }

    fn show(self: &Rc<Self>, now: Result<Networks, Error>) {
        let now = match now {
            Ok(now) => now,
            Err(error) => {
                self.on.widget().set_visible(false);
                return self.place.show_error("lucide-wifi-off-symbolic", &error);
            }
        };
        let wifi = now.wifi.as_ref();
        self.on.widget().set_visible(wifi.is_some());
        if let Some(wifi) = wifi {
            self.on.show(wifi.on);
            self.on.widget().set_sensitive(wifi.allowed);
        }
        self.warning.show(match now.internet {
            Internet::Portal => {
                "This network has a page of its own to fill in first. The network settings open it."
            }
            Internet::Limited => "Connected, but the internet doesn't answer.",
            _ => "",
        });
        // A port without a cable is no news here.
        let cables = now.wired.iter().filter(|port| port.cable);
        let cables: Vec<Wired> = cables.cloned().collect();
        self.cables.list().set_visible(!cables.is_empty());
        self.cables.show(cables, |port| self.cable(port));
        self.none.set_text(match wifi {
            None => "This computer has no Wi-Fi.",
            Some(wifi) if !wifi.allowed => "Turned off by a key or a switch of this computer.",
            Some(wifi) if !wifi.on => "Wi-Fi is off.",
            Some(wifi) if wifi.networks.is_empty() => "Looking for networks…",
            Some(_) => "",
        });
        self.none.set_visible(!self.none.text().is_empty());
        *self.now.borrow_mut() = now;
        self.show_networks();
        self.place.show_page();
    }

    fn show_networks(self: &Rc<Self>) {
        let now = self.now.borrow();
        let networks = now.wifi.iter().flat_map(|wifi| &wifi.networks);
        let joining = self.joining.borrow();
        let items = networks.take(MOST).map(|network| {
            let id = network.id();
            let busy = joining.as_ref().is_some_and(|(joining, _)| *joining == id);
            (network.clone(), busy)
        });
        let items: Vec<_> = items.collect();
        drop((now, joining));
        self.networks.list().set_visible(!items.is_empty());
        self.networks
            .show(items, |(network, busy)| self.row(network, *busy));
    }

    fn cable(self: &Rc<Self>, port: &Wired) -> gtk::Widget {
        let choice = Choice {
            icon: "lucide-ethernet-port-symbolic",
            name: "Cable",
            detail: match port.link {
                Link::On => "Connected",
                Link::Joining => "Connecting",
                Link::Off => "Plugged in, not in use",
            },
            on: None,
            end: (port.link == Link::On).then(|| ui::icon("lucide-check-symbolic").upcast()),
        };
        let button = choice.button();
        let open = self.to.open.clone();
        button.connect_clicked(move |_| open(PAGE));
        button.upcast()
    }

    fn row(self: &Rc<Self>, network: &Network, busy: bool) -> gtk::Widget {
        let waiting = busy || network.link == Link::Joining;
        let choice = Choice {
            icon: bars(network),
            name: &network.name,
            detail: &match busy {
                true => "Connecting. Press to stop.".to_owned(),
                false => about(network, network.link == Link::Joining),
            },
            on: Some(network.link == Link::On),
            end: waiting.then(|| ui::spinner().upcast()),
        };
        let button = choice.button();
        let (this, id) = (Rc::downgrade(self), network.id());
        button.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.pressed(&id);
            }
        });
        button.upcast()
    }

    fn set_wifi(self: &Rc<Self>, on: bool) {
        let Some(manager) = self.manager.borrow().clone() else {
            return;
        };
        let this = self.clone();
        glib::spawn_future_local(async move {
            if let Some(Err(error)) = away(move || manager.set_wifi(on)).await {
                this.to.toasts.show(&error.to_string(), Tone::Bad);
                this.on.show(!on);
            }
        });
    }

    fn scan(&self) {
        let manager = self.manager.borrow().clone();
        let wifi = self.now.borrow().wifi.clone();
        if let (Some(manager), Some(wifi)) = (manager, wifi.filter(|wifi| wifi.ready)) {
            // A failure to is no news to the person.
            glib::spawn_future_local(away(move || manager.scan(&wifi)));
        }
    }

    fn pressed(self: &Rc<Self>, id: &str) {
        let joining = self.joining.borrow().as_ref().map(|(id, _)| id.clone());
        if let Some(joining) = joining {
            // The one being joined stops; another waits for that.
            if joining == id {
                self.joining.take();
                self.show_networks();
            }
            return;
        }
        let wifi = self.now.borrow().wifi.clone();
        let Some(wifi) = wifi else { return };
        let Some(network) = wifi.networks.iter().find(|one| one.id() == id).cloned() else {
            return;
        };
        let by_a_press = network.known.is_some()
            || network.security.can_be_joined() && !network.security.wants_password();
        // What it's like, or its password, is for the page.
        if network.link != Link::Off || !by_a_press {
            return (self.to.open)(PAGE);
        }
        let Some(manager) = self.manager.borrow().clone() else {
            return;
        };
        let (stopper, stop) = stopper();
        *self.joining.borrow_mut() = Some((id.to_owned(), stopper));
        self.show_networks();
        let (this, id) = (self.clone(), id.to_owned());
        // Neither this panel nor the program goes before that ended: a connection that is only half
        // tried would stay.
        let running = gio::Application::default().map(|app| app.hold());
        glib::spawn_future_local(async move {
            let _running = running;
            let joined = away(move || manager.join(&wifi, &network, None, &stop)).await;
            let mut joining = this.joining.borrow_mut();
            let stopped = joining.as_ref().is_none_or(|(joining, _)| *joining != id);
            if !stopped {
                *joining = None;
            }
            drop(joining);
            this.show_networks();
            if let Some(Err(why)) = joined
                && !stopped
                && why != NotJoined::Stopped
            {
                let words = match asks_again(&why) {
                    Some(wrong) => format!("{wrong} The network settings ask for it."),
                    None => why.to_string(),
                };
                this.to.toasts.show(&words, Tone::Bad);
            }
        });
    }
}
