//! The entries in one bar, and the arrow before them that has the others.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::accessible::{Property, State as Said};
use gtk::prelude::*;
use gtk::{Align, Application, Orientation, gdk, glib};
use skyarch_tray::{Axis, Clicked, Key};

use super::entry::{Entry, Icon, Id, Opens, Place, State};
use super::fit::{Fit, Want};
use super::panel::{Page, Panel};
use super::{Status, look, parts};
use crate::bar::Position;
use crate::cover::Look;
use crate::tasks::activation_token;

/// An icon's size in the bar, and that of the small one over its corner, in layout pixels.
const ICON: i32 = 16;
const APP_ICON: i32 = 18;
const OVERLAY: i32 = 9;

/// The bar's end of one monitor.
pub struct Area {
    status: Rc<Status>,
    root: gtk::Box,
    fit: Fit,
    arrow: gtk::Button,
    chevron: gtk::Image,
    count: gtk::Label,
    shown: RefCell<Vec<Rc<Shown>>>,
    panel: Rc<Panel>,
}

struct Shown {
    entry: RefCell<Entry>,
    button: gtk::Button,
    image: gtk::Image,
    overlay: gtk::Image,
    text: gtk::Label,
    /// What the wheel turned that wasn't a whole step yet, down and to the side.
    wheel: Cell<(f64, f64)>,
}

