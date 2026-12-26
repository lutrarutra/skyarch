//! A row of a list: what it is about, and its control at the end, or under it where the window is
//! too narrow for both.

use gtk::accessible::{Property, Relation, State};
use gtk::prelude::*;
use gtk::{Align, Label, Orientation};

use crate::fold::fold;
use crate::icon;

/// A setting, a device, a network: a name, a quieter line, and what there is to do with it.
#[derive(Debug, Clone)]
pub struct Row {
    root: gtk::Box,
    line: gtk::Box,
    words: gtk::Box,
    name: Label,
    detail: Label,
    side: gtk::Box,
}

impl Row {
    /// `detail` may be empty.
    pub fn new(name: &str, detail: &str) -> Row {
        let title = Label::new(Some(name));
        title.add_css_class("ui-name");
        title.set_xalign(0.0);
        title.set_wrap(true);
        let about = crate::detail(detail);
        about.set_visible(!detail.is_empty());
        let words = gtk::Box::new(Orientation::Vertical, 2);
        words.set_hexpand(true);
        words.set_valign(Align::Center);
        words.append(&title);
        words.append(&about);
        let line = gtk::Box::new(Orientation::Horizontal, 12);
        line.append(&words);
        let side = gtk::Box::new(Orientation::Horizontal, 8);
        side.set_valign(Align::Center);
        let root = gtk::Box::new(Orientation::Vertical, 8);
        root.add_css_class("ui-row");
        root.append(&fold(&line, &side));
        Row {
            root,
            line,
            words,
            name: title,
            detail: about,
            side,
        }
    }

    /// With an icon before its words.
    #[must_use]
    pub fn with_icon(self, icon_name: &str) -> Row {
        let image = icon(icon_name);
        image.set_pixel_size(18);
        image.set_valign(Align::Center);
        self.line.prepend(&image);
        self
    }

    /// With something else before its words, such as an app's picture.
    #[must_use]
    pub fn with_before(self, widget: &impl IsA<gtk::Widget>) -> Row {
        widget.set_valign(Align::Center);
        self.line.prepend(widget);
        self
    }

    /// Another icon in place of the one it was made with.
    pub fn set_icon(&self, icon_name: &str) {
        if let Some(image) = self.line.first_child().and_downcast::<gtk::Image>() {
            image.set_icon_name(Some(icon_name));
        }
    }

    /// With `control` at its end; another goes after it. It takes the row's name in the
    /// accessibility tree, unless it's a button, which has its own.
    #[must_use]
    pub fn with(self, control: &impl IsA<gtk::Widget>) -> Row {
        let control = control.upcast_ref::<gtk::Widget>();
        if !control.is::<gtk::Button>() && !control.is::<Label>() {
            control.update_property(&[Property::Label(&self.name.text())]);
        }
        control.set_valign(Align::Center);
        self.side.append(control);
        self
    }

    /// With `control` across the row, under its words: a slider, a form.
    #[must_use]
    pub fn under(self, control: &impl IsA<gtk::Widget>) -> Row {
        self.root.append(control);
        self
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    pub fn set_name(&self, name: &str) {
        self.name.set_text(name);
    }

    /// The quieter line; none when empty.
    pub fn set_detail(&self, detail: &str) {
        self.detail.set_text(detail);
        self.detail.set_visible(!detail.is_empty());
    }

    /// The same row as a button: all of it can be pressed, and an arrow at its end says it leads
    /// on. Its name and detail are the button's.
    pub fn into_button(self, act: impl Fn(&gtk::Button) + 'static) -> gtk::Button {
        let chevron = icon("lucide-chevron-right-symbolic");
        chevron.add_css_class("chevron");
        chevron.set_pixel_size(16);
        chevron.set_valign(Align::Center);
        self.root.remove_css_class("ui-row");
        let content = gtk::Box::new(Orientation::Horizontal, 10);
        content.append(&self.root);
        content.append(&chevron);
        self.root.set_hexpand(true);
        // A button is taller than one line of words: they stay beside the arrow.
        self.root.set_valign(Align::Center);
        let button = gtk::Button::new();
        button.set_child(Some(&content));
        button.add_css_class("ui-row");
        button.update_property(&[Property::Label(&self.name.text())]);
        if !self.detail.text().is_empty() {
            button.update_property(&[Property::Description(&self.detail.text())]);
        }
        button.connect_clicked(act);
        button
    }

    /// Whether the words are shown as something that can't be used now.
    pub fn set_sensitive(&self, sensitive: bool) {
        self.words.set_opacity(if sensitive { 1.0 } else { 0.6 });
        self.side.set_sensitive(sensitive);
    }
}

/// Makes `button` open and close `folded`, which comes back in what slides it open: its arrow (an
/// image with the class `chevron`) turns, and the accessibility tree says which.
pub fn opener(button: &gtk::Button, folded: &impl IsA<gtk::Widget>) -> gtk::Revealer {
    let revealer = gtk::Revealer::new();
    revealer.set_child(Some(folded));
    button.add_css_class("ui-opener");
    button.update_state(&[State::Expanded(Some(false))]);
    button.update_relation(&[Relation::Controls(&[revealer.upcast_ref()])]);
    let shown = revealer.clone();
    button.connect_clicked(move |button| {
        let open = !shown.reveals_child();
        shown.set_reveal_child(open);
        button.update_state(&[State::Expanded(Some(open))]);
        if open {
            button.add_css_class("open");
        } else {
            button.remove_css_class("open");
        }
    });
    revealer
}
