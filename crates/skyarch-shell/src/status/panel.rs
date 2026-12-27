//! The panel at an entry: one for each bar, which shows a part's panel of the settings, an app's menu, or
//! what is behind the arrow.
//!
//! It is a layer-shell surface over the monitor, as the Apps menu is and for the same reasons
//! (`launcher`): it takes the keyboard while it shows, and a click beside it or Escape closes it.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk::accessible::Property;
use gtk::prelude::*;
use gtk::{Align, Application, ApplicationWindow, Orientation, gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use skyarch_settings::panel::{self as settings, About};
use skyarch_tray::Key;
use skyarch_ui::{self as ui, Toasts, Tone};

use super::entry::{Entry, Id, Opens, Place};
use super::menu::Menu;
use super::{Area, Status, kept, look};
use crate::bar::Position;
use crate::cover::Look;
use crate::notes::list::List;
use crate::{cover, overview, password, picture, tasks};

/// The surface's name. That it begins with skyarch's is what keeps agents out of it (skyarchd's `policy`),
/// and what it shows out of models' pictures (`own`).
const NAMESPACE: &str = "skyarch-panel";
/// The panel's width, and the gap between it and the bar or the monitor's side, in layout pixels.
const WIDTH: i32 = 340;
/// That of the notifications, which have more to say.
const WIDE: i32 = 400;
const GAP: i32 = 6;
/// What stays free of it above and below, the bar included.
const FREE: i32 = 120;

/// What the panel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// A part of the system.
    Part(About),
    /// The notifications.
    Notes,
    /// An app's menu.
    Menu(Key),
    /// That an app doesn't answer.
    Silent(Key),
    /// What isn't in the bar; or `all` there is, for the keyboard.
    Rest { all: bool },
}

type Heard = Box<dyn Fn()>;

pub struct Panel {
    status: Rc<Status>,
    area: Weak<Area>,
    window: ApplicationWindow,
    sheet: gtk::Box,
    back: gtk::Button,
    body: gtk::Box,
    toasts: Toasts,
    page: Cell<Option<Page>>,
    /// The list that the page was opened from.
    from: Cell<Option<Page>>,
    /// What the page needs for as long as it shows.
    kept: RefCell<Option<Box<dyn Any>>>,
    notes: RefCell<Option<Rc<List>>>,
    /// The entry it's at.
    at: glib::WeakRef<gtk::Widget>,
    listed: RefCell<Vec<Entry>>,
    /// The app whose pin was just pressed: the list is made anew, and the focus goes back there.
    pinning: Cell<Option<Id>>,
    opened: RefCell<Vec<Heard>>,
}

impl Panel {
    pub fn new(
        app: &Application,
        monitor: &gdk::Monitor,
        status: &Rc<Status>,
        area: &Weak<Area>,
    ) -> Rc<Panel> {
        let window = ApplicationWindow::new(app);
        window.add_css_class("status-host");
        window.set_title(Some("skyarch panel"));
        window.init_layer_shell();
        window.set_layer(Layer::Overlay);
        window.set_namespace(Some(NAMESPACE));
        window.set_monitor(Some(monitor));
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        window.set_hide_on_close(true);

        let body = gtk::Box::new(Orientation::Vertical, 0);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_height(true);
        let most = monitor.geometry().height() - FREE;
        scroller.set_max_content_height(most.max(200));
        scroller.set_child(Some(&body));
        let toasts = Toasts::new(&scroller);
        let back = ui::button_with_icon("lucide-arrow-left-symbolic", "Back", ui::Variant::Ghost);
        ui::dress(&back, ui::Variant::Ghost, ui::Size::Small);
        back.set_halign(Align::Start);
        let sheet: gtk::Box = glib::Object::builder()
            .property("orientation", Orientation::Vertical)
            .property("spacing", 6)
            .property("accessible-role", gtk::AccessibleRole::Dialog)
            .build();
        sheet.add_css_class("status-panel");
        sheet.set_size_request(WIDTH, -1);
        sheet.set_halign(Align::End);
        sheet.set_vexpand(true);
        sheet.append(&back);
        sheet.append(toasts.root());
        let root = gtk::Box::new(Orientation::Vertical, 0);
        root.append(&sheet);
        window.set_child(Some(&root));

        let panel = Rc::new(Panel {
            status: status.clone(),
            area: area.clone(),
            window,
            sheet,
            back,
            body,
            toasts,
            page: Cell::new(None),
            from: Cell::new(None),
            kept: RefCell::default(),
            notes: RefCell::default(),
            at: glib::WeakRef::new(),
            listed: RefCell::default(),
            pinning: Cell::new(None),
            opened: RefCell::default(),
        });
        panel.listen(&root);
        panel
    }

