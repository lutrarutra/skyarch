//! Buttons: shadcn's variants and sizes.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gtk::accessible::{Property, State};
use gtk::prelude::*;
use gtk::{Align, Label, Orientation, glib};

use crate::icon;

/// How long a button that asks whether it's meant waits for the second press.
const CONFIRM: Duration = Duration::from_secs(4);

/// What a button is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Variant {
    /// The one thing to do here: at most one in view.
    Solid,
    /// Done often beside a solid one.
    Secondary,
    #[default]
    Outline,
    /// In a row or a header, quiet until pointed at.
    Ghost,
    /// Deletes or cuts off, in a dialog that asks.
    Destructive,
    /// In running text.
    Link,
}

impl Variant {
    pub const ALL: [Variant; 6] = [
        Variant::Solid,
        Variant::Secondary,
        Variant::Outline,
        Variant::Ghost,
        Variant::Destructive,
        Variant::Link,
    ];

    fn class(self) -> &'static str {
        match self {
            Variant::Solid => "solid",
            Variant::Secondary => "secondary",
            Variant::Outline => "outline",
            Variant::Ghost => "ghost",
            Variant::Destructive => "destructive",
            Variant::Link => "link",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Size {
    Small,
    #[default]
    Medium,
    Large,
    /// An icon alone, square.
    Icon,
}

impl Size {
    const ALL: [Size; 4] = [Size::Small, Size::Medium, Size::Large, Size::Icon];

    fn class(self) -> Option<&'static str> {
        match self {
            Size::Small => Some("small"),
            Size::Medium => None,
            Size::Large => Some("large"),
            Size::Icon => Some("icon"),
        }
    }
}

/// Gives a button (or a menu button) the look of `variant` in `size`, in place of the one it had.
pub fn dress(button: &impl IsA<gtk::Widget>, variant: Variant, size: Size) {
    for class in Variant::ALL.map(Variant::class) {
        button.remove_css_class(class);
    }
    for class in Size::ALL.into_iter().filter_map(Size::class) {
        button.remove_css_class(class);
    }
    button.add_css_class("ui-button");
    button.add_css_class(variant.class());
    if let Some(class) = size.class() {
        button.add_css_class(class);
    }
}

/// A button that says `text`.
pub fn button(text: &str, variant: Variant) -> gtk::Button {
    made(None, text, variant)
}

/// A button that says `text`, after an icon.
pub fn button_with_icon(icon_name: &str, text: &str, variant: Variant) -> gtk::Button {
    made(Some(icon_name), text, variant)
}

fn made(icon_name: Option<&str>, text: &str, variant: Variant) -> gtk::Button {
    let content = gtk::Box::new(Orientation::Horizontal, 6);
    content.set_halign(Align::Center);
    if let Some(name) = icon_name {
        content.append(&icon(name));
    }
    content.append(&Label::new(Some(text)));
    let button = gtk::Button::new();
    button.set_child(Some(&content));
    dress(&button, variant, Size::Medium);
    button
}

/// A quiet button of an icon alone; `spoken` is its name and its tooltip.
pub fn icon_button(icon_name: &str, spoken: &str) -> gtk::Button {
    let button = gtk::Button::new();
    button.set_child(Some(&icon(icon_name)));
    button.set_valign(Align::Center);
    button.set_tooltip_text(Some(spoken));
    button.update_property(&[Property::Label(spoken)]);
    dress(&button, Variant::Ghost, Size::Icon);
    button
}

/// Shows that what the button asked for is under way: a spinner before its words (of one made by
/// [`button`] or [`button_with_icon`]), and it takes no press until it's done.
pub fn set_busy(button: &gtk::Button, busy: bool) {
    button.set_sensitive(!busy);
    button.update_state(&[State::Busy(busy)]);
    if busy {
        button.add_css_class("busy");
    } else {
        button.remove_css_class("busy");
    }
    let Some(content) = button.child().and_downcast::<gtk::Box>() else {
        return;
    };
    let spinner = content.first_child().and_downcast::<gtk::Spinner>();
    match (busy, spinner) {
        (true, None) => {
            let spinner = gtk::Spinner::builder().spinning(true).build();
            content.prepend(&spinner);
            // In the icon's place.
            if let Some(icon) = spinner.next_sibling().and_downcast::<gtk::Image>() {
                icon.set_visible(false);
            }
        }
        (false, Some(spinner)) => {
            if let Some(icon) = spinner.next_sibling().and_downcast::<gtk::Image>() {
                icon.set_visible(true);
            }
            content.remove(&spinner);
        }
        _ => {}
    }
}

/// An icon button that asks once more, in words, before it does `act`: "`what`?". The second press
/// within a few seconds does it; after that it's an icon again.
pub fn confirm_button(
    icon_name: &str,
    what: &str,
    spoken: &str,
    act: impl Fn() + 'static,
) -> gtk::Button {
    let button = icon_button(icon_name, spoken);
    button.set_tooltip_text(Some(what));
    let waiting = Rc::new(Cell::new(false));
    let (icon_name, what) = (icon_name.to_owned(), what.to_owned());
    button.connect_clicked(move |button| {
        if waiting.replace(true) {
            button.set_sensitive(false);
            act();
            return;
        }
        button.set_child(Some(&Label::new(Some(&format!("{what}?")))));
        button.add_css_class("confirm");
        let (button, waiting, icon_name) = (button.downgrade(), waiting.clone(), icon_name.clone());
        glib::timeout_add_local_once(CONFIRM, move || {
            if let Some(button) = button.upgrade()
                && button.is_sensitive()
            {
                waiting.set(false);
                button.set_child(Some(&icon(&icon_name)));
                button.remove_css_class("confirm");
            }
        });
    });
    button
}
