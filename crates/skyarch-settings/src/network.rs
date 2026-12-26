//! The networks: Wi-Fi with its switch and what is in range, and the cards with a cable.
//!
//! ```no_run
//! # fn page(page: &gtk::Box, toasts: &skyarch_ui::Toasts, next: &gtk::Button) {
//! use gtk::prelude::*;
//! use skyarch_settings::network::NetworkList;
//!
//! let networks = NetworkList::new(toasts);
//! page.append(networks.root());
//! let next = next.clone();
//! networks.connect_changed(move |connected| next.set_sensitive(connected));
//! // Keep `networks` for as long as the page: without it the list no longer follows.
//! # }
//! ```
//!
//! A password goes from its field to NetworkManager and nowhere else.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::{Align, Orientation, gio, glib};
use skyarch_system::network::{
    Address, Internet, Known, Link, Manager, Network, Networks, NotJoined, Security, Stop, Stopper,
    Wifi, Wired, stopper,
};
use skyarch_system::{Error, Secret};
use skyarch_ui::{self as ui, Dialog, Field, Row, Select, Size, Toasts, Tone, Variant};

use crate::pieces::{Following, Place, Switch, away, keep, window_of};

/// How often to look for networks while the list is on screen, in seconds.
pub(crate) const SCAN: u32 = 15;

type Heard = Box<dyn Fn(bool)>;

/// Everything about networks, as one widget. Keep it for as long as its [`root`](Self::root) is
/// shown: it follows NetworkManager until it's dropped.
pub struct NetworkList {
    place: Place,
    toasts: Toasts,
    manager: RefCell<Option<Manager>>,
    /// What was last read.
    now: RefCell<Networks>,
    /// The network being joined, by its ID.
    joining: RefCell<Option<String>>,
    /// Stops that join, while it's one without a dialog.
    stopping: RefCell<Option<Stopper>>,
    heard: RefCell<Vec<Heard>>,
    following: RefCell<Option<Following>>,
    portal: gtk::Box,
    /// Opens the network's own page.
    open: gtk::Button,
    limited: gtk::Box,
    wifi: gtk::Box,
    on: Switch,
    on_row: Row,
    look: gtk::Button,
    looking: Cell<bool>,
    around: gtk::Box,
    nets: RefCell<HashMap<String, Item>>,
    empty: gtk::Box,
    below: gtk::Box,
    away: gtk::Box,
    away_list: gtk::Box,
    /// The saved networks the list was made of.
    away_shown: RefCell<Vec<Known>>,
    wired: gtk::Box,
    wired_list: gtk::Box,
    wired_shown: RefCell<Vec<Wired>>,
}

impl std::fmt::Debug for NetworkList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NetworkList")
            .field("now", &self.now)
            .finish_non_exhaustive()
    }
}

/// A network's row. It stays while the network is in range, so that neither the focus nor a press
/// is lost when the strengths change.
struct Item {
    row: Row,
    act: gtk::Button,
    /// Stops the join; shown while there is one that no dialog is open for.
    cancel: gtk::Button,
    more: gtk::Button,
    spinner: gtk::Spinner,
}

impl NetworkList {
    /// `toasts` of the window it goes into say what didn't work.
    pub fn new(toasts: &Toasts) -> Rc<NetworkList> {
        let list = Rc::new_cyclic(|this: &Weak<NetworkList>| {
            let toggled = this.clone();
            let on = Switch::new(move |on| {
                if let Some(this) = toggled.upgrade() {
                    this.set_wifi(on);
                }
            });
            NetworkList::made(toasts, on, this)
        });
        list.place.connect_again(&list, NetworkList::follow);
        list.start();
        list
    }