    fn listen(self: &Rc<Self>, root: &gtk::Box) {
        let panel = Rc::downgrade(self);
        self.back.connect_clicked(move |_| {
            if let Some(panel) = panel.upgrade() {
                panel.go_back();
            }
        });
        // Nothing of a page goes on while it doesn't show.
        let panel = Rc::downgrade(self);
        self.window.connect_visible_notify(move |window| {
            if let Some(panel) = panel.upgrade().filter(|_| !window.is_visible()) {
                panel.empty();
                panel.page.set(None);
                panel.leave();
            }
        });
        let beside = gtk::GestureClick::new();
        beside.set_button(0);
        let panel = Rc::downgrade(self);
        beside.connect_pressed(move |gesture, _, x, y| {
            let (Some(panel), Some(root)) = (panel.upgrade(), gesture.widget()) else {
                return;
            };
            let on_sheet = root
                .pick(x, y, gtk::PickFlags::DEFAULT)
                .is_some_and(|at| at == panel.sheet || at.is_ancestor(&panel.sheet));
            if !on_sheet {
                panel.close();
            }
        });
        root.add_controller(beside);
        let keys = gtk::EventControllerKey::new();
        let panel = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            if let Some(panel) = panel.upgrade().filter(|_| key == gdk::Key::Escape) {
                panel.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.window.add_controller(keys);
        self.status.tasks.follow_menu(&self.window);
    }

    pub fn set_position(&self, position: Position) {
        let (align, top, bottom) = match position {
            Position::Top => (Align::Start, GAP, 0),
            Position::Bottom => (Align::End, 0, GAP),
        };
        self.sheet.set_valign(align);
        self.sheet.set_margin_top(top);
        self.sheet.set_margin_bottom(bottom);
    }

    pub fn connect_opened(&self, heard: impl Fn() + 'static) {
        self.opened.borrow_mut().push(Box::new(heard));
    }

    /// Opens `page` at an entry, or closes it if that's what is open there.
    pub fn toggle(self: &Rc<Self>, page: Page, at: &gtk::Widget) {
        let same = self.page.get() == Some(page) && self.at.upgrade().as_ref() == Some(at);
        match same {
            true => self.close(),
            false => self.open(page, at),
        }
    }

    /// Opens `page` at an entry. Not while the password is asked for, an area is drawn for a picture, or
    /// the map of all workspaces or the lock screen is there: it would take the keyboard from those. An
    /// app that answers late, or not at all, may ask for one then.
    pub fn open(self: &Rc<Self>, page: Page, at: &gtk::Widget) {
        let taken = password::is_up() || picture::is_veiled() || overview::is_open();
        if taken || overview::is_locked() {
            return;
        }
        if let Page::Menu(key) | Page::Silent(key) = page
            && self.status.item(key).is_none()
        {
            return;
        }
        // From within the panel it stays where it is, and there is a way back.
        let inside = at.is_ancestor(&self.sheet);
        self.from.set(self.page.get().filter(|_| inside));
        if !inside {
            self.leave();
            self.at.set(Some(at));
            Area::mark_open(at, true);
            self.sheet.set_margin_end(beside_end(at, width(page)));
        }
        self.show(page);
        if !self.window.is_visible() {
            for heard in self.opened.borrow().iter() {
                heard();
            }
            self.window.present();
        }
        self.sheet.child_focus(gtk::DirectionType::TabForward);
    }

    pub fn close(&self) {
        self.window.set_visible(false);
    }

    pub fn destroy(&self) {
        self.window.destroy();
    }

    pub fn uncover(&self, look: Option<&Look>) -> bool {
        cover::uncover(look, &self.window, &self.sheet, || self.close())
    }

    fn go_back(self: &Rc<Self>) {
        if let Some(from) = self.from.take() {
            self.show(from);
            self.sheet.child_focus(gtk::DirectionType::TabForward);
        }
    }

    /// The entry it was at isn't marked anymore.
    fn leave(&self) {
        if let Some(at) = self.at.upgrade() {
            Area::mark_open(&at, false);
        }
        self.at.set(None);
    }

    fn empty(&self) {
        self.kept.take();
        self.notes.take();
        self.listed.take();
        ui::clear(&self.body);
    }

    fn show(self: &Rc<Self>, page: Page) {
        self.empty();
        self.page.set(Some(page));
        self.sheet.set_size_request(width(page), -1);
        self.back.set_visible(self.from.get().is_some());
        let name = |key| {
            let item = self.status.item(key);
            item.map_or_else(|| "The app".to_owned(), |item| item.name)
        };
        let title = match page {
            Page::Part(about) => {
                let panel = Rc::downgrade(self);
                let part = settings::Panel::new(about, &self.toasts, move |page| {
                    tasks::open_settings(page);
                    if let Some(panel) = panel.upgrade() {
                        panel.close();
                    }
                });
                self.body.append(part.root());
                *self.kept.borrow_mut() = Some(Box::new(part));
                match about {
                    About::Network => "Network",
                    About::Bluetooth => "Bluetooth",
                    About::Sound => "Sound",
                    About::Power => "Power",
                    About::Microphone => "Microphone",
                }
                .to_owned()
            }
            Page::Notes => {
                let list = List::new(&self.status.notes);
                self.body.append(list.root());
                *self.notes.borrow_mut() = Some(list);
                "Notifications".to_owned()
            }
            Page::Menu(key) => {
                let Some(item) = self.status.item(key) else {
                    return self.close();
                };
                let menu = Menu::new(&self.status, item, self);
                self.body.append(menu.root());
                *self.kept.borrow_mut() = Some(Box::new(menu));
                name(key)
            }
            Page::Silent(key) => {
                let words = format!("{} doesn't answer.", name(key));
                self.body.append(&ui::notice(&words, Tone::Warning));
                name(key)
            }
            Page::Rest { all } => {
                self.list(all);
                "Status".to_owned()
            }
        };
        self.sheet.update_property(&[Property::Label(&title)]);
    }

    /// Shows the notifications as they are now, if the page is about them.
    pub fn notes_changed(self: &Rc<Self>) {
        let panel = Rc::downgrade(self);
        // Not under the press that changed them.
        glib::idle_add_local_once(move || {
            let list = panel
                .upgrade()
                .and_then(|panel| panel.notes.borrow().clone());
            if let Some(list) = list {
                list.fill();
            }
        });
    }

    /// Shows what changed, if the page is about it.
    pub fn entries_changed(self: &Rc<Self>) {
        match self.page.get() {
            Some(Page::Rest { all }) => {
                // What the bar has no room for is told again once it's laid out.
                let panel = Rc::downgrade(self);
                glib::idle_add_local_once(move || {
                    if let Some(panel) = panel.upgrade()
                        && panel.page.get() == Some(Page::Rest { all })
                        && *panel.listed.borrow() != panel.rest(all)
                    {
                        ui::clear(&panel.body);
                        panel.list(all);
                        // The line with the focus is gone; one whose pin was pressed takes it back.
                        panel.sheet.child_focus(gtk::DirectionType::TabForward);
                    }
                });
            }
            Some(Page::Menu(key) | Page::Silent(key)) if self.status.item(key).is_none() => {
                self.close();
            }
            _ => (),
        }
    }

    /// The entries to list: apps first, those with nothing to see last.
    fn rest(&self, all: bool) -> Vec<Entry> {
        let mut entries = match (all, self.area.upgrade()) {
            (false, Some(area)) => area.folded(),
            _ => self.status.entries(),
        };
        entries.sort_by_key(|entry| match (entry.id, entry.place) {
            (_, Place::Last) => 2,
            (Id::App(_), _) => 0,
            (Id::Own(_), _) => 1,
        });
        entries
    }

    fn list(self: &Rc<Self>, all: bool) {
        let entries = self.rest(all);
        let rows = gtk::Box::new(Orientation::Vertical, 2);
        for entry in &entries {
            rows.append(&self.row(entry));
        }
        if entries.is_empty() {
            rows.append(&ui::muted("There is nothing here."));
        }
        self.body.append(&rows);
        *self.listed.borrow_mut() = entries;
        self.pinning.set(None);
    }

    /// An entry as a line: what it is, and for an app its menu and its pin.
    fn row(self: &Rc<Self>, entry: &Entry) -> gtk::Box {
        let image = ui::icon("");
        look::show(&image, &entry.icon, 18, &self.status.tasks);
        let item = match entry.id {
            Id::App(key) => self.status.item(key),
            Id::Own(_) => None,
        };
        let (name, detail) = match &item {
            Some(item) => (item.name.as_str(), item.tooltip.as_str()),
            None => entry.spoken.split_once(": ").unwrap_or((&entry.spoken, "")),
        };
        let words = gtk::Box::new(Orientation::Vertical, 1);
        words.set_hexpand(true);
        words.set_valign(Align::Center);
        for (text, class) in [(name, "ui-name"), (detail, "ui-detail")] {
            if !text.is_empty() {
                words.append(&line(text, class));
            }
        }
        let content = gtk::Box::new(Orientation::Horizontal, 12);
        content.append(&image);
        content.append(&words);
        let button = gtk::Button::builder()
            .child(&content)
            .hexpand(true)
            .css_classes(["panel-choice"])
            .build();
        if let Some(class) = entry.state.class() {
            button.add_css_class(class);
        }
        ui::speak(&button, &entry.spoken);
        let (panel, id, opens) = (Rc::downgrade(self), entry.id, entry.opens);
        button.connect_clicked(move |button| {
            if let Some(panel) = panel.upgrade() {
                panel.pressed(id, opens, button.upcast_ref());
            }
        });
        let row = gtk::Box::new(Orientation::Horizontal, 2);
        row.append(&button);
        let Some(item) = item else { return row };

        let more = ui::icon_button(
            "lucide-chevron-right-symbolic",
            &format!("Menu of {}", item.name),
        );
        let (panel, key) = (Rc::downgrade(self), item.key);
        more.connect_clicked(move |at| {
            if let Some(panel) = panel.upgrade() {
                panel.menu_of(key, at.upcast_ref());
            }
        });
        let pinned = self.status.is_pinned(&item);
        let (icon, words) = pin_words(pinned);
        let pin = ui::icon_button(icon, &format!("{words}: {}", item.name));
        pin.set_tooltip_text(Some(words));
        pin.set_visible(kept::can_be(&item.id));
        let (panel, key) = (Rc::downgrade(self), item.key);
        pin.connect_clicked(move |_| {
            if let Some(panel) = panel.upgrade()
                && let Some(item) = panel.status.item(key)
            {
                panel.pinning.set(Some(Id::App(key)));
                panel.status.set_pinned(&item, !pinned);
            }
        });
        if self.pinning.get() == Some(entry.id) {
            let pin = pin.clone();
            glib::idle_add_local_once(move || {
                pin.grab_focus();
            });
        }
        row.append(&pin);
        row.append(&more);
        row
    }

    fn pressed(self: &Rc<Self>, id: Id, opens: Opens, at: &gtk::Widget) {
        match (opens, id) {
            (Opens::Panel(about), _) => self.open(Page::Part(about), at),
            (Opens::App { only_menu, .. }, Id::App(key)) => match only_menu {
                true => self.menu_of(key, at),
                false => {
                    // The line goes with the panel: what the app may still open is at the bar's entry.
                    let bar = self.at.upgrade().unwrap_or_else(|| at.clone());
                    if let Some(area) = self.area.upgrade() {
                        area.use_app(key, &bar);
                    }
                }
            },
            (Opens::Notes, _) => self.open(Page::Notes, at),
            (Opens::App { .. }, Id::Own(_)) => (),
        }
    }

    fn menu_of(self: &Rc<Self>, key: Key, at: &gtk::Widget) {
        self.open(Page::Menu(key), at);
        self.status.seen_to(Id::App(key));
    }
}

/// How wide the panel is with `page`.
fn width(page: Page) -> i32 {
    match page {
        Page::Notes => WIDE,
        _ => WIDTH,
    }
}

/// How far the panel's end is from the monitor's, so that it ends where the entry does and is all on it.
fn beside_end(at: &gtk::Widget, width: i32) -> i32 {
    let bar = at.root().map(|root| root.upcast::<gtk::Widget>());
    let Some((bar, bounds)) = bar.and_then(|bar| {
        let bounds = at.compute_bounds(&bar)?;
        Some((bar.width(), bounds))
    }) else {
        return GAP;
    };
    let end = bar - (bounds.x() + bounds.width()) as i32;
    end.min(bar - width - GAP).max(GAP)
}

/// One line of words that come from elsewhere: never markup, and cut where the panel ends.
pub fn line(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_single_line_mode(true);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_xalign(0.0);
    label.add_css_class(class);
    label
}

/// The icon and the words that change whether an app is always in the bar.
pub fn pin_words(pinned: bool) -> (&'static str, &'static str) {
    match pinned {
        true => ("lucide-pin-off-symbolic", "Put behind the arrow"),
        false => ("lucide-pin-symbolic", "Always show in the bar"),
    }
}
