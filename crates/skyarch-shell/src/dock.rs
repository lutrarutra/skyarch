//! The dock: a layer-shell surface at the bottom of each monitor with the pinned apps, then the
//! other apps that have windows (see `shelf`). Off by default (the `dock` setting): the bar shows
//! the windows by workspace either way.
//!
//! A click on an app with no window starts it; on one with windows, it focuses the one used last,
//! and, when the app already has focus, its others in turn. A middle click opens another window.
//! The right button's menu opens a new window, keeps the app in the dock or removes it, and
//! hides, shows and closes its windows. A hidden one comes back by a click once the app has no other to go
//! to. Every app is a toggle button named after the app: AT-SPI reports the one
//! with the focused window as pressed, and its description says how many windows it has, so the
//! agent reads the dock as a person sees it.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Align, Application, ApplicationWindow, Orientation, ToggleButton, gdk, gio, glib};
use gtk4_layer_shell::{Edge, Layer, LayerShell};
use skyarch_settings::app_icon::AppIcon;

use crate::cover::{self, Look, Over};
use crate::shelf::Entry;
use crate::tasks::{Tasks, app_menu, fill_menu};

/// Icon size, in layout pixels.
const ICON: i32 = 32;
/// The gap between the dock and the bottom edge, in layout pixels.
const MARGIN: i32 = 6;
/// How long an app started from the dock shows as starting, at most, before its first window.
const STARTING: Duration = Duration::from_secs(15);

/// The docks of all monitors, and what they show.
pub struct Docks {
    app: Application,
    tasks: Rc<Tasks>,
    /// Apps started from the dock whose first window hasn't opened yet.
    starting: RefCell<HashSet<String>>,
    entries: RefCell<Vec<Entry>>,
    docks: RefCell<Vec<Dock>>,
}

impl Docks {
    pub fn new(app: &Application, tasks: &Rc<Tasks>) -> Rc<Docks> {
        Rc::new(Docks {
            app: app.clone(),
            tasks: tasks.clone(),
            starting: RefCell::default(),
            entries: RefCell::default(),
            docks: RefCell::default(),
        })
    }

    /// One dock per monitor, replacing those there were.
    pub fn place(self: &Rc<Self>, monitors: &gio::ListModel) {
        self.remove();
        let docks = monitors
            .iter::<gdk::Monitor>()
            .flatten()
            .map(|monitor| Dock::new(&self.app, &monitor))
            .collect();
        *self.docks.borrow_mut() = docks;
        self.refresh();
    }

    /// Takes the docks away.
    pub fn remove(&self) {
        for dock in self.docks.borrow_mut().drain(..) {
            dock.close();
        }
    }

    /// Closes the docks' menus if one lies over some of an approval, and says whether one did, or a dock
    /// does.
    pub fn uncover(&self, look: Option<&Look>) -> Over {
        let docks = self.docks.borrow();
        let over = docks
            .iter()
            .map(|dock| cover::uncover_menus(look, &dock.window, &dock.shelf));
        over.max().unwrap_or(Over::Nothing)
    }

    /// Shows the apps and windows as they are now.
    pub fn refresh(self: &Rc<Self>) {
        let entries = self.tasks.entries();
        self.starting.borrow_mut().retain(|key| {
            entries
                .iter()
                .any(|e| &e.key == key && e.windows.is_empty())
        });
        for dock in self.docks.borrow().iter() {
            dock.show(self, &entries, &self.starting.borrow());
        }
        *self.entries.borrow_mut() = entries;
    }

    fn entry(&self, key: &str) -> Option<Entry> {
        self.entries.borrow().iter().find(|e| e.key == key).cloned()
    }

    /// A click: focus the app's next window on this workspace, or start it here. One on another workspace
    /// stays there.
    fn activate(self: &Rc<Self>, key: &str) {
        let Some(entry) = self.entry(key) else { return };
        let here = crate::tasks::place(false);
        let entry = here.map_or(entry.clone(), |here| entry.on(&here));
        if entry.windows.is_empty() {
            self.launch(key);
        } else {
            self.tasks.activate(&entry);
        }
    }

    /// Starts the app (another window of it, if it has some).
    fn launch(self: &Rc<Self>, key: &str) {
        let Some(app) = self.entry(key).and_then(|e| e.app) else {
            return;
        };
        if !self.tasks.launch(&app, false) {
            return;
        }
        self.starting.borrow_mut().insert(key.to_owned());
        self.refresh();
        let docks = Rc::downgrade(self);
        let key = key.to_owned();
        glib::timeout_add_local_once(STARTING, move || {
            if let Some(docks) = docks.upgrade()
                && docks.starting.borrow_mut().remove(&key)
            {
                docks.refresh();
            }
        });
    }
}

/// One monitor's dock.
struct Dock {
    window: ApplicationWindow,
    shelf: gtk::Box,
    /// Between the pinned apps and the others.
    separator: gtk::Separator,
    items: RefCell<Vec<Item>>,
}

struct Item {
    key: String,
    button: ToggleButton,
    image: gtk::Image,
    dot: gtk::Box,
    menu: gtk::Popover,
    icon: RefCell<Option<AppIcon>>,
}