    fn made(toasts: &Toasts, on: Switch, this: &Weak<NetworkList>) -> NetworkList {
        let page = gtk::Box::new(Orientation::Vertical, 12);
        let portal = ui::notice(
            "This network has a page of its own to fill in before it lets you on the internet.",
            Tone::Plain,
        );
        let open = ui::button("Open the page", Variant::Outline);
        ui::dress(&open, Variant::Outline, Size::Small);
        let asked = this.clone();
        open.connect_clicked(move |_| {
            if let Some(this) = asked.upgrade() {
                this.open_portal();
            }
        });
        portal.append(&open);
        portal.set_visible(false);
        page.append(&portal);
        let limited = ui::notice("Connected, but the internet doesn't answer.", Tone::Warning);
        limited.set_visible(false);
        page.append(&limited);

        let wifi = gtk::Box::new(Orientation::Vertical, 12);
        let look = ui::icon_button("lucide-refresh-cw-symbolic", "Look for networks");
        let asked = this.clone();
        look.connect_clicked(move |_| {
            if let Some(this) = asked.upgrade() {
                this.set_looking(true);
                this.scan();
            }
        });
        let on_row = Row::new("Wi-Fi", "")
            .with_icon("lucide-wifi-symbolic")
            .with(&look)
            .with(on.widget());
        let switch_list = ui::list();
        switch_list.append(on_row.root());
        wifi.append(&switch_list);
        let around = ui::list();
        ui::speak(&around, "Wi-Fi networks");
        around.set_visible(false);
        wifi.append(&around);
        let empty = ui::nothing("lucide-wifi-symbolic", "No networks in range yet.");
        empty.set_visible(false);
        wifi.append(&empty);
        let below = gtk::Box::new(Orientation::Horizontal, 8);
        let hidden = ui::button_with_icon(
            "lucide-plus-symbolic",
            "Join a hidden network",
            Variant::Ghost,
        );
        ui::dress(&hidden, Variant::Ghost, Size::Small);
        let asked = this.clone();
        hidden.connect_clicked(move |_| {
            if let Some(this) = asked.upgrade() {
                this.ask_hidden();
            }
        });
        below.append(&hidden);
        wifi.append(&below);
        let away = gtk::Box::new(Orientation::Vertical, 12);
        away.append(&ui::heading("Saved, not seen"));
        let away_list = ui::list();
        away.append(&away_list);
        away.set_visible(false);
        wifi.append(&away);
        wifi.set_visible(false);

        let wired = gtk::Box::new(Orientation::Vertical, 12);
        wired.append(&ui::heading("Cable"));
        let wired_list = ui::list();
        wired.append(&wired_list);
        wired.set_visible(false);
        page.append(&wired);
        page.append(&wifi);

        NetworkList {
            place: Place::new(&page),
            toasts: toasts.clone(),
            manager: RefCell::default(),
            now: RefCell::default(),
            joining: RefCell::default(),
            stopping: RefCell::default(),
            heard: RefCell::default(),
            following: RefCell::default(),
            portal,
            open,
            limited,
            wifi,
            on,
            on_row,
            look,
            looking: Cell::new(false),
            around,
            nets: RefCell::default(),
            empty,
            below,
            away,
            away_list,
            away_shown: RefCell::default(),
            wired,
            wired_list,
            wired_shown: RefCell::default(),
        }
    }

    pub fn root(&self) -> &gtk::Widget {
        self.place.root()
    }

    /// Whether any network is connected.
    /// There is no browser yet to open a network's own page with: it has to wait for the desktop.
    pub fn hide_browser(&self) {
        self.open.set_visible(false);
    }

    pub fn is_connected(&self) -> bool {
        let now = self.now.borrow();
        now.wired.iter().any(|wired| wired.link == Link::On)
            || now.wifi.as_ref().is_some_and(|wifi| used(wifi).is_some())
    }

    /// Hears after every reading whether any network is connected, and at once if one was made.
    pub fn connect_changed(&self, heard: impl Fn(bool) + 'static) {
        if self.manager.borrow().is_some() {
            heard(self.is_connected());
        }
        self.heard.borrow_mut().push(Box::new(heard));
    }

    /// Follows NetworkManager from now on.
    fn follow(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        let following = keep(async move {
            let opened = away(|| Manager::system().map(|manager| (manager.watch(), manager))).await;
            let (heard, manager) = match opened {
                Some(Ok(opened)) => opened,
                Some(Err(error)) => return show_missing(&this, &error),
                None => return,
            };
            if let Some(this) = this.upgrade() {
                *this.manager.borrow_mut() = Some(manager);
            }
            while let Ok(networks) = heard.recv().await {
                let Some(this) = this.upgrade() else { return };
                match networks {
                    Ok(networks) => this.show(networks),
                    Err(error) => this.show_error(&error),
                }
            }
        });
        *self.following.borrow_mut() = Some(following);
    }

