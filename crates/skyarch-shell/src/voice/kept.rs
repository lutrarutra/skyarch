//! What was dictated and isn't in its field, for the person to copy: the daemon tells of it once and keeps
//! it nowhere, so it stays until they copy it or close it, drop it with Super+Escape, or the screen is
//! locked. It lies where the sheet with what is heard is, and gives way to that. Unlike it, it takes clicks,
//! but never the keyboard: they go on typing where they are.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Align, Application, ApplicationWindow, Button, Label, Orientation, gdk};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use super::{BETWEEN, PILL, UNDER, WIDTH};
use crate::cover::{self, Going, Look};

/// How high the text may be before it scrolls, in layout pixels.
const HIGH: i32 = 260;

/// The card with it.
pub struct Kept {
    window: ApplicationWindow,
    why: Label,
    text: Label,
    copy: Button,
    /// Empty when there is nothing.
    words: RefCell<String>,
    /// It lay over an approval, and stays away until none waits.
    aside: Cell<bool>,
    /// It stays away while something is asked that it may not hide.
    held: Cell<bool>,
    /// The sheet is there.
    under: Cell<bool>,
    going: Going,
}

impl Kept {
    /// The card, hidden.
    pub fn new(app: &Application) -> Rc<Kept> {
        let window = ApplicationWindow::new(app);
        window.add_css_class("conversation-host");
        window.add_css_class("kept");
        window.set_title(Some("What you dictated"));
        window.init_layer_shell();
        window.set_namespace(Some("skyarch-kept"));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_anchor(Edge::Bottom, true);
        window.set_margin(Edge::Bottom, UNDER + PILL + BETWEEN);
        window.set_default_size(1, 1);

        let root: gtk::Box = gtk::glib::Object::builder()
            .property("orientation", Orientation::Vertical)
            .property("spacing", 8)
            .property("accessible-role", gtk::AccessibleRole::Status)
            .build();
        root.add_css_class("conversation");
        let label = |class: &str| {
            let label = Label::new(None);
            label.add_css_class(class);
            label.set_wrap(true);
            label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            label.set_xalign(0.0);
            label.set_size_request(WIDTH, -1);
            label
        };
        let why = label("state");
        root.append(&why);
        let text = label("words");
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroller.set_propagate_natural_height(true);
        scroller.set_max_content_height(HIGH);
        scroller.set_child(Some(&text));
        root.append(&scroller);
        let row = gtk::Box::new(Orientation::Horizontal, 8);
        row.set_halign(Align::End);
        let close = Button::with_label("Close");
        let copy = Button::with_label("Copy");
        copy.add_css_class("primary");
        row.append(&close);
        row.append(&copy);
        root.append(&row);
        window.set_child(Some(&root));

        let kept = Rc::new(Kept {
            window,
            why,
            text,
            copy,
            words: RefCell::default(),
            aside: Cell::default(),
            held: Cell::default(),
            under: Cell::default(),
            going: Going::default(),
        });
        let this = Rc::downgrade(&kept);
        close.connect_clicked(move |_| {
            if let Some(kept) = this.upgrade() {
                kept.drop_it();
            }
        });
        let this = Rc::downgrade(&kept);
        kept.copy.connect_clicked(move |_| {
            if let Some(kept) = this.upgrade() {
                kept.copy();
            }
        });
        kept
    }

    /// Who is told that it goes.
    pub fn going(&self) -> &Going {
        &self.going
    }

    /// Shows `text`, which isn't in its field because of `why`; under what is there already, if anything
    /// is. An empty one takes all of it away.
    pub fn keep(&self, text: &str, why: &str) {
        if text.is_empty() {
            return self.drop_it();
        }
        {
            let mut words = self.words.borrow_mut();
            if !words.is_empty() {
                words.push('\n');
            }
            words.push_str(text);
            self.text.set_text(&words);
        }
        self.why.set_text(why);
        self.settle();
    }

    fn copy(&self) {
        let clipboard = gdk::Display::default().map(|display| display.clipboard());
        if let Some(clipboard) = clipboard {
            clipboard.set_text(&self.words.borrow());
            self.drop_it();
        }
    }

    fn drop_it(&self) {
        self.words.borrow_mut().clear();
        self.text.set_text("");
        self.settle();
    }

    /// Goes away if it lies over some of an approval, and says whether it did.
    pub fn uncover(&self, look: Option<&Look>) -> bool {
        let Some(drawn) = self.window.child() else {
            return false;
        };
        cover::uncover(look, &self.window, &drawn, || {
            self.aside.set(true);
            self.settle();
        })
    }

    /// No approval waits any more.
    pub fn comes_back(&self) {
        self.aside.set(false);
        self.settle();
    }

    /// Stays away while `held`, as the password is asked for or a picture of the screen.
    pub fn hold(&self, held: bool) {
        self.held.set(held);
        self.settle();
    }

    /// Stays away while the sheet with what is heard is there.
    pub fn gives_way(&self, sheet: bool) {
        self.under.set(sheet);
        self.settle();
    }

    fn settle(&self) {
        let away = self.aside.get() || self.held.get() || self.under.get();
        let shows = !self.words.borrow().is_empty() && !away;
        if shows && !self.window.is_visible() {
            self.window.present();
        } else if !shows && self.window.is_visible() {
            self.going.hide(&self.window);
        }
    }
}
