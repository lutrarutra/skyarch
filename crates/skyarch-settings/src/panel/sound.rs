//! Sound in passing: how loud, muted or not, and what it's played on.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::Orientation;
use gtk::prelude::*;
use skyarch_system::Error;
use skyarch_system::sound::{Device, Kind, Server, Sound};
use skyarch_ui as ui;

use super::{Choice, To, choices, frame};
use crate::pieces::{Following, Place, Rows, follow, tried};
use crate::sound::{Loudness, named};

struct SoundPanel {
    to: To,
    server: Server,
    place: Place,
    loudness: Loudness,
    outputs: Rows<(String, String, bool)>,
    devices: RefCell<Vec<Device>>,
    following: RefCell<Option<Following>>,
}

pub fn new(to: &To) -> (gtk::Widget, Rc<impl Sized + 'static>) {
    let server = Server::session();
    let page = gtk::Box::new(Orientation::Vertical, 10);
    let loudness = Loudness::new(&server, &to.toasts, Kind::Output, "Volume");
    page.append(loudness.root());
    let outputs = Rows::of(choices());
    page.append(outputs.list());
    let this = Rc::new(SoundPanel {
        to: to.clone(),
        server,
        place: Place::new(&page),
        loudness,
        outputs,
        devices: RefCell::default(),
        following: RefCell::default(),
    });
    let settings = ("sound", "Sound settings");
    let root = frame(to, "Sound", None, this.place.root(), settings);
    let following = follow(&this, this.server.watch(), |this, now| this.show(now));
    *this.following.borrow_mut() = Some(following);
    (root, this)
}

impl SoundPanel {
    fn show(self: &Rc<Self>, now: Result<Sound, Error>) {
        const NONE: &str = "lucide-volume-x-symbolic";
        let sound = match now {
            Ok(sound) => sound,
            Err(error) => return self.place.show_error(NONE, &error),
        };
        if sound.outputs.is_empty() {
            let why = "Nothing to play sound on is plugged in.";
            return self.place.show_missing(NONE, why);
        }
        let (devices, now) = self.loudness.show(sound.outputs);
        let now = now.map(|now| now.id);
        let outputs = devices
            .iter()
            .map(|one| (one.id.clone(), named(one), now.as_ref() == Some(&one.id)));
        let outputs = outputs.collect();
        *self.devices.borrow_mut() = devices;
        self.outputs.show(outputs, |(id, name, on)| {
            let choice = Choice {
                icon: "lucide-speaker-symbolic",
                name,
                detail: "",
                on: Some(*on),
                end: None,
            };
            let button = choice.button();
            let (this, id) = (Rc::downgrade(self), id.clone());
            button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    this.choose(&id);
                }
            });
            button.upcast()
        });
        self.place.show_page();
    }

    fn choose(&self, id: &str) {
        let devices = self.devices.borrow();
        if let Some(device) = devices.iter().find(|one| one.id == id).cloned() {
            let (server, toasts) = (self.server.clone(), self.to.toasts.clone());
            let choosing = tried(toasts, move || server.choose(&device));
            gtk::glib::spawn_future_local(choosing);
        }
    }
}

/// Shown where a list has names of programs or nothing.
pub(super) fn said(text: &str) -> gtk::Label {
    let label = ui::muted(text);
    label.set_wrap(true);
    label.set_xalign(0.0);
    label
}
