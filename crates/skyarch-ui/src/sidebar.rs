//! A window's pages down its left side: groups of names with icons, and the page beside them.
//! Where the window is too narrow for both, the icons alone, with their names as tooltips.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk::accessible::{Property, Relation, State};
use gtk::prelude::*;
use gtk::{AccessibleRole, Label, Orientation, gdk, glib};

use crate::tabs::step;
use crate::{heading, icon, pages};

/// The names' width at the usual text size, as the stylesheet has it (`.ui-sidebar`), and the least
/// that is left for the page beside them. Under that, icons alone.
const WIDTH: f64 = 200.0;
const PAGE: f64 = 440.0;

/// A sidebar and the pages it switches.
pub struct Sidebar {
    root: gtk::Box,
    nav: gtk::Box,
    stack: gtk::Stack,
    entries: RefCell<Vec<Entry>>,
    headings: RefCell<Vec<Label>>,
    narrow: Cell<bool>,
}

struct Entry {
    name: String,
    title: String,
    button: gtk::ToggleButton,
    label: Label,
    /// Shown while something waits there.
    dot: gtk::Box,
}

impl std::fmt::Debug for Sidebar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sidebar")
            .field("stack", &self.stack)
            .finish_non_exhaustive()
    }
}

impl Sidebar {
    /// An empty one, named `spoken`. Keep it for as long as the window: it follows the page shown.
    pub fn new(spoken: &str) -> Rc<Sidebar> {
        let nav = gtk::Box::builder()
            .orientation(Orientation::Vertical)
            .accessible_role(AccessibleRole::TabList)
            .css_classes(["ui-sidebar"])
            .build();
        nav.update_property(&[Property::Label(spoken)]);
        let stack = pages();
        stack.set_hexpand(true);
        // As wide as the page in front needs, not the widest.
        stack.set_hhomogeneous(false);
        let shown = gtk::ScrolledWindow::new();
        shown.set_hscrollbar_policy(gtk::PolicyType::Never);
        shown.set_child(Some(&nav));
        let root = gtk::Box::new(Orientation::Horizontal, 0);
        root.append(&shown);
        root.append(&stack);
        let sidebar = Rc::new(Sidebar {
            root,
            nav,
            stack,
            entries: RefCell::default(),
            headings: RefCell::default(),
            narrow: Cell::new(false),
        });
        let this = Rc::downgrade(&sidebar);
        sidebar.stack.connect_visible_child_name_notify(move |_| {
            if let Some(this) = this.upgrade() {
                this.show_front();
            }
        });
        let keys = gtk::EventControllerKey::new();
        let this = Rc::downgrade(&sidebar);
        keys.connect_key_pressed(move |_, key, _, _| {
            match this.upgrade().is_some_and(|this| this.go(key)) {
                true => glib::Propagation::Stop,
                false => glib::Propagation::Proceed,
            }
        });
        sidebar.nav.add_controller(keys);
        let this = Rc::downgrade(&sidebar);
        sidebar.root.connect_realize(move |root| {
            let Some(surface) = root.native().and_then(|native| native.surface()) else {
                return;
            };
            let this = this.clone();
            surface.connect_layout(move |_, _, _| fit_soon(&this));
        });
        sidebar
    }

    /// The sidebar and the page beside it: the window's child.
    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// The pages: `set_visible_child_name` goes to one.
    pub fn stack(&self) -> &gtk::Stack {
        &self.stack
    }

    /// Starts a group of pages.
    pub fn group(&self, title: &str) {
        let title = heading(title);
        title.set_visible(!self.narrow.get());
        self.nav.append(&title);
        self.headings.borrow_mut().push(title);
    }

    /// Adds `child` as page `name`, and its entry at the end.
    pub fn add(&self, name: &str, title: &str, icon_name: &str, child: &impl IsA<gtk::Widget>) {
        let page = self.stack.add_titled(child, Some(name), title);
        let content = gtk::Box::new(Orientation::Horizontal, 10);
        let image = icon(icon_name);
        image.set_pixel_size(16);
        content.append(&image);
        let label = Label::new(Some(title));
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        content.append(&label);
        let dot = gtk::Box::new(Orientation::Horizontal, 0);
        dot.add_css_class("dot");
        dot.set_valign(gtk::Align::Center);
        dot.set_halign(gtk::Align::End);
        dot.set_hexpand(true);
        dot.set_visible(false);
        content.append(&dot);
        // Else the dot would have the whole sidebar take the room of the page.
        content.set_hexpand(false);
        let button = gtk::ToggleButton::builder()
            .accessible_role(AccessibleRole::Tab)
            .child(&content)
            .build();
        button.update_property(&[Property::Label(title)]);
        button.update_relation(&[Relation::Controls(&[page.upcast_ref()])]);
        if let Some(first) = self.entries.borrow().first() {
            button.set_group(Some(&first.button));
        }
        let (stack, shown) = (self.stack.downgrade(), name.to_owned());
        button.connect_toggled(move |button| {
            if button.is_active()
                && let Some(stack) = stack.upgrade()
            {
                stack.set_visible_child_name(&shown);
            }
        });
        self.nav.append(&button);
        self.entries.borrow_mut().push(Entry {
            name: name.to_owned(),
            title: title.to_owned(),
            button,
            label,
            dot,
        });
        self.show_front();
    }

    /// Shows a dot at the entry of page `name`, which means `spoken`; none, and it is gone.
    pub fn mark(&self, name: &str, spoken: Option<&str>) {
        let entries = self.entries.borrow();
        if let Some(entry) = entries.iter().find(|entry| entry.name == name) {
            entry.dot.set_visible(spoken.is_some());
            let spoken = spoken.unwrap_or_default();
            entry
                .button
                .update_property(&[Property::Description(spoken)]);
        }
    }

    fn show_front(&self) {
        let front = self.stack.visible_child_name();
        let narrow = self.narrow.get();
        for entry in self.entries.borrow().iter() {
            let active = front.as_deref() == Some(entry.name.as_str());
            entry.button.set_active(active);
            entry.button.update_state(&[State::Selected(Some(active))]);
            // One stop for the Tab key: the arrows go on from there.
            entry.button.set_focusable(active);
            entry.label.set_visible(!narrow);
            entry
                .button
                .set_tooltip_text(narrow.then_some(entry.title.as_str()));
        }
    }

    fn go(&self, key: gdk::Key) -> bool {
        let front = self.stack.visible_child_name();
        let entries = self.entries.borrow();
        let at = entries
            .iter()
            .position(|entry| front.as_deref() == Some(entry.name.as_str()));
        let Some(to) = at.and_then(|at| step(key, at, entries.len())) else {
            return false;
        };
        let (name, button) = (entries[to].name.clone(), entries[to].button.clone());
        drop(entries);
        self.stack.set_visible_child_name(&name);
        button.grab_focus();
        true
    }

    fn fit(&self) {
        let width = self.root.width();
        let narrow = width > 0 && f64::from(width) < WIDTH * crate::text_scale() + PAGE;
        if self.narrow.replace(narrow) != narrow {
            if narrow {
                self.nav.add_css_class("narrow");
            } else {
                self.nav.remove_css_class("narrow");
            }
            for heading in self.headings.borrow().iter() {
                heading.set_visible(!narrow);
            }
            self.show_front();
        }
    }
}

/// Fits the names once the window has laid itself out.
fn fit_soon(sidebar: &Weak<Sidebar>) {
    let sidebar = sidebar.clone();
    glib::idle_add_local_once(move || {
        if let Some(sidebar) = sidebar.upgrade() {
            sidebar.fit();
        }
    });
}
