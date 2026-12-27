//! What is behind the bell: "Do not disturb", and all notifications that the person hasn't removed, by program.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::{Align, Orientation, glib};
use skyarch_ui::{self as ui, Row, Size, Variant};

use super::Notes;
use super::card::{Place, card, line};

/// How many of one program show before the rest is asked for.
const SHOWN: usize = 3;
const ICON: i32 = 18;

/// The list, for as long as it is open.
pub struct List {
    notes: Rc<Notes>,
    root: gtk::Box,
    clear: gtk::Button,
    all: gtk::Box,
    /// The programs of which all show.
    whole: RefCell<HashSet<String>>,
}

impl List {
    pub fn new(notes: &Rc<Notes>) -> Rc<List> {
        let root = gtk::Box::new(Orientation::Vertical, 8);
        root.add_css_class("notices-list");
        let head = gtk::Box::new(Orientation::Horizontal, 8);
        head.add_css_class("panel-head");
        let title = line("Notifications", "ui-name");
        title.set_hexpand(true);
        head.append(&title);
        let clear = ui::button("Clear all", Variant::Ghost);
        ui::dress(&clear, Variant::Ghost, Size::Small);
        head.append(&clear);
        root.append(&head);

        let quiet = ui::switch();
        quiet.set_active(notes.is_quiet());
        quiet.set_sensitive(notes.settings.is_some());
        let row = Row::new("Do not disturb", "New ones only wait here").with(&quiet);
        row.root().add_css_class("notices-quiet");
        root.append(row.root());
        let of = Rc::downgrade(notes);
        quiet.connect_active_notify(move |quiet| {
            if let Some(notes) = of.upgrade()
                && notes.is_quiet() != quiet.is_active()
            {
                notes.set_quiet(quiet.is_active());
            }
        });
        let all = gtk::Box::new(Orientation::Vertical, 12);
        root.append(&all);

        let of = Rc::downgrade(notes);
        clear.connect_clicked(move |_| {
            if let Some(notes) = of.upgrade() {
                notes.clear();
            }
        });
        notes.list_opened();
        let list = Rc::new(List {
            notes: notes.clone(),
            root,
            clear,
            all,
            whole: RefCell::default(),
        });
        list.fill();
        list
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// Shows how it stands now.
    pub fn fill(self: &Rc<Self>) {
        ui::clear(&self.all);
        let desk = self.notes.desk.borrow();
        self.clear.set_visible(desk.has_programs());
        if desk.is_empty() {
            self.all
                .append(&ui::nothing("lucide-bell-symbolic", "No notifications"));
            return;
        }
        for group in desk.all() {
            let from = &group[0].note.from;
            let (name, icon) = self.notes.who(from);
            let of_app = gtk::Box::new(Orientation::Vertical, 6);
            let head = gtk::Box::new(Orientation::Horizontal, 8);
            head.add_css_class("notices-of");
            let image = ui::icon("");
            image.set_pixel_size(ICON);
            icon.show(&image);
            head.append(&image);
            let title = line(&name, "ui-name");
            title.set_hexpand(true);
            head.append(&title);
            let ids: Vec<u32> = group.iter().map(|kept| kept.note.id).collect();
            if ids.len() > 1 {
                let clear = ui::icon_button("lucide-x-symbolic", &format!("Remove all of {name}"));
                clear.add_css_class("notice-close");
                clear.set_valign(Align::Center);
                let of = Rc::downgrade(&self.notes);
                clear.connect_clicked(move |_| {
                    if let Some(notes) = of.upgrade() {
                        notes.dismiss(&ids);
                    }
                });
                head.append(&clear);
            }
            of_app.append(&head);
            let key = from.key().to_owned();
            let shown = match self.whole.borrow().contains(&key) {
                true => group.len(),
                false => group.len().min(SHOWN),
            };
            for kept in &group[..shown] {
                of_app.append(&card(&self.notes, kept, Place::List, |_| ()));
            }
            if shown < group.len() {
                let more = ui::button(&format!("{} more", group.len() - shown), Variant::Ghost);
                ui::dress(&more, Variant::Ghost, Size::Small);
                more.set_halign(Align::Start);
                let list: Weak<List> = Rc::downgrade(self);
                more.connect_clicked(move |_| {
                    let (list, key) = (list.clone(), key.clone());
                    // The button goes with it.
                    glib::idle_add_local_once(move || {
                        if let Some(list) = list.upgrade() {
                            list.whole.borrow_mut().insert(key);
                            list.fill();
                        }
                    });
                });
                of_app.append(&more);
            }
            self.all.append(&of_app);
        }
    }
}

impl Drop for List {
    fn drop(&mut self) {
        self.notes.list_closed();
    }
}
