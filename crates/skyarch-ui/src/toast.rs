//! Toasts: what came of something, over the window's bottom for a moment.

use std::time::Duration;

use gtk::accessible::Property;
use gtk::prelude::*;
use gtk::{AccessibleRole, Align, Label, Orientation, glib};

use crate::{Tone, icon, icon_button};

const SHOWN: Duration = Duration::from_secs(4);
/// What failed takes longer to read, and to do something about.
const SHOWN_BAD: Duration = Duration::from_secs(10);
/// How long one takes to slide in and out.
const SLIDE: u32 = 150;
const MOST: usize = 3;

/// A window's toasts, over what it holds.
#[derive(Debug, Clone)]
pub struct Toasts {
    root: gtk::Overlay,
    pile: gtk::Box,
}

impl Toasts {
    /// Over `child`; [`root`](Self::root) goes where `child` would.
    pub fn new(child: &impl IsA<gtk::Widget>) -> Toasts {
        let root = gtk::Overlay::new();
        root.set_child(Some(child));
        let pile = gtk::Box::new(Orientation::Vertical, 0);
        pile.set_halign(Align::Center);
        pile.set_valign(Align::End);
        pile.set_margin_bottom(16);
        pile.set_margin_start(16);
        pile.set_margin_end(16);
        // Clicks beside the toasts go to the page.
        pile.set_visible(false);
        root.add_overlay(&pile);
        Toasts { root, pile }
    }

    pub fn root(&self) -> &gtk::Overlay {
        &self.root
    }

    pub fn show(&self, text: &str, tone: Tone) {
        let bad = matches!(tone, Tone::Bad | Tone::Warning);
        let toast = gtk::Box::builder()
            .orientation(Orientation::Horizontal)
            .spacing(10)
            .accessible_role(if bad {
                AccessibleRole::Alert
            } else {
                AccessibleRole::Status
            })
            .css_classes(["ui-toast"])
            .build();
        toast.update_property(&[Property::Label(text)]);
        tone.dress(&toast);
        let image = icon(tone.icon());
        image.set_pixel_size(16);
        toast.append(&image);
        let words = Label::new(Some(text));
        words.set_wrap(true);
        words.set_xalign(0.0);
        words.set_hexpand(true);
        words.set_max_width_chars(52);
        toast.append(&words);
        let close = icon_button("lucide-x-symbolic", "Dismiss");
        toast.append(&close);
        let slide = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideUp)
            .transition_duration(SLIDE)
            .child(&toast)
            .build();
        self.pile.append(&slide);
        self.pile.set_visible(true);
        let mut shown = Vec::new();
        let mut child = self.pile.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            shown.push(widget);
        }
        if shown.len() > MOST {
            self.pile.remove(&shown[0]);
        }
        // Slid in once it's laid out.
        let entering = slide.clone();
        glib::idle_add_local_once(move || entering.set_reveal_child(true));
        let toasts = self.clone();
        let leaving = slide.clone();
        close.connect_clicked(move |_| toasts.take(&leaving));
        let toasts = self.clone();
        glib::timeout_add_local_once(if bad { SHOWN_BAD } else { SHOWN }, move || {
            toasts.take(&slide);
        });
    }

    fn take(&self, slide: &gtk::Revealer) {
        if slide.parent().is_none() {
            return;
        }
        slide.set_reveal_child(false);
        let (pile, slide) = (self.pile.clone(), slide.clone());
        glib::timeout_add_local_once(Duration::from_millis(u64::from(SLIDE) + 50), move || {
            if slide.parent().is_some() {
                pile.remove(&slide);
            }
            pile.set_visible(pile.first_child().is_some());
        });
    }
}