    /// Follows NetworkManager, and looks for networks while on screen.
    fn start(self: &Rc<Self>) {
        self.follow();
        let this = Rc::downgrade(self);
        glib::timeout_add_seconds_local(SCAN, move || match this.upgrade() {
            Some(this) => {
                if this.root().is_mapped() {
                    this.scan();
                }
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
    }

    fn show_error(&self, error: &Error) {
        self.place.show_error("lucide-wifi-off-symbolic", error);
    }

    fn show(self: &Rc<Self>, networks: Networks) {
        if networks.wifi.is_none() && networks.wired.is_empty() {
            *self.now.borrow_mut() = networks;
            self.show_error(&Error::Failed("This computer has no network card.".into()));
            self.tell();
            return;
        }
        let ended = match (&self.now.borrow().wifi, &networks.wifi) {
            (Some(before), Some(now)) => now.scanned_since(before),
            _ => false,
        };
        // The first time, or turned on: what the card knows may be old.
        let ready = |networks: &Networks| networks.wifi.as_ref().is_some_and(|wifi| wifi.ready);
        let starts = ready(&networks) && !ready(&self.now.borrow());
        self.portal
            .set_visible(networks.internet == Internet::Portal && !networks.portal.is_empty());
        self.limited
            .set_visible(networks.internet == Internet::Limited);
        self.show_wired(&networks.wired);
        self.wifi.set_visible(networks.wifi.is_some());
        if let Some(wifi) = &networks.wifi {
            self.show_wifi(wifi);
        }
        *self.now.borrow_mut() = networks;
        if ended {
            self.set_looking(false);
        }
        if starts {
            self.scan();
        }
        self.place.show_page();
        self.tell();
    }

    fn tell(&self) {
        let connected = self.is_connected();
        for heard in self.heard.borrow().iter() {
            heard(connected);
        }
    }

    fn show_wifi(self: &Rc<Self>, wifi: &Wifi) {
        self.on.show(wifi.on);
        self.on.widget().set_sensitive(wifi.allowed);
        self.on_row.set_icon(match wifi.on {
            true => "lucide-wifi-symbolic",
            false => "lucide-wifi-off-symbolic",
        });
        self.on_row.set_detail(&match (wifi.allowed, wifi.on) {
            (false, _) => "Turned off by a key or a switch of this computer".to_owned(),
            (true, false) => "Off".to_owned(),
            (true, true) => match used(wifi) {
                Some(network) => format!("Connected to {}", network.name),
                None if wifi.ready => "Not connected".to_owned(),
                None if wifi.no_firmware => {
                    "Can't be used: the firmware of this card isn't installed".to_owned()
                }
                None => "Not ready yet".to_owned(),
            },
        });
        self.look.set_visible(wifi.on);
        self.below.set_visible(wifi.on && wifi.ready);
        self.around.set_visible(!wifi.networks.is_empty());
        self.empty
            .set_visible(wifi.on && wifi.ready && wifi.networks.is_empty());

        let ids: Vec<String> = wifi.networks.iter().map(Network::id).collect();
        self.nets.borrow_mut().retain(|id, item| {
            let stays = ids.contains(id);
            if !stays {
                self.around.remove(item.row.root());
            }
            stays
        });
        let mut before: Option<gtk::Box> = None;
        for (network, id) in wifi.networks.iter().zip(&ids) {
            if !self.nets.borrow().contains_key(id) {
                let item = self.item(network, id);
                self.around.append(item.row.root());
                self.nets.borrow_mut().insert(id.clone(), item);
            }
            let nets = self.nets.borrow();
            let item = &nets[id];
            self.show_item(item, network, id);
            let root = item.row.root();
            if root.prev_sibling().as_ref() != before.as_ref().map(|before| before.upcast_ref()) {
                self.around.reorder_child_after(root, before.as_ref());
            }
            before = Some(root.clone());
        }

        if *self.away_shown.borrow() != wifi.away {
            ui::clear(&self.away_list);
            for known in &wifi.away {
                let (this, gone) = (Rc::downgrade(self), known.clone());
                let forget = ui::confirm_button(
                    "lucide-trash-2-symbolic",
                    "Forget",
                    &format!("Forget {}", known.name),
                    move || {
                        if let Some(this) = this.upgrade() {
                            this.forget(gone.clone());
                        }
                    },
                );
                let about = if known.hidden { "Hidden" } else { "" };
                let mut row = Row::new(&known.name, about);
                // It may well be in range: it doesn't say so.
                if known.hidden {
                    let act = ui::button("Connect", Variant::Outline);
                    ui::dress(&act, Variant::Outline, Size::Small);
                    ui::speak(&act, &format!("Connect: {}", known.name));
                    let cancel = self.cancel_button(&known.name);
                    row = row.with(&cancel);
                    let (this, known) = (Rc::downgrade(self), known.clone());
                    act.connect_clicked(move |act| {
                        if let Some(this) = this.upgrade() {
                            this.join_away(&known, act, &cancel);
                        }
                    });
                    row = row.with(&act);
                }
                self.away_list.append(row.with(&forget).root());
            }
            self.away_shown.borrow_mut().clone_from(&wifi.away);
        }
        self.away.set_visible(wifi.on && !wifi.away.is_empty());
    }

    fn item(self: &Rc<Self>, network: &Network, id: &str) -> Item {
        let act = ui::button("Connect", Variant::Outline);
        let (this, joined) = (Rc::downgrade(self), id.to_owned());
        act.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.pressed(&joined);
            }
        });
        let more = ui::icon_button(
            "lucide-settings-symbolic",
            &format!("Details of {}", network.name),
        );
        let (this, shown) = (Rc::downgrade(self), id.to_owned());
        more.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.show_details(&shown);
            }
        });
        let spinner = ui::spinner();
        let cancel = self.cancel_button(&network.name);
        let row = Row::new(&network.name, "")
            .with_icon(bars(network))
            .with(&spinner)
            .with(&cancel)
            .with(&more)
            .with(&act);
        Item {
            row,
            act,
            cancel,
            more,
            spinner,
        }
    }

    /// Stops a join that no dialog is open for.
    fn cancel_button(self: &Rc<Self>, name: &str) -> gtk::Button {
        let cancel = ui::button("Cancel", Variant::Ghost);
        ui::dress(&cancel, Variant::Ghost, Size::Small);
        ui::speak(&cancel, &format!("Stop connecting to {name}"));
        cancel.set_visible(false);
        let this = Rc::downgrade(self);
        cancel.connect_clicked(move |cancel| {
            if let Some(this) = this.upgrade() {
                // Undoing it takes a moment.
                cancel.set_sensitive(false);
                this.stopping.take();
            }
        });
        cancel
    }

    fn show_item(&self, item: &Item, network: &Network, id: &str) {
        let joining = self.joining.borrow();
        let busy = joining.as_deref() == Some(id) || network.link == Link::Joining;
        item.row.set_icon(bars(network));
        item.row.set_detail(&about(network, busy));
        item.spinner.set_visible(busy);
        let own = joining.as_deref() == Some(id) && self.stopping.borrow().is_some();
        if own || joining.as_deref() != Some(id) {
            item.cancel.set_visible(own);
            item.cancel.set_sensitive(own);
        }
        item.more.set_visible(network.known.is_some());
        // A known 802.1X network has all it needs, whoever set it up.
        let can = network.known.is_some() || network.security.can_be_joined();
        item.act.set_visible(can && !busy);
        item.act.set_sensitive(joining.is_none());
        let (word, variant) = match network.link {
            Link::On => ("Disconnect", Variant::Ghost),
            _ => ("Connect", Variant::Outline),
        };
        if let Some(label) = item.act.child().and_then(|content| content.last_child())
            && let Ok(label) = label.downcast::<gtk::Label>()
            && (label.text() != word || !item.act.has_css_class("small"))
        {
            label.set_text(word);
            ui::dress(&item.act, variant, Size::Small);
        }
        ui::speak(&item.act, &format!("{word}: {}", network.name));
    }

    fn show_wired(self: &Rc<Self>, wired: &[Wired]) {
        self.wired.set_visible(!wired.is_empty());
        if *self.wired_shown.borrow() == wired {
            return;
        }
        ui::clear(&self.wired_list);
        for port in wired {
            let about = match port.link {
                Link::On if port.speed > 0 => format!("Connected, {}", speed(port.speed)),
                Link::On => "Connected".to_owned(),
                Link::Joining => "Connecting".to_owned(),
                Link::Off if port.cable => "Not connected".to_owned(),
                Link::Off => "No cable".to_owned(),
            };
            let mut row = Row::new(&port.name, &about).with_icon("lucide-ethernet-port-symbolic");
            if port.link == Link::On {
                let more = ui::icon_button(
                    "lucide-settings-symbolic",
                    &format!("Details of {}", port.name),
                );
                let (this, port) = (Rc::downgrade(self), port.clone());
                more.connect_clicked(move |_| {
                    if let Some(this) = this.upgrade() {
                        this.show_wired_details(&port);
                    }
                });
                row = row.with(&more);
            }
            if port.cable {
                let on = port.link == Link::Off;
                let (word, variant) = match on {
                    true => ("Connect", Variant::Outline),
                    false => ("Disconnect", Variant::Ghost),
                };
                let act = ui::button(word, variant);
                ui::dress(&act, variant, Size::Small);
                ui::speak(&act, &format!("{word}: {}", port.name));
                let (this, port) = (Rc::downgrade(self), port.clone());
                act.connect_clicked(move |button| {
                    ui::set_busy(button, true);
                    if let Some(this) = this.upgrade() {
                        let (port, button) = (port.clone(), button.clone());
                        this.ask(
                            move |manager| manager.set_wired(&port, on),
                            move |_, _| ui::set_busy(&button, false),
                        );
                    }
                });
                row = row.with(&act);
            }
            self.wired_list.append(row.root());
        }
        *self.wired_shown.borrow_mut() = wired.to_vec();
    }

    /// Asks NetworkManager for something, then runs `after`; what didn't work is a toast.
    fn ask(
        self: &Rc<Self>,
        work: impl FnOnce(&Manager) -> Result<(), Error> + Send + 'static,
        after: impl FnOnce(&Rc<Self>, bool) + 'static,
    ) {
        let Some(manager) = self.manager.borrow().clone() else {
            return;
        };
        let this = self.clone();
        glib::spawn_future_local(async move {
            let done = away(move || work(&manager)).await;
            if let Some(Err(error)) = &done {
                this.toasts.show(&error.to_string(), Tone::Bad);
            }
            after(&this, matches!(done, Some(Ok(()))));
        });
    }

    fn set_wifi(self: &Rc<Self>, on: bool) {
        self.ask(
            move |manager| manager.set_wifi(on),
            move |this, done| {
                if !done {
                    this.on.show(!on);
                }
            },
        );
    }

    /// Looks for networks, if Wi-Fi is on. A failure to is no news to the person.
    fn scan(self: &Rc<Self>) {
        let manager = self.manager.borrow().clone();
        let wifi = self.now.borrow().wifi.clone();
        if let (Some(manager), Some(wifi)) = (manager, wifi.filter(|wifi| wifi.ready)) {
            glib::spawn_future_local(away(move || manager.scan(&wifi)));
        }
    }

    /// Turns the button to look into a wait, until a scan ended or long enough passed.
    fn set_looking(self: &Rc<Self>, looking: bool) {
        self.looking.set(looking);
        self.look.set_sensitive(!looking);
        if looking {
            let this = Rc::downgrade(self);
            glib::timeout_add_seconds_local_once(8, move || {
                if let Some(this) = this.upgrade()
                    && this.looking.get()
                {
                    this.set_looking(false);
                }
            });
        }
    }

    fn open_portal(&self) {
        let page = self.now.borrow().portal.clone();
        let nothing = gio::AppLaunchContext::NONE;
        if let Err(error) = gio::AppInfo::launch_default_for_uri(&page, nothing) {
            self.toasts.show(&error.to_string(), Tone::Bad);
        }
    }

    fn found(&self, id: &str) -> Option<(Wifi, Network)> {
        let wifi = self.now.borrow().wifi.clone()?;
        let network = wifi
            .networks
            .iter()
            .find(|network| network.id() == id)?
            .clone();
        Some((wifi, network))
    }

    fn pressed(self: &Rc<Self>, id: &str) {
        let Some((wifi, network)) = self.found(id) else {
            return;
        };
        if network.link == Link::On {
            self.ask(move |manager| manager.leave(&wifi), |_, _| {});
        } else if network.known.is_none() && network.security.wants_password() {
            self.ask_password(id, &network, None);
        } else {
            self.join(id);
        }
    }

    fn set_joining(self: &Rc<Self>, id: Option<String>) {
        *self.joining.borrow_mut() = id;
        let wifi = self.now.borrow().wifi.clone();
        if let Some(wifi) = wifi {
            self.show_wifi(&wifi);
        }
    }

    /// Joins a network that needs no password, or whose password is kept.
    fn join(self: &Rc<Self>, id: &str) {
        let (this, id) = (self.clone(), id.to_owned());
        glib::spawn_future_local(async move {
            let stop = this.stop();
            let joined = this.joined(&id, None, stop).await;
            let stopped = this.stopping.take().is_none();
            let Err(why) = joined else { return };
            if stopped {
                return;
            }
            let found = this.found(&id).map(|(_, network)| network);
            match (found, asks_again(&why)) {
                (Some(network), Some(wrong)) if network.security.wants_password() => {
                    this.ask_password(&id, &network, Some(wrong));
                }
                _ => this.toasts.show(&why.to_string(), Tone::Bad),
            }
        });
    }

    async fn joined(
        self: &Rc<Self>,
        id: &str,
        password: Option<Secret>,
        stop: Stop,
    ) -> Result<(), NotJoined> {
        let Some((wifi, network)) = self.found(id) else {
            return Err(NotJoined::NotFound);
        };
        self.joining(id, move |manager| {
            manager.join(&wifi, &network, password.as_ref(), &stop)
        })
        .await
    }

    /// Joins what `id` names with `join`. The program doesn't end before that has: a connection
    /// that is only half tried would stay.
    async fn joining(
        self: &Rc<Self>,
        id: &str,
        join: impl FnOnce(&Manager) -> Result<(), NotJoined> + Send + 'static,
    ) -> Result<(), NotJoined> {
        let Some(manager) = self.manager.borrow().clone() else {
            return Err(NotJoined::Stopped);
        };
        let _running = gio::Application::default().map(|app| app.hold());
        self.set_joining(Some(id.to_owned()));
        let joined = away(move || join(&manager)).await;
        self.set_joining(None);
        joined.unwrap_or(Err(NotJoined::Stopped))
    }

    /// For a join that no dialog is open for: the button in its row stops it.
    fn stop(&self) -> Stop {
        let (stopper, stop) = stopper();
        *self.stopping.borrow_mut() = Some(stopper);
        stop
    }

    /// Joins a saved network that isn't seen, whose buttons are `act` and `cancel`.
    fn join_away(self: &Rc<Self>, known: &Known, act: &gtk::Button, cancel: &gtk::Button) {
        if self.joining.borrow().is_some() {
            return;
        }
        ui::set_busy(act, true);
        cancel.set_visible(true);
        cancel.set_sensitive(true);
        let (this, known) = (self.clone(), known.clone());
        let (act, cancel) = (act.clone(), cancel.clone());
        glib::spawn_future_local(async move {
            let stop = this.stop();
            let joined = this.joined_away(&known, None, stop).await;
            ui::set_busy(&act, false);
            cancel.set_visible(false);
            let stopped = this.stopping.take().is_none();
            let Err(why) = joined else { return };
            if stopped {
                return;
            }
            match asks_again(&why).filter(|_| known.security.wants_password()) {
                Some(wrong) => this.ask_password_away(&known, wrong),
                None => this.toasts.show(&why.to_string(), Tone::Bad),
            }
        });
    }

    async fn joined_away(
        self: &Rc<Self>,
        known: &Known,
        password: Option<Secret>,
        stop: Stop,
    ) -> Result<(), NotJoined> {
        let Some(wifi) = self.now.borrow().wifi.clone() else {
            return Err(NotJoined::NotFound);
        };
        let tried = known.clone();
        self.joining(&known.id(), move |manager| {
            manager.join_known(&wifi, &tried, password.as_ref(), &stop)
        })
        .await
    }

    fn ask_password_away(self: &Rc<Self>, known: &Known, wrong: &str) {
        let (name, security, known) = (&known.name, known.security, known.clone());
        self.ask_for(name, security, Some(wrong), move |this, password, stop| {
            let known = known.clone();
            async move { this.joined_away(&known, Some(password), stop).await }
        });
    }

    /// Asks for a network's password and joins it; stays open until that worked.
    fn ask_password(self: &Rc<Self>, id: &str, network: &Network, wrong: Option<&str>) {
        let id = id.to_owned();
        let (name, security) = (&network.name, network.security);
        self.ask_for(name, security, wrong, move |this, password, stop| {
            let id = id.clone();
            async move { this.joined(&id, Some(password), stop).await }
        });
    }

    fn ask_for<Try: Future<Output = Result<(), NotJoined>> + 'static>(
        self: &Rc<Self>,
        name: &str,
        security: Security,
        wrong: Option<&str>,
        join: impl Fn(Rc<Self>, Secret, Stop) -> Try + 'static,
    ) {
        let Some(parent) = window_of(self.root()) else {
            return;
        };
        let dialog = Dialog::new(&parent, &format!("Join {name}"), "");
        let field = password_field();
        field.1.set_error(wrong);
        dialog.body().append(field.1.root());
        self.fill_in(
            &dialog,
            field,
            move |password| security.takes(password),
            join,
        );
    }

    /// The buttons of a dialog that joins, and what they do: `ready` says whether what is filled
    /// in can do, `join` tries it, until the dialog is closed.
    fn fill_in<Try: Future<Output = Result<(), NotJoined>> + 'static>(
        self: &Rc<Self>,
        dialog: &Dialog,
        (entry, field): (gtk::PasswordEntry, Field),
        ready: impl Fn(&str) -> bool + 'static,
        join: impl Fn(Rc<Self>, Secret, Stop) -> Try + 'static,
    ) {
        dialog.add_cancel("Cancel");
        let connect = dialog.add_action("Connect", Variant::Solid);
        let field = Rc::new(field);
        connect.set_sensitive(ready(&entry.text()));
        // Weak, here and where a caller listens: what the fields hold each other by would keep
        // them, and what was typed, after the dialog.
        let (button, shown) = (connect.downgrade(), Rc::downgrade(&field));
        entry.connect_changed(move |entry| {
            if let (Some(button), Some(field)) = (button.upgrade(), shown.upgrade()) {
                button.set_sensitive(ready(&entry.text()));
                field.set_error(None);
            }
        });
        // Neither what was typed nor the join outlasts the dialog, however it goes: with its
        // parent, no close is requested.
        let wanted = Rc::new(RefCell::new(None));
        let (typed, joining) = (entry.clone(), wanted.clone());
        let gone = move || {
            typed.set_text("");
            joining.take();
        };
        let closed = gone.clone();
        dialog.window().connect_close_request(move |_| {
            closed();
            glib::Propagation::Proceed
        });
        dialog.window().connect_destroy(move |_| gone());
        let (this, window) = (Rc::downgrade(self), dialog.window().clone());
        let window = window.downgrade();
        connect.connect_clicked(move |button| {
            let Some(this) = this.upgrade() else { return };
            let (stopper, stop) = stopper();
            wanted.replace(Some(stopper));
            let tried = join(this.clone(), Secret::new(entry.text()), stop);
            ui::set_busy(button, true);
            entry.set_sensitive(false);
            let (button, entry, field) = (button.clone(), entry.clone(), field.clone());
            let window = window.clone();
            glib::spawn_future_local(async move {
                let joined = tried.await;
                let open = window.upgrade().filter(|window| window.is_visible());
                match (joined, open) {
                    (Ok(()), Some(window)) => window.close(),
                    (Ok(()), None) => {}
                    (Err(why), Some(_)) => {
                        ui::set_busy(&button, false);
                        entry.set_sensitive(true);
                        field.set_error(Some(&why.to_string()));
                        entry.grab_focus();
                    }
                    (Err(NotJoined::Stopped), None) => {}
                    // Closed in the meantime.
                    (Err(why), None) => this.toasts.show(&why.to_string(), Tone::Bad),
                }
            });
        });
        dialog.present();
    }

    fn ask_hidden(self: &Rc<Self>) {
        let Some(parent) = window_of(self.root()) else {
            return;
        };
        let dialog = Dialog::new(
            &parent,
            "Join a hidden network",
            "One that doesn't tell its name: type it exactly as it is.",
        );
        let name = ui::input("");
        name.set_activates_default(true);
        dialog.body().append(Field::new("Name", &name).root());
        let security = Rc::new(Select::new("Security"));
        security.set_choices(&[
            ("password", "Password (WPA2 or WPA3)"),
            ("wpa3", "Password (only WPA3)"),
            ("open", "None"),
        ]);
        security.choose(Some("password"));
        dialog
            .body()
            .append(Field::new("Security", security.root()).root());
        let (entry, field) = password_field();
        dialog.body().append(field.root());
        let chosen = {
            let security = security.clone();
            move || match security.chosen().as_deref() {
                Some("open") => Security::Open,
                Some("wpa3") => Security::Wpa3,
                _ => Security::Password,
            }
        };
        // Any of the three makes it complete.
        let password = entry.downgrade();
        name.connect_changed(move |_| {
            if let Some(password) = password.upgrade() {
                password.emit_by_name::<()>("changed", &[]);
            }
        });
        let (password, shown) = (entry.downgrade(), field.root().downgrade());
        security.connect_chosen(move |id| {
            let (Some(password), Some(shown)) = (password.upgrade(), shown.upgrade()) else {
                return;
            };
            shown.set_visible(id != "open");
            if id == "open" {
                password.set_text("");
            }
            password.emit_by_name::<()>("changed", &[]);
        });
        let (typed, checked) = (name.clone(), chosen.clone());
        self.fill_in(
            &dialog,
            (entry, field),
            // An SSID has at most 32 bytes.
            move |password| (1..=32).contains(&typed.text().len()) && checked().takes(password),
            move |this, password, stop| {
                let (name, security) = (name.text().to_string(), chosen());
                async move {
                    let Some(wifi) = this.now.borrow().wifi.clone() else {
                        return Err(NotJoined::NotFound);
                    };
                    let password = security.wants_password().then_some(password);
                    this.joining("hidden", move |manager| {
                        manager.join_hidden(&wifi, &name, security, password.as_ref(), &stop)
                    })
                    .await
                }
            },
        );
    }

    fn forget(self: &Rc<Self>, known: Known) {
        self.ask(move |manager| manager.forget(&known), |_, _| {});
    }

    fn show_details(self: &Rc<Self>, id: &str) {
        let (Some(parent), Some((_, network))) = (window_of(self.root()), self.found(id)) else {
            return;
        };
        let Some(known) = network.known.clone() else {
            return;
        };
        let dialog = Dialog::new(&parent, &network.name, "");
        let list = ui::list();
        let (this, kept) = (Rc::downgrade(self), known.clone());
        let by_itself = Switch::new(move |by_itself| {
            if let Some(this) = this.upgrade() {
                let kept = kept.clone();
                this.ask(
                    move |manager| manager.set_by_itself(&kept, by_itself),
                    |_, _| {},
                );
            }
        });
        by_itself.show(known.by_itself);
        list.append(
            Row::new("Connect by itself", "Whenever it's in range")
                .with(by_itself.widget())
                .root(),
        );
        add_fact(&list, "Security", security_name(network.security));
        add_address(&list, &network.address);
        dialog.body().append(&list);
        let forget = dialog.add_action("Forget", Variant::Destructive);
        let (this, window) = (Rc::downgrade(self), dialog.window().downgrade());
        forget.connect_clicked(move |_| {
            if let Some(window) = window.upgrade() {
                window.close();
            }
            if let Some(this) = this.upgrade() {
                this.forget(known.clone());
            }
        });
        dialog.add_cancel("Close").grab_focus();
        dialog.present();
    }

    fn show_wired_details(&self, port: &Wired) {
        let Some(parent) = window_of(self.root()) else {
            return;
        };
        let dialog = Dialog::new(&parent, &port.name, "");
        let list = ui::list();
        if port.speed > 0 {
            add_fact(&list, "Speed", &speed(port.speed));
        }
        add_address(&list, &port.address);
        dialog.body().append(&list);
        dialog.add_cancel("Close");
        dialog.present();
    }
}

