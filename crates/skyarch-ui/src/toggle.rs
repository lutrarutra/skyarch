//! What is on or off, one of a few, or between two ends.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::accessible::Property;
use gtk::prelude::*;
use gtk::{AccessibleRole, Align, Orientation};

use crate::{Accent, icon};

/// A checkbox with its words.
pub fn checkbox(text: &str) -> gtk::CheckButton {
    let check = gtk::CheckButton::with_label(text);
    check.add_css_class("ui-check");
    check
}

/// A switch, for something that is on or off at once. Its row names it (`Row::with`).
pub fn switch() -> gtk::Switch {
    let switch = gtk::Switch::new();
    switch.add_css_class("ui-switch");
    switch.set_valign(Align::Center);
    switch
}

/// How short a slider gets, at the end of a row as in a narrow window. GTK asks for no more room
/// than the knob takes, and with that there is nowhere to drag it.
const SHORTEST: i32 = 160;

/// A slider between two numbers; `step` is what an arrow key moves it.
pub fn slider(spoken: &str, (least, most): (f64, f64), step: f64) -> gtk::Scale {
    let scale = gtk::Scale::with_range(Orientation::Horizontal, least, most, step);
    scale.set_draw_value(false);
    scale.set_hexpand(true);
    scale.set_width_request(SHORTEST);
    scale.add_css_class("ui-slider");
    scale.update_property(&[Property::Label(spoken)]);
    leave_wheel(&scale);
    scale
}

/// Lets the wheel scroll the page that `slider` is on, instead of moving the slider: whoever
/// scrolls past it doesn't mean to set it.
pub fn leave_wheel(slider: &gtk::Scale) {
    // GTK's own, which would move it; without that the page gets to hear of the wheel.
    // The list says it holds plain objects, and `iter` panics when asked for anything narrower.
    let controllers = slider.observe_controllers();
    for controller in controllers.iter::<gtk::glib::Object>().flatten() {
        if let Ok(wheel) = controller.downcast::<gtk::EventControllerScroll>() {
            wheel.set_propagation_phase(gtk::PropagationPhase::None);
        }
    }
}

type Heard = Rc<dyn Fn(&str)>;

/// One of a few, each a card with a name and a line about it.
#[derive(Clone)]
pub struct RadioCards {
    root: gtk::Box,
    cards: Rc<RefCell<Vec<(String, gtk::CheckButton)>>>,
    quiet: Rc<Cell<bool>>,
    heard: Rc<RefCell<Option<Heard>>>,
}

impl std::fmt::Debug for RadioCards {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RadioCards")
            .field("cards", &self.cards)
            .finish()
    }
}

impl RadioCards {
    /// Side by side or one over the other; named `spoken`.
    pub fn new(spoken: &str, orientation: Orientation) -> RadioCards {
        let root = gtk::Box::builder()
            .orientation(orientation)
            .spacing(8)
            .homogeneous(orientation == Orientation::Horizontal)
            .accessible_role(AccessibleRole::RadioGroup)
            .build();
        root.update_property(&[Property::Label(spoken)]);
        RadioCards {
            root,
            cards: Rc::default(),
            quiet: Rc::default(),
            heard: Rc::default(),
        }
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// Adds a card; `detail` and `icon_name` may be empty. Returns it, to make it insensitive.
    pub fn add(&self, id: &str, name: &str, detail: &str, icon_name: &str) -> gtk::CheckButton {
        let words = crate::texts(name, detail);
        let content = gtk::Box::new(Orientation::Horizontal, 10);
        if !icon_name.is_empty() {
            let image = icon(icon_name);
            image.set_pixel_size(18);
            image.set_valign(Align::Center);
            content.append(&image);
        }
        content.append(&words);
        let card = gtk::CheckButton::new();
        card.set_child(Some(&content));
        card.add_css_class("ui-radio-card");
        card.set_hexpand(true);
        card.update_property(&[Property::Label(name)]);
        if !detail.is_empty() {
            card.update_property(&[Property::Description(detail)]);
        }
        self.join(id, &card);
        card
    }

    /// Adds an accent to choose by its colour, instead of a card.
    pub fn add_accent(&self, accent: Accent) -> gtk::CheckButton {
        let swatch = gtk::CheckButton::new();
        swatch.set_css_classes(&["ui-swatch", accent.id]);
        swatch.set_tooltip_text(Some(accent.name));
        swatch.update_property(&[Property::Label(accent.name)]);
        self.join(accent.id, &swatch);
        swatch
    }

    fn join(&self, id: &str, card: &gtk::CheckButton) {
        if let Some((_, first)) = self.cards.borrow().first() {
            card.set_group(Some(first));
        }
        let (quiet, heard, chosen) = (self.quiet.clone(), self.heard.clone(), id.to_owned());
        card.connect_toggled(move |card| {
            let heard = heard.borrow().clone();
            if card.is_active()
                && !quiet.get()
                && let Some(heard) = heard
            {
                heard(&chosen);
            }
        });
        self.root.append(card);
        self.cards.borrow_mut().push((id.to_owned(), card.clone()));
    }

    /// Shows this one as chosen, or none; [`connect_chosen`](Self::connect_chosen) isn't told.
    pub fn choose(&self, id: Option<&str>) {
        let before = self.quiet.replace(true);
        for (card_id, card) in self.cards.borrow().iter() {
            card.set_active(Some(card_id.as_str()) == id);
        }
        self.quiet.set(before);
    }

    pub fn chosen(&self) -> Option<String> {
        self.cards
            .borrow()
            .iter()
            .find(|(_, card)| card.is_active())
            .map(|(id, _)| id.clone())
    }

    /// Calls `heard` with the ID the person chooses.
    pub fn connect_chosen(&self, heard: impl Fn(&str) + 'static) {
        *self.heard.borrow_mut() = Some(Rc::new(heard));
    }
}
