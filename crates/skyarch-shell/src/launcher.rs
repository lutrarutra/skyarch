//! The Apps menu: a button by the skyarch mark in the bar, and a sheet under it with the pinned
//! apps and a search of all installed apps. A click opens an app on the workspace the person is
//! on; with Super held, on the next free one (`apart`). The right button pins or unpins it.
//!
//! The sheet is a layer-shell surface of its own over the monitor (less the bar), not a popover:
//! Hyprland closes a popup at once that a key binding opened (no click or key press of its own),
//! and also when its parent asks for the keyboard. The surface takes the keyboard while it shows,
//! so typing searches at once; a click beside the sheet, Escape, or opening an app closes it.

use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Align, Application, ApplicationWindow, Orientation, gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use skyarch_apps::App;
use skyarch_settings::app_icon::AppIcon;

use crate::apart::{self, Super};
use crate::bar::Position;
use crate::cover::{self, Look};
use crate::password;
use crate::picture;
use crate::shortcuts;
use crate::tasks::{MenuItem, Tasks, fill_menu};

/// Pinned apps per row.
const COLUMNS: i32 = 3;
/// The most search results shown.
const RESULTS: usize = 8;
/// A pinned app's icon size, in layout pixels.
const PIN_ICON: i32 = 32;
/// The sheet's width, in layout pixels, whatever it lists.
const WIDTH: i32 = 316;
/// The gap between the bar and the sheet, and the least between the sheet and the monitor's
/// side, in layout pixels.
const GAP: i32 = 6;

pub struct Launcher {
    button: gtk::ToggleButton,
    window: ApplicationWindow,
    sheet: gtk::Box,
    tasks: Rc<Tasks>,
    search: gtk::SearchEntry,
    pinned: gtk::Box,
    pins: gtk::Grid,
    results: gtk::Box,
}