impl Area {
    pub fn new(app: &Application, monitor: &gdk::Monitor, status: &Rc<Status>) -> Rc<Area> {
        let root: gtk::Box = glib::Object::builder()
            .property("orientation", Orientation::Horizontal)
            .property("accessible-role", gtk::AccessibleRole::Group)
            .build();
        root.add_css_class("status");
        root.set_valign(Align::Center);
        root.update_property(&[Property::Label("Status")]);
        let fit = Fit::new(monitor.geometry().width());
        root.set_layout_manager(Some(fit.clone()));

        let arrow = button("arrow");
        let chevron = skyarch_ui::icon("lucide-chevron-down-symbolic");
        let count = gtk::Label::new(None);
        let line = gtk::Box::new(Orientation::Horizontal, 2);
        line.set_halign(Align::Center);
        line.append(&chevron);
        line.append(&count);
        arrow.set_child(Some(&line));
        root.append(&arrow);

        let area = Rc::new_cyclic(|area| {
            let panel = Panel::new(app, monitor, status, area);
            Area {
                status: status.clone(),
                root,
                fit,
                arrow,
                chevron,
                count,
                shown: RefCell::default(),
                panel,
            }
        });
        let opened = Rc::downgrade(&area);
        area.arrow.connect_clicked(move |_| {
            if let Some(area) = opened.upgrade() {
                area.panel
                    .toggle(Page::Rest { all: false }, area.arrow.upcast_ref());
            }
        });
        let folded = Rc::downgrade(&area);
        area.fit.connect_folded(move || {
            if let Some(area) = folded.upgrade() {
                area.panel.entries_changed();
            }
        });
        let fit = area.fit.downgrade();
        monitor.connect_geometry_notify(move |monitor| {
            if let Some(fit) = fit.upgrade() {
                fit.set_bar(monitor.geometry().width());
            }
        });
        status.join(&area);
        area
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// The panels open away from the bar's edge.
    pub fn set_position(&self, position: Position) {
        self.chevron.set_icon_name(Some(match position {
            Position::Top => "lucide-chevron-down-symbolic",
            Position::Bottom => "lucide-chevron-up-symbolic",
        }));
        self.panel.set_position(position);
    }

    /// Opens or closes the list of all entries, for the keyboard.
    pub fn toggle(&self) {
        let at = match self.arrow.is_child_visible() {
            true => self.arrow.upcast_ref::<gtk::Widget>(),
            false => self.root.upcast_ref(),
        };
        self.panel.toggle(Page::Rest { all: true }, at);
    }

    /// Closes the panel, which has the keyboard while it is open.
    pub fn close(&self) {
        self.panel.close();
    }

    /// Closes it if it lies over some of an approval, and says whether it did.
    pub fn uncover(&self, look: Option<&Look>) -> bool {
        self.panel.uncover(look)
    }

    /// Takes the panel's surface away with the bar.
    pub fn destroy(&self) {
        self.panel.destroy();
    }

    /// Tells when a panel opens: it takes the keyboard from whatever else has it.
    pub fn connect_opened(&self, heard: impl Fn() + 'static) {
        self.panel.connect_opened(heard);
    }

    pub(super) fn show(self: &Rc<Self>, entries: &[Entry]) {
        let mut before = self.shown.take();
        let mut now: Vec<Rc<Shown>> = Vec::new();
        let mut above: gtk::Widget = self.arrow.clone().upcast();
        for entry in entries {
            let same = before
                .iter()
                .position(|shown| shown.entry.borrow().id == entry.id);
            let shown = match same {
                Some(at) => before.swap_remove(at),
                None => self.made(entry),
            };
            if same.is_none() || *shown.entry.borrow() != *entry {
                *shown.entry.borrow_mut() = entry.clone();
                self.dress(&shown);
            }
            // Only one that isn't in its place moves: a press or the focus isn't lost.
            if shown.button.prev_sibling().as_ref() != Some(&above) {
                shown.button.insert_after(&self.root, Some(&above));
            }
            above = shown.button.clone().upcast();
            now.push(shown);
        }
        for gone in before {
            self.root.remove(&gone.button);
        }
        let wants = entries.iter().map(|entry| Want {
            rank: match entry.place {
                Place::Bar(rank) => Some(rank),
                Place::Folded | Place::Last => None,
            },
        });
        self.fit.set_wants(wants.collect());
        self.root.set_visible(!entries.is_empty());
        *self.shown.borrow_mut() = now;

        // Of those that are always there; what the bar has no room for comes and goes with its width.
        let folded = entries.iter().filter(|one| one.place == Place::Folded);
        let count = folded.count();
        self.count.set_text(&count.to_string());
        self.count.set_visible(count > 0);
        let words = match count {
            0 => "More".to_owned(),
            1 => "More: 1 background app".to_owned(),
            count => format!("More: {count} background apps"),
        };
        self.arrow.set_tooltip_text(Some(&words));
        skyarch_ui::speak(&self.arrow, &words);
        self.panel.entries_changed();
    }

    /// The notifications changed: the panel may show them.
    pub(super) fn notes_changed(&self) {
        self.panel.notes_changed();
    }

    /// Draws all icons anew.
    pub(super) fn redraw(&self) {
        for shown in self.shown.borrow().iter() {
            self.dress(shown);
        }
        self.panel.entries_changed();
    }

    /// The entries that aren't in the bar now.
    pub(super) fn folded(&self) -> Vec<Entry> {
        let shown = self.shown.borrow();
        let folded = shown.iter().filter(|one| !one.button.is_child_visible());
        folded.map(|one| one.entry.borrow().clone()).collect()
    }

    fn made(self: &Rc<Self>, entry: &Entry) -> Rc<Shown> {
        let button = button(entry.id.class());
        let image = skyarch_ui::icon("");
        let overlay = skyarch_ui::icon("");
        overlay.set_halign(Align::End);
        overlay.set_valign(Align::End);
        let dot = gtk::Box::new(Orientation::Horizontal, 0);
        dot.add_css_class("status-dot");
        dot.set_halign(Align::End);
        dot.set_valign(Align::Start);
        let pile = gtk::Overlay::new();
        pile.set_child(Some(&image));
        pile.add_overlay(&overlay);
        pile.add_overlay(&dot);
        let text = gtk::Label::new(None);
        text.set_single_line_mode(true);
        let line = gtk::Box::new(Orientation::Horizontal, 4);
        line.set_halign(Align::Center);
        line.append(&pile);
        line.append(&text);
        button.set_child(Some(&line));
        let shown = Rc::new(Shown {
            entry: RefCell::new(entry.clone()),
            button,
            image,
            overlay,
            text,
            wheel: Cell::default(),
        });
        self.listen(&shown);
        shown
    }

    /// What a person does to an entry.
    fn listen(self: &Rc<Self>, shown: &Rc<Shown>) {
        let id = shown.entry.borrow().id;
        let area = Rc::downgrade(self);
        shown.button.connect_clicked(move |button| {
            if let Some(area) = area.upgrade() {
                area.pressed(id, button.upcast_ref());
            }
        });
        let others = gtk::GestureClick::new();
        others.set_button(0);
        let area = Rc::downgrade(self);
        others.connect_pressed(move |gesture, _, _, _| {
            let (Some(area), Some(at)) = (area.upgrade(), gesture.widget()) else {
                return;
            };
            match (gesture.current_button(), id) {
                (gdk::BUTTON_MIDDLE, Id::App(key)) => {
                    area.status.seen_to(id);
                    area.status.tray.second(key);
                }
                (gdk::BUTTON_SECONDARY, Id::App(key)) => area.open_menu(key, &at),
                (gdk::BUTTON_SECONDARY, Id::Own(_)) => area.pressed(id, &at),
                _ => (),
            }
        });
        shown.button.add_controller(others);
        // The hint is for the pointer alone: a tooltip's text would be read by agents too.
        shown.button.set_has_tooltip(true);
        let of = Rc::downgrade(shown);
        shown
            .button
            .connect_query_tooltip(move |_, _, _, _, tooltip| {
                let Some(shown) = of.upgrade() else {
                    return false;
                };
                let entry = shown.entry.borrow();
                tooltip.set_text(Some(match entry.hint.is_empty() {
                    true => &entry.spoken,
                    false => &entry.hint,
                }));
                true
            });
        if !matches!(id, Id::App(_) | Id::Own(parts::SOUND)) {
            return;
        }
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let (area, of) = (Rc::downgrade(self), Rc::downgrade(shown));
        wheel.connect_scroll(move |_, x, y| {
            let (Some(area), Some(shown)) = (area.upgrade(), of.upgrade()) else {
                return glib::Propagation::Proceed;
            };
            match id {
                Id::App(key) => area.wheel(&shown, key, x, y),
                // Up is louder.
                Id::Own(_) => area.status.volume.turn(-y),
            }
            glib::Propagation::Stop
        });
        shown.button.add_controller(wheel);
    }

    /// Hands whole steps on to an app: a touchpad gives many small ones.
    fn wheel(&self, shown: &Shown, key: Key, x: f64, y: f64) {
        let (before_x, before_y) = shown.wheel.get();
        let (x, y) = (before_x + x, before_y + y);
        for (turned, axis) in [(x, Axis::Horizontal), (y, Axis::Vertical)] {
            let steps = turned.trunc() as i32;
            if steps != 0 {
                // As apps know it from Qt: up is more.
                self.status.tray.scroll(key, -steps * 120, axis);
            }
        }
        shown.wheel.set((x.fract(), y.fract()));
    }

    fn dress(&self, shown: &Shown) {
        let entry = shown.entry.borrow();
        let tasks = &self.status.tasks;
        let size = match entry.icon {
            Icon::App { .. } => APP_ICON,
            Icon::Own(_) | Icon::None => ICON,
        };
        look::show(&shown.image, &entry.icon, size, tasks);
        let over = look::show(&shown.overlay, &entry.overlay, OVERLAY, tasks);
        shown.overlay.set_visible(over);
        shown.text.set_text(&entry.text);
        shown.text.set_visible(!entry.text.is_empty());
        for state in [State::Quiet, State::Warning, State::Attention] {
            let class = state.class().unwrap_or_default();
            match entry.state == state {
                true => shown.button.add_css_class(class),
                false => shown.button.remove_css_class(class),
            }
        }
        skyarch_ui::speak(&shown.button, &entry.spoken);
    }

    /// A press on an entry in the bar, at `at`.
    fn pressed(self: &Rc<Self>, id: Id, at: &gtk::Widget) {
        let Some(entry) = self.status.entries().into_iter().find(|one| one.id == id) else {
            return;
        };
        match (entry.opens, id) {
            (Opens::Panel(about), _) => self.panel.toggle(Page::Part(about), at),
            (Opens::App { only_menu, .. }, Id::App(key)) => match only_menu {
                true => self.open_menu(key, at),
                false => self.use_app(key, at),
            },
            (Opens::Notes, _) => self.panel.toggle(Page::Notes, at),
            (Opens::App { .. }, Id::Own(_)) => (),
        }
    }

    /// Has an app do what it does on a click; its menu if that is nothing.
    pub(super) fn use_app(self: &Rc<Self>, key: Key, at: &gtk::Widget) {
        // For this press, and so before anything else happens.
        let token = activation_token().map(String::from);
        self.panel.close();
        self.status.seen_to(Id::App(key));
        let (area, at) = (self.clone(), at.clone());
        glib::spawn_future_local(async move {
            match area.status.tray.click(key, token).await {
                Clicked::Done => (),
                Clicked::Nothing => area.open_menu(key, &at),
                Clicked::Silent => area.panel.open(Page::Silent(key), &at),
            }
        });
    }

    /// Opens an app's menu.
    pub(super) fn open_menu(self: &Rc<Self>, key: Key, at: &gtk::Widget) {
        self.status.seen_to(Id::App(key));
        self.panel.toggle(Page::Menu(key), at);
    }

    /// Whether the panel for this widget is open.
    pub(super) fn mark_open(at: &gtk::Widget, open: bool) {
        match open {
            true => at.add_css_class("open"),
            false => at.remove_css_class("open"),
        }
        // Its hint would lie over the panel.
        at.set_has_tooltip(!open);
        at.update_state(&[Said::Expanded(Some(open))]);
    }
}

fn button(class: &str) -> gtk::Button {
    let button = gtk::Button::builder()
        .css_classes(["status-entry", class])
        .valign(Align::Center)
        .focus_on_click(false)
        .build();
    button.update_state(&[Said::Expanded(Some(false))]);
    button
}
