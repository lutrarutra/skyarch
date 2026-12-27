//! The bar's end: how the network, Bluetooth, sound and battery stand, whether something listens to a
//! microphone, the icons of background apps, and the bell with the notifications.
//!
//! There is one [`Status`] for the shell. It follows the services and the apps (`skyarch-tray`) by what
//! they tell, polls none, and makes one list of [`Entry`]s of it, which each bar's [`Area`] shows. What
//! comes where is decided in one place, [`order`]. Each part is on its own (`parts`), knows no other, and
//! has a stable name, which is its class in the style (`status.css`).
//!
//! A press opens a panel at the icon (`panel`): a part's from `skyarch-settings`, an app's menu drawn in
//! skyarch's look (`menu`), or what is behind the arrow. The panel is a surface of its own named
//! `skyarch-panel`, and so one of skyarch's own to skyarchd: it lets no agent click or type there, and
//! paints it over in the pictures that models get. What stands in the bar itself is seen by agents: it
//! says how things are, and never what a network or a device is called.

mod apps;
mod area;
mod entry;
mod fit;
mod kept;
mod look;
mod menu;
mod panel;
mod parts;
mod volume;

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Instant;

use gtk::prelude::*;
use gtk::{gio, glib};
use skyarch_system::bluetooth::{self, Bluetooth};
use skyarch_system::network::{self, Glance};
use skyarch_system::power::{self, Power};
use skyarch_system::sound::{Server, Sound};
use skyarch_tray::{Item, Key, Tray};

pub use self::area::Area;
use self::entry::{Entry, Id};
use self::volume::Volume;
use crate::notes::{Bell, Notes};
use crate::tasks::Tasks;

/// What the services last said; none of one that isn't there.
#[derive(Debug, Default)]
struct Readings {
    network: Option<Glance>,
    bluetooth: Option<Bluetooth>,
    sound: Option<Sound>,
    power: Option<Power>,
    bell: Bell,
}

/// What stands at the bar's end, from its start to its end: first the apps, then the system's parts. This
/// is the one place that says so.
fn order(apps: Vec<Entry>, now: &Readings) -> Vec<Entry> {
    let sound = now.sound.as_ref();
    let own = [
        sound.and_then(parts::microphone),
        now.network.and_then(parts::network),
        now.bluetooth.as_ref().and_then(parts::bluetooth),
        sound.and_then(parts::sound),
        now.power.as_ref().and_then(parts::battery),
        parts::notifications(now.bell),
    ];
    apps.into_iter().chain(own.into_iter().flatten()).collect()
}

/// What all bars show at their ends.
pub struct Status {
    tasks: Rc<Tasks>,
    notes: Rc<Notes>,
    tray: Tray,
    now: RefCell<Readings>,
    items: RefCell<Vec<Item>>,
    pins: RefCell<Vec<String>>,
    seen: RefCell<apps::Seen>,
    /// Counts the waits for an app that may come forward again: only the last one counts.
    waits: Cell<u64>,
    volume: Rc<Volume>,
    entries: RefCell<Vec<Entry>>,
    areas: RefCell<Vec<Weak<Area>>>,
}

impl Status {
    pub fn new(tasks: &Rc<Tasks>, notes: &Rc<Notes>) -> Rc<Status> {
        let (sender, items) = async_channel::bounded(1);
        let server = Server::session();
        let status = Rc::new(Status {
            tasks: tasks.clone(),
            notes: notes.clone(),
            tray: Tray::start(sender),
            now: RefCell::default(),
            items: RefCell::default(),
            pins: RefCell::new(kept::load()),
            seen: RefCell::default(),
            waits: Cell::new(0),
            volume: Volume::new(server.clone()),
            entries: RefCell::default(),
            areas: RefCell::default(),
        });
        status.follow(items, |status, items| {
            status.seen.borrow_mut().follow(&items);
            *status.items.borrow_mut() = items;
        });
        status.follow(server.watch(), |status, sound| {
            let sound = sound.ok();
            status.volume.follow(sound.as_ref());
            status.now.borrow_mut().sound = sound;
        });
        let rings = Rc::downgrade(&status);
        notes.connect_changed(move || {
            let Some(status) = rings.upgrade() else {
                return;
            };
            status.now.borrow_mut().bell = status.notes.bell();
            status.refresh();
            for area in status.areas() {
                area.notes_changed();
            }
        });
        status.follow_system();
        status.follow_scheme();
        status
    }

