//! The microphone in passing: who listens to it, and a way to make it deaf.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::Orientation;
use gtk::prelude::*;
use skyarch_system::Error;
use skyarch_system::sound::{Kind, Server, Sound};
use skyarch_ui as ui;

use super::sound::said;
use super::{To, frame};
use crate::pieces::{Following, Place, follow};
use crate::sound::Loudness;

struct MicrophonePanel {
    place: Place,
    loudness: Loudness,
    listening: gtk::Label,
    following: RefCell<Option<Following>>,
}

pub fn new(to: &To) -> (gtk::Widget, Rc<impl Sized + 'static>) {
    let server = Server::session();
    let page = gtk::Box::new(Orientation::Vertical, 10);
    let listening = said("");
    page.append(&listening);
    let volume = "Microphone volume";
    let loudness = Loudness::new(&server, &to.toasts, Kind::Microphone, volume);
    page.append(loudness.root());
    let this = Rc::new(MicrophonePanel {
        place: Place::new(&page),
        loudness,
        listening,
        following: RefCell::default(),
    });
    let settings = ("sound", "Sound settings");
    let root = frame(to, "Microphone", None, this.place.root(), settings);
    let following = follow(&this, server.watch(), |this, now| this.show(now));
    *this.following.borrow_mut() = Some(following);
    (root, this)
}

impl MicrophonePanel {
    fn show(&self, now: Result<Sound, Error>) {
        const NONE: &str = "lucide-mic-off-symbolic";
        let sound = match now {
            Ok(sound) => sound,
            Err(error) => return self.place.show_error(NONE, &error),
        };
        if sound.microphones.is_empty() {
            return self.place.show_missing(NONE, "There is no microphone.");
        }
        let words = sound.who_listens();
        self.loudness.show(sound.microphones);
        self.listening.set_text(&words);
        ui::speak(&self.listening, &words);
        self.place.show_page();
    }
}
