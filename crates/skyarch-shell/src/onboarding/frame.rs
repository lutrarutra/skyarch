//! The frame of the windows (`skyarch-pages`), and the shortcuts on their pages.

use gtk::prelude::*;
use gtk::{Align, Orientation};
pub use skyarch_pages::{Act, Frame, keys, page};
use skyarch_ui as ui;

/// The keys of a shortcut ([`crate::shortcuts`]), as caps; they follow what the user changes.
pub fn shortcut_keys(name: &'static str) -> gtk::Box {
    let place = gtk::Box::new(Orientation::Horizontal, 0);
    place.set_halign(Align::Start);
    crate::shortcuts::follow(&place, move |place| {
        ui::clear(place);
        let caps = crate::shortcuts::caps(name);
        let caps: Vec<&str> = caps.iter().map(String::as_str).collect();
        place.append(&keys(&caps));
    });
    place
}