    /// Takes in what `heard` gives, and shows it.
    fn follow<T: 'static>(
        self: &Rc<Self>,
        heard: async_channel::Receiver<T>,
        take: impl Fn(&Rc<Status>, T) + 'static,
    ) {
        let status = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(now) = heard.recv().await {
                let Some(status) = status.upgrade() else {
                    return;
                };
                take(&status, now);
                status.refresh();
            }
        });
    }

    /// Follows the services on the system bus, over one connection.
    fn follow_system(self: &Rc<Self>) {
        let status = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let opened = gio::spawn_blocking(|| {
                let bus = zbus::blocking::Connection::system()?;
                Ok::<_, zbus::Error>((
                    network::Manager::new(bus.clone()).glances(),
                    bluetooth::Manager::new(bus.clone()).watch(),
                    power::Manager::new(bus).watch(),
                ))
            });
            let (networks, devices, power) = match opened.await {
                Ok(Ok(opened)) => opened,
                Ok(Err(error)) => {
                    eprintln!("skyarch-shell: how the system stands isn't known: {error}");
                    return;
                }
                Err(_) => return,
            };
            let Some(status) = status.upgrade() else {
                return;
            };
            status.follow(networks, |status, now| {
                status.now.borrow_mut().network = now.ok();
            });
            status.follow(devices, |status, now| {
                status.now.borrow_mut().bluetooth = now.ok();
            });
            status.follow(power, |status, now| {
                status.now.borrow_mut().power = Some(now);
            });
        });
    }

    /// An app's picture is made for the bar's colour.
    fn follow_scheme(self: &Rc<Self>) {
        const PROPERTY: &str = "gtk-interface-color-scheme";
        let Some(settings) = gtk::Settings::default() else {
            return;
        };
        if settings.find_property(PROPERTY).is_none() {
            return;
        }
        let status = Rc::downgrade(self);
        settings.connect_notify_local(Some(PROPERTY), move |_, _| {
            if let Some(status) = status.upgrade() {
                for area in status.areas() {
                    area.redraw();
                }
            }
        });
    }

    fn areas(&self) -> Vec<Rc<Area>> {
        let mut areas = self.areas.borrow_mut();
        areas.retain(|area| area.strong_count() > 0);
        areas.iter().filter_map(Weak::upgrade).collect()
    }

    fn join(&self, area: &Rc<Area>) {
        self.areas.borrow_mut().push(Rc::downgrade(area));
        area.show(&self.entries.borrow());
    }

    /// Makes the entries of what is known now, and shows them where they differ.
    fn refresh(self: &Rc<Self>) {
        let now = Instant::now();
        let entries = {
            let (items, seen, pins) = (self.items.borrow(), self.seen.borrow(), self.pins.borrow());
            let apps = items
                .iter()
                .map(|item| apps::entry(item, pins.contains(&item.id), seen.wants(item, now)));
            if let Some(left) = seen.next(&items, now) {
                let (status, wait) = (Rc::downgrade(self), self.waits.get() + 1);
                self.waits.set(wait);
                glib::timeout_add_local_once(left, move || {
                    if let Some(status) = status.upgrade().filter(|it| it.waits.get() == wait) {
                        status.refresh();
                    }
                });
            }
            order(apps.collect(), &self.now.borrow())
        };
        if self.entries.replace(entries.clone()) != entries {
            for area in self.areas() {
                area.show(&entries);
            }
        }
    }

    fn entries(&self) -> Vec<Entry> {
        self.entries.borrow().clone()
    }

    fn item(&self, key: Key) -> Option<Item> {
        let items = self.items.borrow();
        items.iter().find(|item| item.key == key).cloned()
    }

    fn is_pinned(&self, item: &Item) -> bool {
        self.pins.borrow().contains(&item.id)
    }

    fn set_pinned(self: &Rc<Self>, item: &Item, pinned: bool) {
        let pins = kept::with(&self.pins.borrow(), &item.id, pinned);
        if let Err(error) = kept::save(&pins) {
            eprintln!("skyarch-shell: saving which background apps are in the bar: {error}");
        }
        *self.pins.borrow_mut() = pins;
        self.refresh();
    }

    /// The person saw to an app's icon.
    fn seen_to(self: &Rc<Self>, id: Id) {
        if let Id::App(key) = id {
            self.seen.borrow_mut().mark(key, Instant::now());
            self.refresh();
        }
    }
}

#[cfg(test)]
mod tests {
    use skyarch_system::network::By;
    use skyarch_system::sound::Sound;

    use super::*;

    #[test]
    fn a_computer_shows_only_what_it_has() {
        assert_eq!(order(Vec::new(), &Readings::default()), []);
        let now = Readings {
            bell: Bell::default(),
            network: Some(Glance {
                by: By::Cable,
                ..Glance::default()
            }),
            bluetooth: Some(Bluetooth::default()),
            sound: Some(Sound {
                listening: vec!["x".into()],
                ..Sound::default()
            }),
            power: Some(Power::default()),
        };
        let names: Vec<_> = order(Vec::new(), &now)
            .iter()
            .map(|entry| entry.id.class())
            .collect();
        assert_eq!(names, [parts::MICROPHONE, parts::NETWORK]);
    }

    #[test]
    fn the_looks_name_every_part() {
        let style = include_str!("status.css");
        for class in [
            parts::MICROPHONE,
            parts::NETWORK,
            parts::BLUETOOTH,
            parts::SOUND,
            parts::BATTERY,
            parts::NOTIFICATIONS,
            "background-app",
            "arrow",
        ] {
            assert!(style.contains(&format!(".status-entry.{class}")), "{class}");
        }
    }
}