fn show_missing(list: &Weak<NetworkList>, error: &Error) {
    if let Some(list) = list.upgrade() {
        list.show_error(error);
    }
}

/// What to say with the question for a password, where another may help.
pub(crate) fn asks_again(why: &NotJoined) -> Option<&'static str> {
    match why {
        NotJoined::Password => Some("The network didn't accept the saved password."),
        // How WPA3 answers a wrong one: not at all.
        NotJoined::TooSlow => Some(
            "The network didn't answer in time. If its password was changed, type the new one.",
        ),
        _ => None,
    }
}

fn password_field() -> (gtk::PasswordEntry, Field) {
    let entry = ui::password("Password");
    entry.set_activates_default(true);
    let field = Field::new("Password", &entry);
    (entry, field)
}

fn add_fact(list: &gtk::Box, name: &str, fact: &str) {
    let fact = ui::code(fact);
    fact.set_halign(Align::End);
    list.append(Row::new(name, "").with(&fact).root());
}

fn add_address(list: &gtk::Box, address: &Address) {
    if address.address.is_empty() {
        return;
    }
    add_fact(list, "Address", &address.address);
    if !address.router.is_empty() {
        add_fact(list, "Router", &address.router);
    }
    if !address.names.is_empty() {
        add_fact(list, "DNS", &address.names.join(", "));
    }
}