impl Launcher {
    pub fn new(app: &Application, monitor: &gdk::Monitor, tasks: &Rc<Tasks>) -> Rc<Launcher> {
        let button = gtk::ToggleButton::new();
        button.set_child(Some(&skyarch_ui::icon("lucide-layout-grid-symbolic")));
        button.add_css_class("apps");
        button.set_valign(Align::Center);
        shortcuts::follow(&button, |button| {
            button.set_tooltip_text(Some(&shortcuts::beside("Apps", "apps")));
        });
        button.update_property(&[gtk::accessible::Property::Label("Apps")]);
        button.set_focus_on_click(false);

        // Over the whole monitor but the bar (whose exclusive zone it keeps clear of), so that a
        // click beside the sheet lands on it and closes it.
        let window = ApplicationWindow::new(app);
        window.add_css_class("launcher-host");
        window.set_title(Some("skyarch apps"));
        window.init_layer_shell();
        window.set_layer(Layer::Overlay);
        window.set_namespace(Some("skyarch-apps"));
        window.set_monitor(Some(monitor));
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        window.set_hide_on_close(true);

        let root = gtk::Box::new(Orientation::Vertical, 0);
        let sheet: gtk::Box = glib::Object::builder()
            .property("orientation", Orientation::Vertical)
            .property("spacing", 12)
            .property("accessible-role", gtk::AccessibleRole::Dialog)
            .build();
        sheet.update_property(&[gtk::accessible::Property::Label("Apps")]);
        sheet.add_css_class("launcher");
        sheet.set_size_request(WIDTH, -1);
        sheet.set_halign(Align::Start);
        sheet.set_vexpand(true);
        root.append(&sheet);
        window.set_child(Some(&root));

        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Find an app"));
        search.update_property(&[gtk::accessible::Property::Label("Find an app")]);
        sheet.append(&search);

        let pinned = gtk::Box::new(Orientation::Vertical, 8);
        let heading = gtk::Label::new(Some("Pinned"));
        heading.add_css_class("heading");
        heading.set_halign(Align::Start);
        pinned.append(&heading);
        let pins = gtk::Grid::new();
        pins.set_column_homogeneous(true);
        pins.set_row_spacing(4);
        pins.set_column_spacing(4);
        pinned.append(&pins);
        sheet.append(&pinned);

        let results = gtk::Box::new(Orientation::Vertical, 2);
        results.set_visible(false);
        sheet.append(&results);

        let super_hint = apart::Hint::new();
        super_hint.root().set_halign(Align::Start);
        sheet.append(super_hint.root());

        let hint = gtk::Label::new(Some(
            "Type to search all apps · right-click to pin or unpin\nOr ask skyarch: “open the browser”",
        ));
        hint.add_css_class("hint");
        hint.set_halign(Align::Start);
        hint.set_xalign(0.0);
        sheet.append(&hint);

        let launcher = Rc::new(Launcher {
            button,
            window,
            sheet,
            tasks: tasks.clone(),
            search,
            pinned,
            pins,
            results,
        });

        // The button shows whether the sheet is open, and opens or closes it.
        let weak = Rc::downgrade(&launcher);
        launcher.button.connect_clicked(move |_| {
            if let Some(launcher) = weak.upgrade() {
                launcher.toggle();
            }
        });
        let button = launcher.button.clone();
        launcher
            .window
            .connect_visible_notify(move |window| button.set_active(window.is_visible()));
        // A click beside the sheet closes it.
        let beside = gtk::GestureClick::new();
        let weak = Rc::downgrade(&launcher);
        beside.connect_pressed(move |gesture, _, x, y| {
            let Some(launcher) = weak.upgrade() else {
                return;
            };
            let Some(root) = gesture.widget() else { return };
            let on_sheet = root
                .pick(x, y, gtk::PickFlags::DEFAULT)
                .is_some_and(|w| w == launcher.sheet || w.is_ancestor(&launcher.sheet));
            if !on_sheet {
                launcher.close();
            }
        });
        root.add_controller(beside);
        // Escape closes it, wherever the focus is.
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(&launcher);
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape
                && let Some(launcher) = weak.upgrade()
            {
                launcher.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        launcher.window.add_controller(keys);
        // Super with Enter in the field: the best match, on the next free workspace.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&launcher);
        keys.connect_key_pressed(move |_, key, _, held| {
            if !apart::is_apart(key, held) {
                return glib::Propagation::Proceed;
            }
            if let Some(launcher) = weak.upgrade()
                && let Some(app) = launcher.matches(&launcher.search.text()).into_iter().next()
            {
                launcher.open(&app, true);
            }
            glib::Propagation::Stop
        });
        launcher.search.add_controller(keys);
        let sheet = launcher.sheet.downgrade();
        apart::follow(&launcher.window, move |held| {
            let workspace = (held != Super::Up).then(apart::next).flatten();
            super_hint.light(workspace);
            if let (Some(number), Some(sheet)) = (workspace, sheet.upgrade()) {
                sheet.announce(
                    &apart::goes(number),
                    gtk::AccessibleAnnouncementPriority::Medium,
                );
            }
        });
        launcher.tasks.follow_menu(&launcher.window);

        let weak = Rc::downgrade(&launcher);
        launcher.search.connect_search_changed(move |_| {
            if let Some(launcher) = weak.upgrade() {
                launcher.refresh();
            }
        });
        // Enter opens the best match.
        let weak = Rc::downgrade(&launcher);
        launcher.search.connect_activate(move |search| {
            let Some(launcher) = weak.upgrade() else {
                return;
            };
            let best = launcher.matches(&search.text()).into_iter().next();
            if let Some(app) = best {
                launcher.open(&app, false);
            }
        });
        let weak = Rc::downgrade(&launcher);
        launcher.search.connect_stop_search(move |_| {
            if let Some(launcher) = weak.upgrade() {
                launcher.close();
            }
        });
        launcher
    }

    pub fn button(&self) -> &gtk::ToggleButton {
        &self.button
    }

    /// Puts the sheet by the bar: under it when the bar is at the top, over it at the bottom.
    pub fn set_position(&self, position: Position) {
        match position {
            Position::Top => {
                self.sheet.set_valign(Align::Start);
                self.sheet.set_margin_top(GAP);
                self.sheet.set_margin_bottom(0);
            }
            Position::Bottom => {
                self.sheet.set_valign(Align::End);
                self.sheet.set_margin_top(0);
                self.sheet.set_margin_bottom(GAP);
            }
        }
    }

    /// Opens or closes the sheet. It doesn't open while the password is asked for, or an area is drawn or a
    /// colour picked for a picture: it would take the keyboard, and the Escape that leaves those.
    pub fn toggle(self: &Rc<Self>) {
        if self.window.is_visible() {
            self.close();
            return;
        }
        if password::is_up() || picture::is_veiled() {
            // A toggle button looks pressed once clicked.
            self.button.set_active(false);
            return;
        }
        // Its left edge under the button's.
        let x = self
            .button
            .root()
            .and_then(|bar| {
                self.button
                    .compute_point(&bar, &gtk::graphene::Point::new(0.0, 0.0))
            })
            .map_or(GAP, |point| point.x() as i32);
        self.sheet.set_margin_start(x.max(GAP));
        self.search.set_text("");
        self.refresh();
        self.window.present();
        self.search.grab_focus();
    }

    pub fn is_open(&self) -> bool {
        self.window.is_visible()
    }

    pub fn close(&self) {
        self.window.set_visible(false);
    }

    /// Closes it if it, or a menu of it, lies over some of an approval, and says whether it did.
    pub fn uncover(&self, look: Option<&Look>) -> bool {
        cover::uncover(look, &self.window, &self.sheet, || self.close())
    }

    /// Takes the sheet's surface away with the bar.
    pub fn destroy(&self) {
        self.window.destroy();
    }

    /// Shows the pins and the matches as they are now, if the sheet is open.
    pub fn refresh_if_open(self: &Rc<Self>) {
        if self.window.is_visible() {
            self.refresh();
        }
    }

    fn refresh(self: &Rc<Self>) {
        let query = self.search.text();
        let searching = !query.trim().is_empty();
        self.pinned.set_visible(!searching);
        self.results.set_visible(searching);
        if searching {
            clear(&self.results);
            let matches = self.matches(&query);
            if matches.is_empty() {
                let none = gtk::Label::new(Some("No app matches"));
                none.add_css_class("hint");
                none.set_halign(Align::Start);
                self.results.append(&none);
            }
            for app in matches {
                self.results.append(&self.row(&app));
            }
        } else {
            clear(&self.pins);
            let pinned: Vec<App> = {
                let apps = self.tasks.apps();
                self.tasks
                    .pins()
                    .iter()
                    .filter_map(|id| apps.by_id(id).cloned())
                    .collect()
            };
            for (i, app) in pinned.iter().enumerate() {
                let i = i as i32;
                self.pins
                    .attach(&self.tile(app), i % COLUMNS, i / COLUMNS, 1, 1);
            }
            if pinned.is_empty() {
                let none = gtk::Label::new(Some("Nothing pinned yet"));
                none.add_css_class("hint");
                self.pins.attach(&none, 0, 0, COLUMNS, 1);
            }
        }
    }

    /// The apps matching `query` that menus show, best first, loose matches last.
    fn matches(&self, query: &str) -> Vec<App> {
        self.tasks
            .apps()
            .fuzzy_search(query)
            .into_iter()
            .filter(|app| !app.no_display)
            .take(RESULTS)
            .cloned()
            .collect()
    }

    fn open(&self, app: &App, apart: bool) {
        self.close();
        // While it has the keyboard Hyprland gives a new window none.
        WidgetExt::display(&self.window).sync();
        self.tasks.launch(app, apart);
    }

    /// A pinned app: its icon over its name.
    fn tile(self: &Rc<Self>, app: &App) -> gtk::Button {
        let column = gtk::Box::new(Orientation::Vertical, 6);
        column.append(&app_image(app, PIN_ICON));
        let name = gtk::Label::new(Some(&app.name));
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        name.set_max_width_chars(10);
        column.append(&name);
        let button = self.app_button(app, &column);
        button.add_css_class("pin");
        button
    }

    /// A search result: its icon, name and kind in a row.
    fn row(self: &Rc<Self>, app: &App) -> gtk::Button {
        let row = gtk::Box::new(Orientation::Horizontal, 10);
        row.append(&app_image(app, 20));
        let name = gtk::Label::new(Some(&app.name));
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        row.append(&name);
        if let Some(kind) = &app.generic_name {
            let kind = gtk::Label::new(Some(kind));
            kind.add_css_class("hint");
            kind.set_ellipsize(gtk::pango::EllipsizeMode::End);
            row.append(&kind);
        }
        let button = self.app_button(app, &row);
        button.add_css_class("result");
        button
    }

    /// A button that opens `app`, with a right button menu to open, pin or unpin it.
    fn app_button(self: &Rc<Self>, app: &App, child: &impl IsA<gtk::Widget>) -> gtk::Button {
        let button = gtk::Button::new();
        button.set_child(Some(child));
        button.update_property(&[
            gtk::accessible::Property::Label(&app.name),
            gtk::accessible::Property::Description(&apart::spoken()),
        ]);
        let weak = Rc::downgrade(self);
        let owned = app.clone();
        button.connect_clicked(move |_| {
            if let Some(launcher) = weak.upgrade() {
                launcher.open(&owned, apart::is_held());
            }
        });
        // A button takes Enter for a click only without other keys.
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        let owned = app.clone();
        keys.connect_key_pressed(move |_, key, _, held| {
            if !apart::is_apart(key, held) {
                return glib::Propagation::Proceed;
            }
            if let Some(launcher) = weak.upgrade() {
                launcher.open(&owned, true);
            }
            glib::Propagation::Stop
        });
        button.add_controller(keys);

        let menu = gtk::Popover::new();
        menu.add_css_class("app-menu");
        menu.set_has_arrow(false);
        menu.set_parent(&button);
        self.tasks.follow_menu(&menu);
        button.connect_destroy({
            let menu = menu.clone();
            move |_| menu.unparent()
        });
        let secondary = gtk::GestureClick::new();
        secondary.set_button(gdk::BUTTON_SECONDARY);
        let weak = Rc::downgrade(self);
        let owned = app.clone();
        secondary.connect_pressed(move |_, _, _, _| {
            let Some(launcher) = weak.upgrade() else {
                return;
            };
            let pinned = launcher.tasks.is_pinned(&owned.id);
            let open = {
                let weak = Rc::downgrade(&launcher);
                let app = owned.clone();
                move || {
                    if let Some(launcher) = weak.upgrade() {
                        launcher.open(&app, false);
                    }
                }
            };
            let pin = {
                let tasks = Rc::downgrade(&launcher.tasks);
                let id = owned.id.clone();
                move || {
                    if let Some(tasks) = tasks.upgrade() {
                        tasks.set_pinned(&id, !pinned);
                    }
                }
            };
            let items = vec![
                MenuItem::new("Open", "lucide-plus-symbolic", open),
                if pinned {
                    MenuItem::new("Unpin", "lucide-pin-off-symbolic", pin)
                } else {
                    MenuItem::new("Pin", "lucide-pin-symbolic", pin)
                },
            ];
            fill_menu(&menu, &owned.name, items);
            menu.popup();
        });
        button.add_controller(secondary);
        button
    }
}

fn app_image(app: &App, size: i32) -> gtk::Image {
    let image: gtk::Image = glib::Object::builder()
        .property("accessible-role", gtk::AccessibleRole::Presentation)
        .build();
    AppIcon::of(app).show(&image);
    image.set_pixel_size(size);
    image
}

fn clear(container: &impl IsA<gtk::Widget>) {
    let container = container.as_ref();
    while let Some(child) = container.first_child() {
        if let Some(grid) = container.downcast_ref::<gtk::Grid>() {
            grid.remove(&child);
        } else if let Some(list) = container.downcast_ref::<gtk::Box>() {
            list.remove(&child);
        } else {
            child.unparent();
        }
    }
}
