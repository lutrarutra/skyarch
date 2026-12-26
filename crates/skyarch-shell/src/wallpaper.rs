//! The wallpaper: a sun setting over the sea under the real night sky (`skyarch-wallpaper` draws it).
//!
//! One layer-shell surface per monitor, on the background layer under everything. Dark and light
//! follow the desktop's colour scheme.
//!
//! The city is the `sky-city` setting, or the system timezone's city when that is empty. The
//! stars move a quarter of a degree a minute, so the sky is drawn again every minute.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, gdk, gio, glib};
use gtk4_layer_shell::{Edge, Layer, LayerShell};
use skyarch_sky::Place;
use skyarch_wallpaper::{DARK, LIGHT, LINES, draw, find_place};

/// How often the stars move on, at their pace.
const REDRAW: Duration = Duration::from_secs(60);

/// The wallpapers of all monitors, and what they show.
pub struct Wallpapers {
    app: Application,
    place: RefCell<Place>,
    dark: Cell<bool>,
    areas: RefCell<Vec<(ApplicationWindow, gtk::DrawingArea)>>,
}

impl std::fmt::Debug for Wallpapers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wallpapers")
            .field("place", &self.place.borrow().name)
            .field("dark", &self.dark.get())
            .finish_non_exhaustive()
    }
}

impl Wallpapers {
    /// The wallpapers for the city `city` names (empty: the system timezone's); none placed yet.
    pub fn new(app: &Application, city: &str) -> Rc<Wallpapers> {
        let wallpapers = Rc::new(Wallpapers {
            app: app.clone(),
            place: RefCell::new(find_place(city)),
            dark: Cell::new(true),
            areas: RefCell::default(),
        });
        wallpapers.follow_color_scheme();
        let weak = Rc::downgrade(&wallpapers);
        glib::timeout_add_local(REDRAW, move || match weak.upgrade() {
            Some(wallpapers) => {
                wallpapers.redraw();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        wallpapers
    }

    /// One wallpaper per monitor, replacing those there were.
    pub fn place(self: &Rc<Self>, monitors: &gio::ListModel) {
        self.remove();
        let areas = monitors
            .iter::<gdk::Monitor>()
            .flatten()
            .map(|monitor| self.make(&monitor))
            .collect();
        *self.areas.borrow_mut() = areas;
    }

    /// Takes the wallpapers away.
    pub fn remove(&self) {
        for (window, _) in self.areas.borrow_mut().drain(..) {
            window.close();
        }
    }

    /// What the wallpaper of `monitor` shows, to draw elsewhere too.
    pub fn picture(&self, monitor: &gdk::Monitor) -> Option<gdk::Paintable> {
        let areas = self.areas.borrow();
        let area = areas
            .iter()
            .find(|(window, _)| window.monitor().as_ref() == Some(monitor));
        area.map(|(_, area)| gtk::WidgetPaintable::new(Some(area)).upcast())
    }

    /// Shows the sky over another city (empty: the system timezone's).
    pub fn set_city(&self, city: &str) {
        *self.place.borrow_mut() = find_place(city);
        self.redraw();
    }

    fn redraw(&self) {
        for (_, area) in self.areas.borrow().iter() {
            area.queue_draw();
        }
    }

    fn make(self: &Rc<Self>, monitor: &gdk::Monitor) -> (ApplicationWindow, gtk::DrawingArea) {
        let window = ApplicationWindow::new(&self.app);
        window.add_css_class("wallpaper");
        window.set_title(Some("skyarch wallpaper"));
        window.init_layer_shell();
        window.set_layer(Layer::Background);
        window.set_namespace(Some("skyarch-wallpaper"));
        window.set_monitor(Some(monitor));
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        // Under the bar and the dock too: their room is theirs to keep free of windows, not of
        // the wallpaper.
        window.set_exclusive_zone(-1);

        // A picture, nothing to read: out of what AT-SPI shows.
        let area: gtk::DrawingArea = glib::Object::builder()
            .property("accessible-role", gtk::AccessibleRole::Presentation)
            .property("hexpand", true)
            .property("vexpand", true)
            .build();
        let weak = Rc::downgrade(self);
        area.set_draw_func(move |_, cr, width, height| {
            if let Some(wallpapers) = weak.upgrade() {
                let palette = if wallpapers.dark.get() { &DARK } else { &LIGHT };
                draw(
                    cr,
                    (f64::from(width), f64::from(height)),
                    palette,
                    &wallpapers.place.borrow(),
                    skyarch_sky::julian_day(SystemTime::now()),
                    LINES,
                );
            }
        });
        window.set_child(Some(&area));
        window.present();
        (window, area)
    }

    /// Dark or light as the desktop is, redrawn when it changes.
    fn follow_color_scheme(self: &Rc<Self>) {
        let Some(settings) = gtk::Settings::default() else {
            return;
        };
        if settings
            .find_property(skyarch_settings::logo::SCHEME)
            .is_none()
        {
            return;
        }
        self.dark.set(crate::is_dark());
        let weak = Rc::downgrade(self);
        settings.connect_notify_local(Some(skyarch_settings::logo::SCHEME), move |_, _| {
            if let Some(wallpapers) = weak.upgrade() {
                wallpapers.dark.set(crate::is_dark());
                wallpapers.redraw();
            }
        });
    }
}
