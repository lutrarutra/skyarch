//! What a person agrees to before they use skyarch, as the installer and the first login's window both show it. The words
//! are `skyarch_setup::disclaimer`'s.

use gtk::Orientation;
use gtk::prelude::*;
use skyarch_setup::disclaimer::{ABOUT, AGREE, OTHERWISE, POINTS, TITLE};
use skyarch_ui as ui;

use super::frame::page;

/// The page, and the box to tick on it. `installed` is for where there is a desktop already, which works without.
pub fn disclaimer(installed: bool) -> (gtk::Box, gtk::CheckButton) {
    let page = page(TITLE, ABOUT);
    let points = gtk::Box::new(Orientation::Vertical, 14);
    for (what, means) in POINTS {
        points.append(&ui::texts(what, means));
    }
    let card = ui::card();
    card.append(&points);
    page.append(&card);
    let agree = ui::checkbox(AGREE);
    agree.set_halign(gtk::Align::Start);
    page.append(&agree);
    if installed {
        page.append(&ui::muted(OTHERWISE));
    }
    (page, agree)
}
