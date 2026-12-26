//! An app's menu in the panel, in skyarch's look: a level at a time, with a way back. Under it, apart from
//! what the app says, is skyarch's own line about the app.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk::accessible::State;
use gtk::prelude::*;
use gtk::{AccessibleRole, Orientation, glib};
use skyarch_tray::{Item, Kind, Level, MenuItem, NoMenu, Tray};
use skyarch_ui as ui;

use super::entry::Icon;
use super::panel::{Panel, line, pin_words};
use super::{Status, kept, look};
use crate::tasks::activation_token;

/// How deep a menu may go: one can go on without an end.
const DEEPEST: usize = 8;

/// A menu that shows. The app is told when it goes.
pub struct Menu {
    inner: Rc<Inner>,
    watching: glib::JoinHandle<()>,
}

struct Inner {
    root: gtk::Box,
    list: gtk::Box,
    status: Rc<Status>,
    tray: Tray,
    item: Item,
    panel: Weak<Panel>,
    /// The items whose levels are open, with their names: the last is what shows.
    path: RefCell<Vec<(i32, String)>>,
    shown: RefCell<Option<Level>>,
    /// Counts the readings: an answer to an earlier one is too late.
    readings: Cell<u64>,
}

impl Drop for Menu {
    fn drop(&mut self) {
        self.watching.abort();
        self.inner.tray.closed(self.inner.item.key, 0);
    }
}

impl Menu {
    pub fn new(status: &Rc<Status>, item: Item, panel: &Rc<Panel>) -> Menu {
        let root = gtk::Box::new(Orientation::Vertical, 6);
        let head = gtk::Box::new(Orientation::Horizontal, 10);
        head.add_css_class("panel-head");
        let image = ui::icon("");
        let icon = Icon::App {
            name: item.icon.name.clone(),
            picture: item.icon.picture.clone(),
            of: item.program.clone(),
        };
        look::show(&image, &icon, 18, &status.tasks);
        head.append(&image);
        let words = gtk::Box::new(Orientation::Vertical, 0);
        words.append(&line(&item.name, "ui-name"));
        // An icon can be called anything; its program can't.
        if !item.program.is_empty() && !item.program.eq_ignore_ascii_case(&item.name) {
            words.append(&line(&format!("From {}", item.program), "ui-detail"));
        }
        head.append(&words);
        root.append(&head);
        let list: gtk::Box = glib::Object::builder()
            .property("orientation", Orientation::Vertical)
            .property("accessible-role", AccessibleRole::Menu)
            .build();
        list.add_css_class("status-menu");
        ui::speak(&list, &format!("Menu of {}", item.name));
        root.append(&list);
        if kept::can_be(&item.id) {
            root.append(&ui::separator(Orientation::Horizontal));
            let pinned = status.is_pinned(&item);
            let (icon, words) = pin_words(pinned);
            let content = gtk::Box::new(Orientation::Horizontal, 8);
            content.append(&ui::icon(icon));
            content.append(&line(words, "ui-name"));
            let pin = gtk::Button::builder()
                .child(&content)
                .css_classes(["status-item"])
                .build();
            let (status, panel, its) = (status.clone(), Rc::downgrade(panel), item.clone());
            pin.connect_clicked(move |_| {
                status.set_pinned(&its, !pinned);
                if let Some(panel) = panel.upgrade() {
                    panel.close();
                }
            });
            root.append(&pin);
        }
        let inner = Rc::new(Inner {
            root,
            list,
            status: status.clone(),
            tray: status.tray.clone(),
            item,
            panel: Rc::downgrade(panel),
            path: RefCell::default(),
            shown: RefCell::default(),
            readings: Cell::new(0),
        });
        let changes = inner.tray.watch_menu(inner.item.key);
        let menu = Rc::downgrade(&inner);
        let watching = glib::spawn_future_local(async move {
            while changes.recv().await.is_ok() {
                let Some(menu) = menu.upgrade() else { return };
                menu.read();
            }
        });
        if inner.item.has_menu {
            inner.list.append(&ui::spinner());
            inner.tray.opened(inner.item.key, 0);
            inner.read();
        } else {
            inner.offer_own();
        }
        Menu { inner, watching }
    }

    pub fn root(&self) -> &gtk::Box {
        &self.inner.root
    }
}

impl Inner {
    /// An app without a menu to draw may have one that it opens itself.
    fn offer_own(self: &Rc<Self>) {
        let open = gtk::Button::builder()
            .child(&line("Open the app's own menu", "ui-name"))
            .css_classes(["status-item"])
            .accessible_role(AccessibleRole::MenuItem)
            .build();
        let menu = Rc::downgrade(self);
        open.connect_clicked(move |_| {
            let Some(menu) = menu.upgrade() else { return };
            menu.close();
            let (tray, key) = (menu.tray.clone(), menu.item.key);
            glib::spawn_future_local(async move { tray.own_menu(key).await });
        });
        self.list.append(&open);
    }

    fn close(&self) {
        if let Some(panel) = self.panel.upgrade() {
            panel.close();
        }
    }

