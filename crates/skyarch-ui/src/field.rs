//! Fields to type in, and their label, help and error.

use std::cell::RefCell;

use gtk::accessible::{Property, Relation, State};
use gtk::prelude::*;
use gtk::{AccessibleInvalidState, Label, Orientation};

/// A line of text.
pub fn input(placeholder: &str) -> gtk::Entry {
    let entry = gtk::Entry::new();
    entry.set_placeholder_text(Some(placeholder));
    entry.add_css_class("ui-input");
    entry
}

/// A secret: dots, a button to look at it, and the password role, by which the system agent and
/// its approvals know it. Read it once, for the call that needs it, and [`clear`](gtk::Entry) it.
pub fn password(spoken: &str) -> gtk::PasswordEntry {
    let entry = gtk::PasswordEntry::new();
    entry.set_show_peek_icon(true);
    entry.add_css_class("ui-input");
    entry.update_property(&[Property::Label(spoken)]);
    entry
}

/// A search: its `search-changed` comes a moment after the typing stops.
pub fn search(placeholder: &str) -> gtk::SearchEntry {
    let entry = gtk::SearchEntry::new();
    entry.set_placeholder_text(Some(placeholder));
    entry.add_css_class("ui-input");
    entry.update_property(&[Property::Label(placeholder)]);
    entry
}

/// A month to choose a day in.
pub fn calendar(spoken: &str) -> gtk::Calendar {
    let calendar = gtk::Calendar::new();
    calendar.add_css_class("ui-calendar");
    calendar.update_property(&[Property::Label(spoken)]);
    calendar
}

/// A number between two.
pub fn spin(spoken: &str, (least, most): (f64, f64), step: f64) -> gtk::SpinButton {
    let spin = gtk::SpinButton::with_range(least, most, step);
    spin.add_css_class("ui-input");
    spin.update_property(&[Property::Label(spoken)]);
    spin
}

/// A control under its label, with what helps to fill it in and what is wrong with it, all of
/// which the accessibility tree ties to the control.
#[derive(Debug, Clone)]
pub struct Field {
    root: gtk::Box,
    control: gtk::Widget,
    help: Label,
    error: Label,
    /// What was last said to be wrong.
    wrong: RefCell<Option<String>>,
}

impl Field {
    pub fn new(label: &str, control: &impl IsA<gtk::Widget>) -> Field {
        let root = gtk::Box::new(Orientation::Vertical, 6);
        root.add_css_class("ui-field");
        let words = |text: &str, class: &str| {
            let words = Label::new(Some(text));
            words.add_css_class(class);
            words.set_xalign(0.0);
            words.set_wrap(true);
            words
        };
        let name = words(label, "ui-label");
        // A click on the label goes to the control.
        name.set_mnemonic_widget(Some(control));
        let help = words("", "ui-help");
        help.set_visible(false);
        let error = words("", "ui-error");
        error.set_visible(false);
        root.append(&name);
        root.append(control);
        root.append(&help);
        root.append(&error);
        let control = control.upcast_ref::<gtk::Widget>();
        control.update_property(&[Property::Label(label)]);
        control.update_relation(&[Relation::LabelledBy(&[name.upcast_ref()])]);
        Field {
            root,
            control: control.clone(),
            help,
            error,
            wrong: RefCell::default(),
        }
    }

    #[must_use]
    pub fn with_help(self, text: &str) -> Field {
        self.set_help(text);
        self
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// The line under the control; none when empty. An error takes its place.
    pub fn set_help(&self, text: &str) {
        self.help.set_text(text);
        self.help
            .set_visible(!text.is_empty() && self.wrong.borrow().is_none());
        if text.is_empty() {
            self.control
                .reset_property(gtk::AccessibleProperty::Description);
        } else {
            self.control.update_property(&[Property::Description(text)]);
        }
    }

    /// Says what is wrong with what the control holds, or that nothing is.
    pub fn set_error(&self, wrong: Option<&str>) {
        *self.wrong.borrow_mut() = wrong.map(str::to_owned);
        self.error.set_text(wrong.unwrap_or_default());
        self.error.set_visible(wrong.is_some());
        self.help
            .set_visible(wrong.is_none() && !self.help.text().is_empty());
        let invalid = if wrong.is_some() {
            self.root.add_css_class("invalid");
            self.control
                .update_relation(&[Relation::ErrorMessage(&[self.error.upcast_ref()])]);
            AccessibleInvalidState::True
        } else {
            self.root.remove_css_class("invalid");
            self.control
                .reset_relation(gtk::AccessibleRelation::ErrorMessage);
            AccessibleInvalidState::False
        };
        self.control.update_state(&[State::Invalid(invalid)]);
    }
}