/// The network that Wi-Fi is connected to.
fn used(wifi: &Wifi) -> Option<&Network> {
    wifi.networks
        .iter()
        .find(|network| network.link == Link::On)
}

pub(crate) fn bars(network: &Network) -> &'static str {
    match network.bars() {
        1 => "lucide-wifi-zero-symbolic",
        2 => "lucide-wifi-low-symbolic",
        3 => "lucide-wifi-high-symbolic",
        _ => "lucide-wifi-symbolic",
    }
}

pub(crate) fn about(network: &Network, busy: bool) -> String {
    let state = match (busy, network.link, &network.known) {
        (true, ..) => return "Connecting".into(),
        (_, Link::On, _) => "Connected",
        (_, _, Some(_)) => "Saved",
        _ => "",
    };
    let security = match network.security {
        Security::Open => "Open: others nearby can read what isn't encrypted",
        Security::Enterprise if network.known.is_none() => {
            "Wants a user name or a certificate (802.1X), which can't be set up here yet"
        }
        Security::Wep => "WEP, which no longer protects anything and can't be joined",
        _ if state.is_empty() => security_name(network.security),
        _ => "",
    };
    [state, security]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(". ")
}

fn security_name(security: Security) -> &'static str {
    match security {
        Security::Open => "None",
        Security::Encrypted => "Encrypted, no password",
        Security::Password => "Password",
        Security::Wpa3 => "Password (WPA3)",
        Security::Enterprise => "802.1X",
        Security::Wep => "WEP",
    }
}

fn speed(mbits: u32) -> String {
    match mbits {
        1000.. if mbits.is_multiple_of(1000) => format!("{} Gbit/s", mbits / 1000),
        1000.. => format!("{:.1} Gbit/s", f64::from(mbits) / 1000.0),
        _ => format!("{mbits} Mbit/s"),
    }
}
