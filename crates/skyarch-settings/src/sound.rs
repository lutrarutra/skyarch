//! Sound: which output and which microphone, how loud, and whether the microphone hears.

use std::cell::{Cell, RefCell};
use std::pin::Pin;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Orientation, glib};
use skyarch_system::Error;
use skyarch_system::sound::{Device, Kind, Server, Sound};
use skyarch_ui::{self as ui, Row, Select, Size, Toasts, Tone, Variant};

use crate::pieces::{Following, Percent, Place, away, follow, keep, tried};

/// The page. Keep it for as long as its [`root`](Self::root) is shown.
#[derive(Debug)]
pub struct SoundPage {
    place: Place,
    output: Side,
    microphone: Side,
    test: gtk::Button,
    level: gtk::LevelBar,
    level_row: gtk::Box,
    measuring: RefCell<Option<Following>>,
    following: RefCell<Option<Following>>,
}

/// The outputs, or the microphones.
#[derive(Debug)]
struct Side {
    server: Server,
    toasts: Toasts,
    list: gtk::Box,
    none: gtk::Box,
    select: Select,
    choices: RefCell<Vec<(String, String)>>,
    loudness: Loudness,
    /// The one in use.
    now: RefCell<Option<Device>>,
    all: Rc<RefCell<Vec<Device>>>,
}

/// The volume of what is in use, with its button to mute it.
#[derive(Debug)]
pub(crate) struct Loudness {
    root: gtk::Box,
    kind: Kind,
    mute: gtk::Button,
    muted: Cell<Option<bool>>,
    volume: Rc<Percent>,
    now: Rc<RefCell<Option<Device>>>,
    all: RefCell<Vec<Device>>,
}

impl SoundPage {
    pub fn new(toasts: &Toasts) -> Rc<SoundPage> {
        let server = Server::session();
        let page = gtk::Box::new(Orientation::Vertical, 12);
        let output = Side::new(&server, toasts, Kind::Output);
        page.append(&ui::heading("Output"));
        page.append(&output.none);
        page.append(&output.list);
        let microphone = Side::new(&server, toasts, Kind::Microphone);
        page.append(&ui::heading("Microphone"));
        page.append(&microphone.none);
        page.append(&microphone.list);

        let level = ui::meter("Microphone level");
        level.set_visible(false);
        let test = ui::button("Test", Variant::Outline);
        ui::dress(&test, Variant::Outline, Size::Small);
        let row = Row::new("Test the microphone", "Shows how loud it hears you")
            .with(&test)
            .under(&level);
        microphone.list.append(row.root());

        let this = Rc::new(SoundPage {
            place: Place::new(&page),
            output,
            microphone,
            test,
            level,
            level_row: row.root().clone(),
            measuring: RefCell::default(),
            following: RefCell::default(),
        });
        let asked = Rc::downgrade(&this);
        this.test.connect_clicked(move |_| {
            if let Some(this) = asked.upgrade() {
                let measuring = this.measuring.borrow().is_some();
                this.measure(!measuring);
            }
        });
        // A microphone is never open for a page nobody sees.
        let gone = Rc::downgrade(&this);
        this.place.root().connect_unmap(move |_| {
            if let Some(this) = gone.upgrade() {
                this.measure(false);
            }
        });
        let following = follow(&this, server.watch(), |this, now| this.show(now));
        *this.following.borrow_mut() = Some(following);
        this
    }

    pub fn root(&self) -> &gtk::Widget {
        self.place.root()
    }

    fn show(self: &Rc<Self>, now: Result<Sound, Error>) {
        let sound = match now {
            Ok(sound) => sound,
            Err(error) => {
                self.measure(false);
                self.place.show_error("lucide-volume-x-symbolic", &error);
                return;
            }
        };
        let before = self.microphone.now.borrow().clone().map(|one| one.id);
        self.output.show(sound.outputs);
        self.microphone.show(sound.microphones);
        let now = self.microphone.now.borrow().clone();
        self.level_row.set_visible(now.is_some());
        if before != now.map(|one| one.id) {
            self.measure(false);
        }
        self.place.show_page();
    }

    /// Opens the microphone to show its level, or closes it.
    fn measure(self: &Rc<Self>, on: bool) {
        self.measuring.take();
        self.level.set_value(0.0);
        self.level.set_visible(on);
        if let Some(word) = self.test.child().and_then(|content| content.last_child())
            && let Ok(word) = word.downcast::<gtk::Label>()
        {
            word.set_text(if on { "Stop" } else { "Test" });
        }
        let Some(microphone) = self.microphone.now.borrow().clone().filter(|_| on) else {
            return;
        };
        let (this, server) = (Rc::downgrade(self), self.microphone.server.clone());
        *self.measuring.borrow_mut() = Some(keep(async move {
            let opened = away(move || server.meter(&microphone)).await;
            let meter = match opened {
                Some(Ok(meter)) => meter,
                opened => {
                    if let Some(this) = this.upgrade() {
                        if let Some(Err(error)) = opened {
                            this.microphone.toasts.show(&error.to_string(), Tone::Bad);
                        }
                        // Not from within what it would end.
                        glib::idle_add_local_once(move || this.measure(false));
                    }
                    return;
                }
            };
            let mut shown = 0.0;
            while let Ok(level) = meter.levels.recv().await {
                let Some(this) = this.upgrade() else { return };
                // On a scale like the ear's, and falling slowly enough to be seen.
                shown = f64::from(level.cbrt()).max(shown * 0.8);
                this.level.set_value(shown);
            }
        }));
    }
}

type Work = Box<dyn FnOnce(&Server) -> Result<(), Error> + Send>;

