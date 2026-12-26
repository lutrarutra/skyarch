//! Small panels for the bar: the few things of a settings page that are wanted in passing, at the icon
//! that shows how they stand. Each ends with a button for the whole page, and leaves to the page what
//! takes more than a press: above all, passwords are asked for there alone.
//!
//! A panel follows its service while it's kept, as a page does. It opens no window and no menu of its own,
//! since the surface it's on is over all windows: what it has to ask, it asks in its own place.

mod bluetooth;
mod microphone;
mod network;
mod power;
mod sound;

use std::any::Any;
use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use gtk::accessible::{Property, State};
use gtk::prelude::*;
use gtk::{AccessibleRole, Align, Orientation};
use skyarch_ui::{self as ui, Size, Toasts, Tone, Variant};

/// What a panel is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum About {
    Network,
    Bluetooth,
    Sound,
    Power,
    Microphone,
}

/// A panel. Keep it for as long as its [`root`](Self::root) is shown.
pub struct Panel {
    root: gtk::Widget,
    _kept: Rc<dyn Any>,
}

impl fmt::Debug for Panel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Panel").finish_non_exhaustive()
    }
}

impl Panel {
    /// `toasts` say what didn't work. `open` gets the name of a page of the settings to show.
    pub fn new(about: About, toasts: &Toasts, open: impl Fn(&'static str) + 'static) -> Panel {
        let to = To {
            toasts: toasts.clone(),
            open: Rc::new(open),
        };
        fn kept<T: Any>((root, panel): (gtk::Widget, Rc<T>)) -> Panel {
            Panel { root, _kept: panel }
        }
        match about {
            About::Network => kept(network::new(&to)),
            About::Bluetooth => kept(bluetooth::new(&to)),
            About::Sound => kept(sound::new(&to)),
            About::Power => kept(power::new(&to)),
            About::Microphone => kept(microphone::new(&to)),
        }
    }

    pub fn root(&self) -> &gtk::Widget {
        &self.root
    }
}

/// Where a panel's words and its way to the settings go.
#[derive(Clone)]
struct To {
    toasts: Toasts,
    open: Rc<dyn Fn(&'static str)>,
}

/// The panel's column: its title with `control` at the end, `page`, and the button to `settings`, a page
/// and what the button says.
fn frame(
    to: &To,
    title: &str,
    control: Option<&gtk::Widget>,
    page: &gtk::Widget,
    (settings, words): (&'static str, &str),
) -> gtk::Widget {
    let head = gtk::Box::new(Orientation::Horizontal, 12);
    head.add_css_class("panel-head");
    let name = ui::heading(title);
    name.set_hexpand(true);
    name.set_xalign(0.0);
    head.append(&name);
    if let Some(control) = control {
        control.set_valign(Align::Center);
        head.append(control);
    }
    let more = ui::button(words, Variant::Ghost);
    ui::dress(&more, Variant::Ghost, Size::Small);
    more.add_css_class("panel-more");
    more.set_halign(Align::Start);
    let open = to.open.clone();
    more.connect_clicked(move |_| open(settings));
    let column = gtk::Box::new(Orientation::Vertical, 10);
    column.append(&head);
    column.append(page);
    column.append(&more);
    column.upcast()
}

/// A line that can be pressed as a whole.
struct Choice<'a> {
    icon: &'a str,
    name: &'a str,
    detail: &'a str,
    /// Whether it's the one in use, of several that can be.
    on: Option<bool>,
    /// What stands at its end in place of the mark that it's on.
    end: Option<gtk::Widget>,
}

impl Choice<'_> {
    fn button(&self) -> gtk::Button {
        let line = gtk::Box::new(Orientation::Horizontal, 12);
        let image = ui::icon(self.icon);
        image.set_pixel_size(18);
        line.append(&image);
        let words = gtk::Box::new(Orientation::Vertical, 1);
        words.set_hexpand(true);
        words.set_valign(Align::Center);
        // Names come from elsewhere: one line, and never markup.
        for (text, class) in [(self.name, "ui-name"), (self.detail, "ui-detail")] {
            if !text.is_empty() {
                let label = gtk::Label::new(Some(text));
                label.set_single_line_mode(true);
                label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                label.set_xalign(0.0);
                label.add_css_class(class);
                words.append(&label);
            }
        }
        line.append(&words);
        match &self.end {
            Some(end) => line.append(end),
            None if self.on == Some(true) => line.append(&ui::icon("lucide-check-symbolic")),
            None => (),
        }
        let button = gtk::Button::builder()
            .child(&line)
            .css_classes(["panel-choice"])
            .accessible_role(match self.on {
                Some(_) => AccessibleRole::Radio,
                None => AccessibleRole::Button,
            })
            .build();
        button.update_property(&[Property::Label(self.name)]);
        if !self.detail.is_empty() {
            button.update_property(&[Property::Description(self.detail)]);
        }
        if let Some(on) = self.on {
            let checked = match on {
                true => gtk::AccessibleTristate::True,
                false => gtk::AccessibleTristate::False,
            };
            button.update_state(&[State::Checked(checked)]);
        }
        button
    }
}

/// The lines of a panel, close to each other.
fn choices() -> gtk::Box {
    gtk::Box::new(Orientation::Vertical, 2)
}

/// A question in the panel's own place, before something is done that can't be taken back so easily.
#[derive(Debug, Clone, Default)]
struct Question {
    root: gtk::Box,
    no: Rc<RefCell<Option<gtk::Button>>>,
}

impl Question {
    fn new() -> Question {
        let root = gtk::Box::new(Orientation::Vertical, 8);
        root.set_visible(false);
        Question {
            root,
            no: Rc::default(),
        }
    }

    /// Asks with `words`. `done` gets whether the person said `yes`.
    fn ask(&self, words: &str, yes: &str, done: impl Fn(bool) + 'static) {
        ui::clear(&self.root);
        self.root.append(&ui::notice(words, Tone::Warning));
        let buttons = gtk::Box::new(Orientation::Horizontal, 8);
        buttons.set_halign(Align::End);
        let done = Rc::new(done);
        for (word, variant, said) in [
            ("Cancel", Variant::Outline, false),
            (yes, Variant::Destructive, true),
        ] {
            let button = ui::button(word, variant);
            ui::dress(&button, variant, Size::Small);
            let (root, done) = (self.root.clone(), done.clone());
            button.connect_clicked(move |_| {
                root.set_visible(false);
                done(said);
            });
            buttons.append(&button);
            if !said {
                self.no.replace(Some(button));
            }
        }
        self.root.append(&buttons);
        self.root.set_visible(true);
        if let Some(no) = &*self.no.borrow() {
            no.grab_focus();
        }
    }
}