impl Dock {
    fn new(app: &Application, monitor: &gdk::Monitor) -> Dock {
        let window = ApplicationWindow::new(app);
        window.add_css_class("dock");
        window.set_title(Some("skyarch dock"));
        window.init_layer_shell();
        window.set_layer(Layer::Top);
        window.set_namespace(Some("skyarch-dock"));
        window.set_monitor(Some(monitor));
        window.set_anchor(Edge::Bottom, true);
        window.set_margin(Edge::Bottom, MARGIN);
        window.auto_exclusive_zone_enable();

        let shelf: gtk::Box = glib::Object::builder()
            .property("orientation", Orientation::Horizontal)
            .property("spacing", 2)
            .property("accessible-role", gtk::AccessibleRole::Toolbar)
            .build();
        shelf.add_css_class("shelf");
        shelf.update_property(&[gtk::accessible::Property::Label("Dock")]);
        let separator = gtk::Separator::new(Orientation::Vertical);
        separator.set_visible(false);
        shelf.append(&separator);
        window.set_child(Some(&shelf));
        window.present();
        Dock {
            window,
            shelf,
            separator,
            items: RefCell::default(),
        }
    }

    fn close(&self) {
        for item in self.items.borrow_mut().drain(..) {
            item.menu.unparent();
        }
        self.window.close();
    }

    fn show(&self, docks: &Rc<Docks>, entries: &[Entry], starting: &HashSet<String>) {
        let mut items = self.items.borrow_mut();
        items.retain(|item| {
            let keep = entries.iter().any(|e| e.key == item.key);
            if !keep {
                item.menu.unparent();
                self.shelf.remove(&item.button);
            }
            keep
        });
        let mut previous: Option<gtk::Widget> = None;
        let any_pinned = entries.iter().any(|e| e.pinned);
        let mut separated = false;
        for entry in entries {
            if !entry.pinned && any_pinned && !separated {
                self.shelf
                    .reorder_child_after(&self.separator, previous.as_ref());
                previous = Some(self.separator.clone().upcast());
                separated = true;
            }
            let index = match items.iter().position(|item| item.key == entry.key) {
                Some(index) => index,
                None => {
                    let item = Item::new(docks, &entry.key);
                    self.shelf.append(&item.button);
                    items.push(item);
                    items.len() - 1
                }
            };
            let item = &items[index];
            item.show(entry, starting.contains(&entry.key));
            self.shelf
                .reorder_child_after(&item.button, previous.as_ref());
            previous = Some(item.button.clone().upcast());
        }
        self.separator.set_visible(separated);
        // A window keeps the largest size it had; asking for none lets the dock shrink to its
        // items again when one goes.
        self.window.set_default_size(1, 1);
    }
}

impl Item {
    fn new(docks: &Rc<Docks>, key: &str) -> Item {
        let image = gtk::Image::new();
        image.set_pixel_size(ICON);
        let dot = gtk::Box::new(Orientation::Horizontal, 0);
        dot.add_css_class("dot");
        dot.set_halign(Align::Center);
        let column = gtk::Box::new(Orientation::Vertical, 3);
        column.append(&image);
        column.append(&dot);
        let button = ToggleButton::new();
        button.add_css_class("app");
        button.set_focus_on_click(false);
        button.set_child(Some(&column));

        let menu = gtk::Popover::new();
        menu.add_css_class("app-menu");
        menu.set_has_arrow(false);
        menu.set_position(gtk::PositionType::Top);
        menu.set_parent(&button);
        docks.tasks.follow_menu(&menu);
        let weak = Rc::downgrade(docks);
        let owned = key.to_owned();
        button.connect_clicked(move |button| {
            let Some(docks) = weak.upgrade() else { return };
            // The check follows Hyprland, not the click: put it back until Hyprland says.
            button.set_active(docks.entry(&owned).is_some_and(|e| e.focused()));
            docks.activate(&owned);
        });

        let middle = gtk::GestureClick::new();
        middle.set_button(gdk::BUTTON_MIDDLE);
        let weak = Rc::downgrade(docks);
        let owned = key.to_owned();
        middle.connect_released(move |_, _, _, _| {
            if let Some(docks) = weak.upgrade() {
                docks.launch(&owned);
            }
        });
        button.add_controller(middle);

        let secondary = gtk::GestureClick::new();
        secondary.set_button(gdk::BUTTON_SECONDARY);
        let weak = Rc::downgrade(docks);
        let owned = key.to_owned();
        let popover = menu.clone();
        secondary.connect_pressed(move |_, _, _, _| {
            if let Some(docks) = weak.upgrade()
                && let Some(entry) = docks.entry(&owned)
            {
                let items = app_menu(&docks.tasks, &entry, ("Keep in dock", "Remove from dock"));
                fill_menu(&popover, &entry.name, items);
                popover.popup();
            }
        });
        button.add_controller(secondary);

        Item {
            key: key.to_owned(),
            button,
            image,
            dot,
            menu,
            icon: RefCell::new(None),
        }
    }

    fn show(&self, entry: &Entry, starting: bool) {
        let icon = entry.app.as_ref().map(AppIcon::of);
        if *self.icon.borrow() != icon || self.image.storage_type() == gtk::ImageType::Empty {
            icon.clone().unwrap_or_default().show(&self.image);
            *self.icon.borrow_mut() = icon;
        }
        let count = entry.windows.len();
        let state = match count {
            0 if starting => "starting".to_owned(),
            0 => "not running".to_owned(),
            1 => "1 window".to_owned(),
            n => format!("{n} windows"),
        };
        let state = match entry.put_away().len() {
            0 => state,
            n if n == count => format!("{state}, hidden"),
            n => format!("{state}, {n} hidden"),
        };
        self.button
            .set_tooltip_text(Some(&format!("{} · {state}", entry.name)));
        self.button.update_property(&[
            gtk::accessible::Property::Label(&entry.name),
            gtk::accessible::Property::Description(&state),
        ]);
        self.button.set_active(entry.focused());
        set_class(&self.dot, "running", count > 0);
        set_class(&self.dot, "starting", starting && count == 0);
    }
}

fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}
