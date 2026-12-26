//! The message that the person's own version of skyarch waits for the next login (docs/own-builds.md): once for each
//! time that they switched something, whoever built it and however long that took. It stays until they answer it, or
//! take the switch back. Where a switch counts at once there is none.
//!
//! It asks for nothing new: "Log out…" only brings up the power menu's own question, and the layer is refused to the agent
//! like all of the shell's. It never has the keyboard, and lies under what is in full screen and under approvals.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, Orientation, gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use skyarch_hypr::Event;
use skyarch_own::{Build, Places, Runs, features};
use skyarch_ui::{self as ui, Variant};

use crate::power::{Ask, Power};

/// From the monitor's edges, or from a bar or dock there, in layout pixels.
const GAP: i32 = 22;
const WIDTH: i32 = 380;
/// How long it must have been in view before it takes a click, which may have been meant for what was there before.
const ARM: Duration = Duration::from_millis(600);
/// So many features are named, more are counted.
const NAMED: usize = 3;

const TITLE: &str = "Log in again to use your custom features";

/// Whether `event` tells that another version of skyarch was chosen.
pub fn is_told(event: &Event) -> bool {
    matches!(event, Event::Other { name, data } if name == "custom" && data == skyarch_own::CHOSEN)
}

pub struct Login {
    window: ApplicationWindow,
    card: gtk::Box,
    power: Rc<Power>,
    /// The build that was chosen when it last looked.
    chosen: RefCell<Option<Build>>,
    since: Cell<Instant>,
}

/// What to do once another version was chosen.
#[derive(Debug, PartialEq, Eq)]
enum Then {
    /// Says so, with this about it.
    Say(String),
    /// It is said already, or was.
    Leave,
    /// Nothing waits for a login.
    Hide,
}

impl Login {
    /// What was chosen before isn't said again.
    pub fn new(app: &Application, power: &Rc<Power>) -> Rc<Login> {
        let window = ApplicationWindow::new(app);
        window.add_css_class("tour");
        window.set_title(Some("Log in again"));
        window.init_layer_shell();
        window.set_namespace(Some("skyarch-login"));
        window.set_layer(Layer::Top);
        window.set_keyboard_mode(KeyboardMode::None);
        // Where nothing else of the shell's comes up. At the top right it would lie over a window's close button and the
        // switches in Settings, and at the bottom right is what an agent does now.
        for edge in [Edge::Bottom, Edge::Left] {
            window.set_anchor(edge, true);
            window.set_margin(edge, GAP);
        }
        window.set_hide_on_close(true);
        let card: gtk::Box = glib::Object::builder()
            .property("orientation", Orientation::Vertical)
            .property("spacing", 10)
            .property("accessible-role", gtk::AccessibleRole::Status)
            .build();
        card.add_css_class("tour-card");
        card.add_css_class("login");
        window.set_child(Some(&card));
        let chosen = Places::user().and_then(|places| places.runs().chosen().cloned());
        Rc::new(Login {
            window,
            card,
            power: power.clone(),
            chosen: RefCell::new(chosen),
            since: Cell::new(Instant::now()),
        })
    }

    /// Another version may have been chosen.
    pub fn look(self: &Rc<Self>) {
        let Some(places) = Places::user() else { return };
        let runs = places.runs();
        let before = self.chosen.replace(runs.chosen().cloned());
        match then(before.as_ref(), &runs) {
            Then::Say(about) => self.say(&about),
            Then::Leave => {}
            Then::Hide => self.window.set_visible(false),
        }
    }

    fn say(self: &Rc<Self>, about: &str) {
        ui::clear(&self.card);
        self.card.append(&ui::title(TITLE));
        self.card.append(&ui::muted(about));
        let actions = ui::actions();
        let later = ui::button("Later", Variant::Outline);
        self.answers(&later, |this| this.window.set_visible(false));
        actions.append(&later);
        let log_out = ui::button("Log out…", Variant::Solid);
        self.answers(&log_out, |this| {
            this.power.asked(Ask::LogOut, this.monitor().as_ref());
            // It stays where something else keeps the question away.
            if this.power.is_open() {
                this.window.set_visible(false);
            }
        });
        actions.append(&log_out);
        self.card.append(&actions);
        // It is as high as what it says now.
        let width = f64::from(WIDTH) * ui::text_scale().max(1.0);
        self.window.set_default_size(width as i32, 1);
        self.since.set(Instant::now());
        self.window.present();
        let spoken = format!("{TITLE}. {about}");
        self.card
            .announce(&spoken, gtk::AccessibleAnnouncementPriority::Medium);
    }