/// Asks the sound server for something; what didn't work is a toast.
fn asker(server: &Server, toasts: &Toasts) -> impl Fn(Work) -> Asked + Clone + 'static {
    let (server, toasts) = (server.clone(), toasts.clone());
    move |work: Work| {
        let server = server.clone();
        Box::pin(tried(toasts.clone(), move || work(&server)))
    }
}

type Asked = Pin<Box<dyn Future<Output = bool>>>;

/// A device's name, with what of it is in use.
pub(crate) fn named(device: &Device) -> String {
    match device.port.is_empty() {
        true => device.name.clone(),
        false => format!("{}: {}", device.name, device.port),
    }
}

impl Loudness {
    pub fn new(server: &Server, toasts: &Toasts, kind: Kind, spoken: &str) -> Loudness {
        let now: Rc<RefCell<Option<Device>>> = Rc::default();
        let ask = asker(server, toasts);
        let (asking, device) = (ask.clone(), now.clone());
        let moved = RefCell::new(None);
        let volume = Percent::new(spoken, 0, move |to, first| {
            if first {
                *moved.borrow_mut() = device.borrow().clone();
            }
            let (asking, device) = (asking.clone(), moved.borrow().clone());
            async move {
                let Some(device) = device else { return false };
                asking(Box::new(move |server| {
                    server.set_volume(&device, to)?;
                    // Whoever turns it up wants to hear it.
                    match device.muted && to > 0 {
                        true => server.set_muted(&device, false),
                        false => Ok(()),
                    }
                }))
                .await
            }
        });
        let mute = ui::icon_button("lucide-volume-2-symbolic", "Mute");
        let device = now.clone();
        mute.connect_clicked(move |_| {
            if let Some(device) = device.borrow().clone() {
                let muted = !device.muted;
                glib::spawn_future_local(ask(Box::new(move |server| {
                    server.set_muted(&device, muted)
                })));
            }
        });
        let root = gtk::Box::new(Orientation::Horizontal, 8);
        root.append(&mute);
        volume.root().set_hexpand(true);
        root.append(volume.root());
        Loudness {
            root,
            kind,
            mute,
            muted: Cell::new(None),
            volume,
            now,
            all: RefCell::default(),
        }
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// Shows the one in use of `devices`, and gives them back with the balance they had before they
    /// were silent, and the one in use.
    pub fn show(&self, mut devices: Vec<Device>) -> (Vec<Device>, Option<Device>) {
        for device in &mut devices {
            for before in self.all.borrow().iter() {
                device.keep_balance(before);
            }
        }
        // Without a default the server takes any; so does the page.
        let now = devices
            .iter()
            .find(|one| one.default)
            .or(devices.first())
            .cloned();
        if let Some(now) = &now {
            self.volume.show(now.percent);
            if self.muted.replace(Some(now.muted)) != Some(now.muted) {
                let (icon, spoken) = match (self.kind, now.muted) {
                    (Kind::Output, false) => ("lucide-volume-2-symbolic", "Mute"),
                    (Kind::Output, true) => ("lucide-volume-x-symbolic", "Unmute"),
                    (Kind::Microphone, false) => ("lucide-mic-symbolic", "Mute the microphone"),
                    (Kind::Microphone, true) => {
                        ("lucide-mic-off-symbolic", "Unmute the microphone")
                    }
                };
                self.mute.set_child(Some(&ui::icon(icon)));
                self.mute.set_tooltip_text(Some(spoken));
                ui::speak(&self.mute, spoken);
                self.volume
                    .root()
                    .set_opacity(if now.muted { 0.5 } else { 1.0 });
            }
        }
        self.now.borrow_mut().clone_from(&now);
        self.all.borrow_mut().clone_from(&devices);
        (devices, now)
    }
}

impl Side {
    fn new(server: &Server, toasts: &Toasts, kind: Kind) -> Side {
        // Not the heading's word once more.
        let (name, volume_name, nothing, icon) = match kind {
            Kind::Output => (
                "Play sound on",
                "Volume",
                "Nothing to play sound on is plugged in.",
                "lucide-speaker-symbolic",
            ),
            Kind::Microphone => (
                "Listen with",
                "Microphone volume",
                "There is no microphone.",
                "lucide-mic-symbolic",
            ),
        };
        let all: Rc<RefCell<Vec<Device>>> = Rc::default();
        let list = ui::list();
        let select = Select::new(name);
        list.append(
            Row::new(name, "")
                .with_icon(icon)
                .with(select.root())
                .root(),
        );
        let (asking, devices) = (asker(server, toasts), all.clone());
        select.connect_chosen(move |id| {
            let chosen = devices.borrow().iter().find(|one| one.id == id).cloned();
            if let Some(chosen) = chosen {
                glib::spawn_future_local(asking(Box::new(move |server| server.choose(&chosen))));
            }
        });
        let loudness = Loudness::new(server, toasts, kind, volume_name);
        list.append(Row::new(volume_name, "").under(loudness.root()).root());
        Side {
            server: server.clone(),
            toasts: toasts.clone(),
            none: ui::notice(nothing, Tone::Plain),
            list,
            select,
            choices: RefCell::default(),
            loudness,
            now: RefCell::default(),
            all,
        }
    }

    fn show(&self, devices: Vec<Device>) {
        self.none.set_visible(devices.is_empty());
        self.list.set_visible(!devices.is_empty());
        let (devices, now) = self.loudness.show(devices);
        let choices: Vec<(String, String)> = devices
            .iter()
            .map(|one| (one.id.clone(), named(one)))
            .collect();
        if *self.choices.borrow() != choices {
            self.select.set_choices(&choices);
            *self.choices.borrow_mut() = choices;
        }
        self.select.choose(now.as_ref().map(|one| one.id.as_str()));
        *self.now.borrow_mut() = now;
        *self.all.borrow_mut() = devices;
    }
}