    /// Reads the level that is open, and shows it when it's there.
    fn read(self: &Rc<Self>) {
        let reading = self.readings.get() + 1;
        self.readings.set(reading);
        let parent = self.path.borrow().last().map_or(0, |(id, _)| *id);
        let (menu, tray, key) = (Rc::downgrade(self), self.tray.clone(), self.item.key);
        glib::spawn_future_local(async move {
            let level = tray.menu(key, parent).await;
            if let Some(menu) = menu.upgrade().filter(|it| it.readings.get() == reading) {
                menu.show(level);
            }
        });
    }

    fn show(self: &Rc<Self>, level: Level) {
        if self.shown.borrow().as_ref() == Some(&level) {
            return;
        }
        // The focus stays on the line it was on.
        let focused = children(&self.list)
            .position(|child| child.has_focus() || child.focus_child().is_some());
        let first = self.shown.borrow().is_none();
        ui::clear(&self.list);
        if let Some((_, name)) = self.path.borrow().last() {
            self.list.append(&self.back(name));
        }
        match &level {
            Ok(items) if items.is_empty() => {
                self.list
                    .append(&ui::muted("There is nothing in this menu."));
            }
            Ok(items) => {
                for item in items {
                    self.list.append(&self.line(item));
                }
            }
            Err(why) => {
                let words = match why {
                    NoMenu::Silent => format!("{} doesn't answer.", self.item.name),
                    NoMenu::Broken => "This menu can't be shown.".to_owned(),
                };
                let words = ui::muted(&words);
                words.set_wrap(true);
                self.list.append(&words);
            }
        }
        *self.shown.borrow_mut() = Some(level);
        let to = children(&self.list).nth(focused.unwrap_or(0));
        if focused.is_some() || first {
            match to {
                Some(line) if line.grab_focus() => (),
                _ => {
                    self.list.child_focus(gtk::DirectionType::TabForward);
                }
            }
        }
    }

    fn back(self: &Rc<Self>, name: &str) -> gtk::Button {
        let content = gtk::Box::new(Orientation::Horizontal, 8);
        content.append(&ui::icon("lucide-chevron-left-symbolic"));
        content.append(&line(name, "ui-name"));
        let button = gtk::Button::builder()
            .child(&content)
            .css_classes(["status-item", "back"])
            .accessible_role(AccessibleRole::MenuItem)
            .build();
        ui::speak(&button, &format!("Back from {name}"));
        let menu = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            let Some(menu) = menu.upgrade() else { return };
            let left = menu.path.borrow_mut().pop();
            if let Some((id, _)) = left {
                menu.tray.closed(menu.item.key, id);
            }
            menu.turn();
        });
        button
    }

    /// Another level than the one that shows.
    fn turn(self: &Rc<Self>) {
        self.shown.take();
        self.read();
    }

    fn line(self: &Rc<Self>, item: &MenuItem) -> gtk::Widget {
        if item.kind == Kind::Separator {
            return ui::separator(Orientation::Horizontal).upcast();
        }
        let content = gtk::Box::new(Orientation::Horizontal, 8);
        let (role, on) = match item.kind {
            Kind::Check(on) => (AccessibleRole::MenuItemCheckbox, Some(on)),
            Kind::Radio(on) => (AccessibleRole::MenuItemRadio, Some(on)),
            _ => (AccessibleRole::MenuItem, None),
        };
        let icon = Icon::App {
            name: item.icon_name.clone(),
            picture: item.picture.clone(),
            of: String::new(),
        };
        if let Some(on) = on {
            let mark = ui::icon("lucide-check-symbolic");
            // Its room stays, so that the words are in a line.
            mark.set_opacity(if on { 1.0 } else { 0.0 });
            content.append(&mark);
        } else if item.icon_name.is_some() || item.picture.is_some() {
            let image = ui::icon("");
            if look::show(&image, &icon, 16, &self.status.tasks) {
                content.append(&image);
            }
        }
        let words = line(&item.label, "ui-name");
        words.set_hexpand(true);
        content.append(&words);
        if item.kind == Kind::More {
            content.append(&ui::icon("lucide-chevron-right-symbolic"));
        }
        let button = gtk::Button::builder()
            .child(&content)
            .css_classes(["status-item"])
            .accessible_role(role)
            .sensitive(item.enabled)
            .build();
        ui::speak(&button, &item.label);
        if let Some(on) = on {
            button.update_state(&[State::Checked(match on {
                true => gtk::AccessibleTristate::True,
                false => gtk::AccessibleTristate::False,
            })]);
        }
        let (menu, id, kind) = (Rc::downgrade(self), item.id, item.kind);
        let label = item.label.clone();
        button.connect_clicked(move |_| {
            let Some(menu) = menu.upgrade() else { return };
            if kind == Kind::More {
                if menu.path.borrow().len() < DEEPEST {
                    menu.path.borrow_mut().push((id, label.clone()));
                    menu.tray.opened(menu.item.key, id);
                    menu.turn();
                }
                return;
            }
            // For this press, so before the panel goes.
            let token = activation_token().map(String::from);
            menu.tray.chosen(menu.item.key, id, token);
            menu.close();
        });
        button.upcast()
    }
}

fn children(list: &gtk::Box) -> impl Iterator<Item = gtk::Widget> {
    std::iter::successors(list.first_child(), |child| child.next_sibling())
}
