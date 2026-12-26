//! The card a page shows until the person has signed in: whose, why, and the button.

use gtk::prelude::*;
use gtk::{Align, Label, Orientation};

use crate::{Variant, button, icon, speak, spinner};

/// A logo, a title, why, and one button; or, while that is under way, what is being done.
#[derive(Debug, Clone)]
pub struct SignInCard {
    root: gtk::Box,
    why: Label,
    button: gtk::Button,
    asking: gtk::Box,
}

impl SignInCard {
    /// `icon_name` is the logo's (`agent-codex`), `title` "Sign in to Codex", `asking` what to say
    /// while [`show_asking`](Self::show_asking) ("Getting your account…").
    pub fn new(icon_name: &str, title: &str, asking: &str) -> SignInCard {
        let root = gtk::Box::new(Orientation::Vertical, 8);
        root.add_css_class("ui-sign-in");
        let logo = icon(icon_name);
        logo.set_pixel_size(40);
        root.append(&logo);
        let centred = |text: &str, class: &str| {
            let label = Label::new(Some(text));
            label.add_css_class(class);
            label.set_wrap(true);
            label.set_justify(gtk::Justification::Center);
            label.set_max_width_chars(44);
            label.set_halign(Align::Center);
            label
        };
        root.append(&centred(title, "ui-title"));
        let why = centred("", "ui-muted");
        root.append(&why);
        // The button, or in its place what is being done: the card keeps its height (ui.css). The
        // spinner is over the words, or they'd be off the middle where they wrap.
        let button = button("Sign in", Variant::Solid);
        button.set_halign(Align::Center);
        speak(&button, title);
        let busy = gtk::Box::new(Orientation::Vertical, 6);
        let spins = spinner();
        spins.set_halign(Align::Center);
        busy.append(&spins);
        busy.append(&centred(asking, "ui-muted"));
        busy.set_visible(false);
        let foot = gtk::Box::new(Orientation::Vertical, 0);
        foot.add_css_class("foot");
        foot.append(&button);
        foot.append(&busy);
        root.append(&foot);
        SignInCard {
            root,
            why,
            button,
            asking: busy,
        }
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    pub fn button(&self) -> &gtk::Button {
        &self.button
    }

    /// Says why to sign in, and what skyarch does and doesn't see of it.
    pub fn set_why(&self, why: &str) {
        self.why.set_text(why);
    }

    pub fn show_asking(&self, asking: bool) {
        self.button.set_visible(!asking);
        self.asking.set_visible(asking);
    }
}
