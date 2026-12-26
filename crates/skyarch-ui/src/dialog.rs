//! A dialog: a small window over its parent, which waits for it. Escape and Cancel close it.

use std::cell::RefCell;

use gtk::accessible::{Property, Relation};
use gtk::prelude::*;
use gtk::{AccessibleRole, Orientation, gdk, glib};

use crate::{Variant, button, muted, title};

/// A title, a line about it, what it holds, and its buttons.
#[derive(Debug, Clone)]
pub struct Dialog {
    window: gtk::Window,
    body: gtk::Box,
    actions: gtk::Box,
}

impl Dialog {
    /// Over `parent`; `about` may be empty.
    pub fn new(parent: &impl IsA<gtk::Window>, name: &str, about: &str) -> Dialog {
        Dialog::made(parent, name, about, AccessibleRole::Dialog)
    }

    fn made(
        parent: &impl IsA<gtk::Window>,
        name: &str,
        about: &str,
        role: AccessibleRole,
    ) -> Dialog {
        let window = gtk::Window::builder()
            .title(name)
            .transient_for(parent)
            .modal(true)
            .destroy_with_parent(true)
            .decorated(false)
            .resizable(false)
            .default_width(420)
            .accessible_role(role)
            .css_classes(["ui-dialog"])
            .build();
        window.update_property(&[Property::Label(name), Property::Modal(true)]);
        let sheet = gtk::Box::new(Orientation::Vertical, 14);
        sheet.add_css_class("sheet");
        let words = gtk::Box::new(Orientation::Vertical, 6);
        words.append(&title(name));
        if !about.is_empty() {
            let about = muted(about);
            about.set_max_width_chars(48);
            words.append(&about);
            window.update_relation(&[Relation::DescribedBy(&[about.upcast_ref()])]);
        }
        sheet.append(&words);
        let body = gtk::Box::new(Orientation::Vertical, 12);
        sheet.append(&body);
        let actions = crate::actions();
        sheet.append(&actions);
        window.set_child(Some(&sheet));
        let keys = gtk::EventControllerKey::new();
        let closed = window.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key != gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            if let Some(window) = closed.upgrade() {
                window.close();
            }
            glib::Propagation::Stop
        });
        window.add_controller(keys);
        Dialog {
            window,
            body,
            actions,
        }
    }

    /// Where its fields go.
    pub fn body(&self) -> &gtk::Box {
        &self.body
    }

    pub fn window(&self) -> &gtk::Window {
        &self.window
    }

    /// Adds a button that only closes it.
    pub fn add_cancel(&self, text: &str) -> gtk::Button {
        let cancel = self.add_action(text, Variant::Outline);
        let window = self.window.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(window) = window.upgrade() {
                window.close();
            }
        });
        cancel
    }

    /// Adds a button at the end; a solid one is what Enter in a field presses.
    pub fn add_action(&self, text: &str, variant: Variant) -> gtk::Button {
        let action = button(text, variant);
        self.actions.append(&action);
        if variant == Variant::Solid {
            self.window.set_default_widget(Some(&action));
        }
        action
    }

    pub fn present(&self) {
        self.window.present();
    }

    pub fn close(&self) {
        self.window.close();
    }
}

/// Asks before something that can't be undone: `act` runs if the person presses `yes`. Cancel has
/// the focus, so a stray Enter does nothing.
pub fn confirm(
    parent: &impl IsA<gtk::Window>,
    question: &str,
    about: &str,
    yes: &str,
    act: impl FnOnce() + 'static,
) -> Dialog {
    asks(parent, question, about, (yes, Variant::Destructive), act)
}

/// The same before something that isn't lost by it, and is what most mean to do: `yes` isn't red.
pub fn ask(
    parent: &impl IsA<gtk::Window>,
    question: &str,
    about: &str,
    yes: &str,
    act: impl FnOnce() + 'static,
) -> Dialog {
    asks(parent, question, about, (yes, Variant::Solid), act)
}

fn asks(
    parent: &impl IsA<gtk::Window>,
    question: &str,
    about: &str,
    (yes, variant): (&str, Variant),
    act: impl FnOnce() + 'static,
) -> Dialog {
    let dialog = Dialog::made(parent, question, about, AccessibleRole::AlertDialog);
    let cancel = dialog.add_cancel("Cancel");
    let act = RefCell::new(Some(act));
    let closed = dialog.window.downgrade();
    dialog.add_action(yes, variant).connect_clicked(move |_| {
        if let Some(window) = closed.upgrade() {
            window.close();
        }
        let act = act.borrow_mut().take();
        if let Some(act) = act {
            act();
        }
    });
    dialog.present();
    cancel.grab_focus();
    dialog
}