    fn answers(self: &Rc<Self>, button: &gtk::Button, does: fn(&Login)) {
        let this = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            if let Some(this) = this.upgrade()
                && this.since.get().elapsed() >= ARM
            {
                does(&this);
            }
        });
    }

    /// The one it is on: the question comes up there.
    fn monitor(&self) -> Option<gdk::Monitor> {
        let surface = self.window.surface()?;
        surface.display().monitor_at_surface(&surface)
    }
}

fn then(before: Option<&Build>, runs: &Runs) -> Then {
    match runs {
        Runs::AfterLogin(build) if before.is_some_and(|before| before.id == build.id) => {
            Then::Leave
        }
        Runs::AfterLogin(build) => Then::Say(about(before, build)),
        Runs::Official | Runs::Own(_) | Runs::Outdated(_) => Then::Hide,
    }
}

/// What is on and off in `now` that wasn't in `before`.
fn about(before: Option<&Build>, now: &Build) -> String {
    let (on, off) = features::switched_between(before, now);
    let are = |names: &[String], how: &str| match names.len() {
        0 => None,
        1 => Some(format!("{} is {how}", features::quoted(names))),
        2..=NAMED => Some(format!("{} are {how}", features::quoted(names))),
        n => Some(format!("{n} features are {how}")),
    };
    let said: Vec<String> = [are(&on, "on"), are(&off, "off")]
        .into_iter()
        .flatten()
        .collect();
    match said.is_empty() {
        true => "Your own version of skyarch is ready.".to_owned(),
        false => format!("{}.", said.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use skyarch_own::Change;

    use super::*;

    fn build(id: &str, features: &[&str]) -> Build {
        let change = |name: &&str| Change {
            name: (*name).to_owned(),
            ..Change::default()
        };
        Build {
            id: id.into(),
            changes: features.iter().map(change).collect(),
            ..Build::default()
        }
    }

    #[test]
    fn it_is_said_once_for_each_switch_that_waits_for_a_login() {
        let (one, two) = (build("a1", &["Fox"]), build("b2", &["Fox", "Weeks"]));
        let waits = |build: &Build| Runs::AfterLogin(build.clone());
        let says = |words: &str| Then::Say(words.into());
        assert_eq!(then(None, &waits(&one)), says("“Fox” is on."));
        // Looked at again, or by a shell that started since.
        assert_eq!(then(Some(&one), &waits(&one)), Then::Leave);
        assert_eq!(then(Some(&one), &waits(&two)), says("“Weeks” is on."));
        assert_eq!(then(Some(&two), &waits(&one)), says("“Weeks” is off."));
        // Taken back, or it counts at once.
        assert_eq!(then(Some(&one), &Runs::Official), Then::Hide);
        assert_eq!(then(None, &Runs::Own(one.clone())), Then::Hide);
        assert_eq!(then(Some(&one), &Runs::Own(two.clone())), Then::Hide);
        assert_eq!(then(Some(&one), &Runs::Outdated(one.clone())), Then::Hide);
    }

    #[test]
    fn it_names_what_was_switched() {
        let old = build("a1", &["Fox", "Weeks"]);
        assert_eq!(
            about(Some(&old), &build("b2", &["Weeks", "Rain", "Snow"])),
            "“Rain” and “Snow” are on, “Fox” is off."
        );
        let many = build("c3", &["A", "B", "C", "D"]);
        assert_eq!(about(None, &many), "4 features are on.");
        // The same ones, changed.
        assert_eq!(
            about(Some(&old), &build("d4", &["fox", "Weeks"])),
            "Your own version of skyarch is ready."
        );
    }

    #[test]
    fn only_the_word_of_a_choice_is_one() {
        let event = |name: &str, data: &str| Event::Other {
            name: name.into(),
            data: data.into(),
        };
        assert!(is_told(&event("custom", "skyarch-own chosen")));
        assert!(!is_told(&event("custom", "skyarch-power log-out")));
        assert!(!is_told(&event("windowtitlev2", "skyarch-own chosen")));
    }
}
