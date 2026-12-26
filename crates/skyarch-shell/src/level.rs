//! How loud or bright it is now, for a moment after a key changed it: an icon, a bar and a number at the bottom of
//! the screen in use. `skyarch-shell --level=…` shows it, which `config/hypr/skyarch.lua` binds to the same keys
//! as what makes the change. That runs at the same time, so what came of it is read a moment later, and again
//! for as long as it shows.
//!
//! It never has the keyboard, and clicks go through it (`skyarch_hypr::LEVEL`). What changes otherwise, in Settings
//! or by the agent, doesn't show it.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, Label, Orientation, gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use skyarch_system::light::Light;
use skyarch_system::sound::{Device, Server, Sound};

/// How long it stays after the last key.
const STAYS: Duration = Duration::from_millis(1500);
/// What the change takes, and how often it's looked at then.
const LOOK: Duration = Duration::from_millis(50);
/// Over what is at the bottom, in layout pixels.
const BELOW: i32 = 48;

/// What a key changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Volume,
    Microphone,
    Brightness,
    KeyboardLight,
}

impl Kind {
    pub const ALL: [(&str, Kind); 4] = [
        ("volume", Kind::Volume),
        ("microphone", Kind::Microphone),
        ("brightness", Kind::Brightness),
        ("keyboard-light", Kind::KeyboardLight),
    ];

    fn is_sound(self) -> bool {
        matches!(self, Kind::Volume | Kind::Microphone)
    }

    pub fn parse(name: &str) -> Option<Kind> {
        let mut all = Kind::ALL.iter();
        all.find(|(id, _)| *id == name).map(|(_, kind)| *kind)
    }
}

/// What it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reading {
    icon: &'static str,
    percent: u32,
    off: bool,
}

impl Reading {
    fn of(kind: Kind, sound: Option<&Sound>) -> Option<Reading> {
        let light = |light: Option<Light>, icon| {
            Some(Reading {
                icon,
                percent: light?.percent().ok()?,
                off: false,
            })
        };
        match kind {
            Kind::Volume => Reading::sound(&sound?.outputs, |device| match device.percent {
                _ if device.muted => "lucide-volume-x-symbolic",
                0..50 => "lucide-volume-1-symbolic",
                _ => "lucide-volume-2-symbolic",
            }),
            Kind::Microphone => Reading::sound(&sound?.microphones, |device| match device.muted {
                true => "lucide-mic-off-symbolic",
                false => "lucide-mic-symbolic",
            }),
            Kind::Brightness => light(Light::screen(), "lucide-sun-symbolic"),
            Kind::KeyboardLight => light(Light::keyboard(), "lucide-keyboard-symbolic"),
        }
    }

    /// Of the device that programs use.
    fn sound(devices: &[Device], icon: impl Fn(&Device) -> &'static str) -> Option<Reading> {
        let device = devices.iter().find(|one| one.default).or(devices.first())?;
        Some(Reading {
            icon: icon(device),
            percent: device.percent,
            off: device.muted,
        })
    }

    fn words(&self) -> String {
        match self.off {
            true => "Muted".into(),
            false => format!("{} %", self.percent),
        }
    }

    /// How much of the bar is full: more than its full level is no more than all of it.
    fn part(&self) -> f64 {
        f64::from(self.percent.min(100)) / 100.0
    }
}

pub struct Level {
    window: ApplicationWindow,
    icon: gtk::Image,
    bar: gtk::ProgressBar,
    words: Label,
    server: Server,
    kind: Cell<Kind>,
    until: Cell<Instant>,
    /// It's looked at now, until it goes.
    looking: Cell<bool>,
}

impl Level {
    pub fn new(app: &Application) -> Rc<Level> {
        let window = ApplicationWindow::new(app);
        window.add_css_class("level");
        window.set_title(Some("skyarch level"));
        window.init_layer_shell();
        window.set_namespace(Some(skyarch_hypr::LEVEL));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_anchor(Edge::Bottom, true);
        window.set_margin(Edge::Bottom, BELOW);
        window.set_default_size(1, 1);
        window.set_can_target(false);
        window.connect_map(crate::conversation::pass_through);

        let root = gtk::Box::new(Orientation::Horizontal, 12);
        root.add_css_class("level-card");
        let icon = gtk::Image::new();
        icon.set_pixel_size(18);
        root.append(&icon);
        let bar = gtk::ProgressBar::new();
        bar.add_css_class("ui-progress");
        bar.set_valign(gtk::Align::Center);
        bar.set_size_request(180, -1);
        root.append(&bar);
        let words = Label::new(None);
        // The widest it says, so that the bar keeps its place.
        words.set_width_chars(6);
        words.set_xalign(1.0);
        root.append(&words);
        window.set_child(Some(&root));

        Rc::new(Level {
            window,
            icon,
            bar,
            words,
            server: Server::session(),
            kind: Cell::new(Kind::Volume),
            until: Cell::new(Instant::now()),
            looking: Cell::default(),
        })
    }

    /// A key changed `kind`: shows it until a moment after the last one. Nothing comes up where there is no such
    /// thing.
    pub fn show(self: &Rc<Self>, kind: Kind) {
        self.kind.set(kind);
        self.until.set(Instant::now() + STAYS);
        if self.looking.replace(true) {
            return;
        }
        let this = self.clone();
        glib::spawn_future_local(async move {
            while Instant::now() < this.until.get() {
                glib::timeout_future(LOOK).await;
                let (kind, server) = (this.kind.get(), this.server.clone());
                // Asked, not told: the sound server's word of a change may come too late to be seen.
                let read = gio::spawn_blocking(move || {
                    let sound = kind.is_sound().then(|| server.read().ok()).flatten();
                    Reading::of(kind, sound.as_ref())
                });
                match read.await.ok().flatten() {
                    // Another key was pressed meanwhile.
                    _ if kind != this.kind.get() => {}
                    Some(reading) => this.draw(&reading),
                    None => this.window.set_visible(false),
                }
            }
            this.window.set_visible(false);
            this.looking.set(false);
        });
    }

    fn draw(&self, reading: &Reading) {
        self.icon.set_icon_name(Some(reading.icon));
        self.bar.set_fraction(reading.part());
        self.words.set_text(&reading.words());
        match reading.off {
            true => self.bar.add_css_class("off"),
            false => self.bar.remove_css_class("off"),
        }
        if !self.window.is_visible() {
            self.window.present();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_is_known_by_its_name() {
        for (name, kind) in Kind::ALL {
            assert_eq!(Kind::parse(name), Some(kind));
        }
        assert_eq!(Kind::parse("loud"), None);
    }

    #[test]
    fn it_says_how_much_and_never_more_than_a_full_bar() {
        let reading = |percent, off| Reading {
            icon: "",
            percent,
            off,
        };
        assert_eq!(reading(40, false).words(), "40 %");
        assert_eq!(reading(40, false).part(), 0.4);
        assert_eq!(reading(40, true).words(), "Muted");
        // Amplified by another program.
        assert_eq!(reading(140, false).words(), "140 %");
        assert_eq!(reading(140, false).part(), 1.0);
    }

    #[test]
    fn nothing_shows_for_what_isnt_there() {
        assert_eq!(Reading::of(Kind::Volume, None), None);
        assert_eq!(Reading::of(Kind::Volume, Some(&Sound::default())), None);
        assert_eq!(Reading::of(Kind::Microphone, Some(&Sound::default())), None);
    }
}
