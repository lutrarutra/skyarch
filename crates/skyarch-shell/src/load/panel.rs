//! The panel under the agent's card in the bar: opens once the pointer rests on the card, stays while it is on either, and goes
//! soon after it left both. It takes neither the keyboard nor a click from anything then. By a key (`toggle-load`) it opens as a
//! menu does: with the keyboard, until Escape or a click elsewhere.
//!
//! The daemon measures only while it is open: a thread asks about once a second, and ends with it ([`watch::follow_load`]).
//! It comes up with the first answer, so it is never empty; without one it doesn't.
//!
//! The microphone in the card has a hint and a menu of its own: a pointer that rests there opens nothing, and the menu has the panel
//! go. While an approval waits it stays away: it could lie over it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Align, ApplicationWindow, Label, Orientation, glib};
use gtk4_layer_shell::{KeyboardMode, LayerShell};
use skyarch_ui::{self as ui, Size, Variant};

use super::{Load, Row, Stands, rows};
use crate::tasks::Tasks;
use crate::voice::Indicator;
use crate::watch::{self, Agent};
use crate::{overview, password, picture};

/// How long the pointer rests on the card before the panel opens, and how long after it left both it goes: long enough
/// to cross the gap between them.
const REST: Duration = Duration::from_millis(350);
const LINGER: Duration = Duration::from_millis(300);
/// The panel's width, in layout pixels, and the widths of the figures' columns, in letters.
const WIDTH: i32 = 380;
const MEMORY: i32 = 12;
const PROCESSOR: i32 = 9;
const GAP: i32 = 4;
const NOTE: &str =
    "100 % is the whole processor. Of a model in the cloud, only its program here counts.";

pub struct Panel {
    window: ApplicationWindow,
    popover: gtk::Popover,
    /// A list, for the arrow keys to go through it row by row, each read out.
    list: gtk::ListBox,
    rows: RefCell<Vec<Shown>>,
    /// The figures of a column are as wide, also in the sum, whose letters are bold.
    columns: [gtk::SizeGroup; 2],
    voice: Rc<Indicator>,
    agent: RefCell<Agent>,
    /// Where the pointer is.
    on_card: Cell<bool>,
    on_microphone: Cell<bool>,
    on_panel: Cell<bool>,
    /// Opens or closes it, when it is due.
    timer: RefCell<Option<glib::SourceId>>,
    /// What comes from the daemon while it is open, or about to be.
    follows: RefCell<Option<async_channel::Receiver<Load>>>,
    /// It was opened with a key, and has the keyboard.
    by_key: Cell<bool>,
}

/// A row that is shown.
struct Shown {
    row: Row,
    root: gtk::ListBoxRow,
    dot: gtk::Box,
    detail: Label,
    memory: Label,
    processor: Label,
    free: gtk::Button,
}

impl Panel {
    /// The panel of the card `pill` in the bar `window`, with the microphone `voice` in it.
    pub fn new(
        window: &ApplicationWindow,
        pill: &gtk::Box,
        voice: &Rc<Indicator>,
        tasks: &Rc<Tasks>,
    ) -> Rc<Panel> {
        let content = gtk::Box::new(Orientation::Vertical, 6);
        content.add_css_class("load-panel");
        content.set_size_request(WIDTH, -1);
        let head = gtk::Box::new(Orientation::Horizontal, 8);
        let title = Label::new(Some("Models"));
        title.add_css_class("heading");
        title.set_xalign(0.0);
        title.set_hexpand(true);
        head.append(&title);
        let columns = [(); 2].map(|()| gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal));
        for ((name, width), group) in [("Memory", MEMORY), ("Processor", PROCESSOR)]
            .into_iter()
            .zip(&columns)
        {
            let column = figure(width);
            column.set_text(name);
            column.set_css_classes(&["column"]);
            group.add_widget(&column);
            head.append(&column);
        }
        content.append(&head);
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        content.append(&list);
        let note = Label::new(Some(NOTE));
        note.add_css_class("note");
        note.set_wrap(true);
        note.set_xalign(0.0);
        note.set_max_width_chars(1);
        note.set_hexpand(true);
        content.append(&note);

        let popover = gtk::Popover::new();
        popover.add_css_class("app-menu");
        popover.set_has_arrow(false);
        popover.set_autohide(false);
        popover.set_child(Some(&content));
        // What is in it asks for room, and the card would take that as its own.
        popover.set_hexpand(false);
        popover.set_parent(pill);
        popover.update_property(&[gtk::accessible::Property::Label(
            "Models, their memory and processor use",
        )]);
        tasks.follow_menu(&popover);

        let panel = Rc::new(Panel {
            window: window.clone(),
            popover,
            list,
            rows: RefCell::default(),
            columns,
            voice: voice.clone(),
            agent: RefCell::default(),
            on_card: Cell::default(),
            on_microphone: Cell::default(),
            on_panel: Cell::default(),
            timer: RefCell::default(),
            follows: RefCell::default(),
            by_key: Cell::default(),
        });
        panel.listen(pill, &content);
        panel
    }

    fn listen(self: &Rc<Self>, pill: &gtk::Box, content: &gtk::Box) {
        type Place = fn(&Panel) -> &Cell<bool>;
        let microphone: [&gtk::Widget; 2] = [
            self.voice.widget().upcast_ref(),
            self.voice.quiet().upcast_ref(),
        ];
        let places: [(&gtk::Widget, Place); 4] = [
            (pill.upcast_ref(), |p| &p.on_card),
            (content.upcast_ref(), |p| &p.on_panel),
            (microphone[0], |p| &p.on_microphone),
            (microphone[1], |p| &p.on_microphone),
        ];
        for (widget, place) in places {
            let motion = gtk::EventControllerMotion::new();
            let weak = Rc::downgrade(self);
            motion.connect_enter(move |_, _, _| {
                if let Some(panel) = weak.upgrade() {
                    place(&panel).set(true);
                    panel.pointed();
                }
            });
            let weak = Rc::downgrade(self);
            motion.connect_leave(move |_| {
                if let Some(panel) = weak.upgrade() {
                    place(&panel).set(false);
                    panel.pointed();
                }
            });
            widget.add_controller(motion);
        }
        // Its menu takes the panel's place.
        let weak = Rc::downgrade(self);
        self.voice.widget().connect_active_notify(move |button| {
            if let Some(panel) = weak.upgrade().filter(|_| button.is_active()) {
                panel.close();
            }
        });
        let weak = Rc::downgrade(self);
        self.popover.connect_closed(move |_| {
            if let Some(panel) = weak.upgrade() {
                panel.closed();
            }
        });
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            let panel = weak.upgrade().filter(|panel| panel.by_key.get());
            if let Some(panel) = panel.filter(|_| key == gtk::gdk::Key::Escape) {
                panel.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.window.add_controller(keys);
        let weak = Rc::downgrade(self);
        self.window.connect_is_active_notify(move |_| {
            let panel = weak.upgrade().filter(|panel| panel.by_key.get());
            if let Some(panel) = panel.filter(|panel| panel.follows.borrow().is_some()) {
                panel.come_up();
            }
        });
    }

    /// The pointer came to one of the places, or left it.
    fn pointed(self: &Rc<Self>) {
        self.wait(None);
        if self.by_key.get() {
            return;
        }
        let near = self.on_card.get() || self.on_panel.get();
        let opened = self.follows.borrow().is_some();
        let (after, what): (_, fn(&Rc<Panel>)) = match (opened, near) {
            (true, false) => (LINGER, |panel| panel.close()),
            (false, true) if self.may_open() => (REST, |panel| {
                if panel.may_open() {
                    panel.open();
                }
            }),
            _ => return,
        };
        let weak = Rc::downgrade(self);
        self.wait(Some(glib::timeout_add_local_once(after, move || {
            if let Some(panel) = weak.upgrade() {
                // Gone once it has run: never removed again.
                panel.timer.borrow_mut().take();
                what(&panel);
            }
        })));
    }

    fn wait(&self, timer: Option<glib::SourceId>) {
        if let Some(before) = self.timer.replace(timer) {
            before.remove();
        }
    }

    /// Whether a pointer that rests on the card opens it.
    fn may_open(&self) -> bool {
        !self.on_microphone.get() && !self.voice.widget().is_active() && self.is_free()
    }

    /// Whether there is something to show, and nothing that it could lie over or take the keyboard from.
    fn is_free(&self) -> bool {
        let agent = self.agent.borrow();
        let taken = password::is_up() || picture::is_veiled() || overview::is_open();
        agent.running && agent.approvals.is_empty() && !taken && !overview::is_locked()
    }

    /// Opens or closes it with a key.
    pub fn toggle(self: &Rc<Self>) {
        let was = self.by_key.get();
        self.close();
        if was || !self.is_free() {
            return;
        }
        self.by_key.set(true);
        self.popover.set_autohide(true);
        // A bar has no keyboard but for this. The panel comes up once it has it: a menu that opens sooner is
        // closed again by Hyprland.
        self.window.set_keyboard_mode(KeyboardMode::Exclusive);
        self.open();
    }

    fn open(self: &Rc<Self>) {
        let load = watch::follow_load();
        self.follows.replace(Some(load.clone()));
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(now) = load.recv().await {
                // Closed meanwhile: what still came isn't shown.
                let Some(panel) = weak.upgrade().filter(|panel| panel.is_followed(&load)) else {
                    return;
                };
                panel.show(&now);
                panel.come_up();
            }
            // The daemon went, or doesn't know of it.
            if let Some(panel) = weak.upgrade().filter(|panel| panel.is_followed(&load)) {
                panel.close();
            }
        });
    }

    fn is_followed(&self, load: &async_channel::Receiver<Load>) -> bool {
        self.follows
            .borrow()
            .as_ref()
            .is_some_and(|its| its.same_channel(load))
    }

    fn come_up(&self) {
        let is_early = self.by_key.get() && !self.window.is_active();
        if self.popover.is_visible() || self.rows.borrow().is_empty() || is_early {
            return;
        }
        // Their hints would lie over it.
        self.voice.set_hints(false);
        self.popover.popup();
        if self.by_key.get() {
            self.popover.child_focus(gtk::DirectionType::TabForward);
            self.window.set_focus_visible(true);
        }
    }

    /// Closes it, or has it not open.
    pub fn close(&self) {
        self.wait(None);
        if self.popover.is_visible() {
            self.popover.popdown();
        }
        self.closed();
    }

    fn closed(&self) {
        if let Some(follows) = self.follows.take() {
            follows.close();
        }
        self.voice.set_hints(true);
        self.on_panel.set(false);
        if self.by_key.replace(false) {
            self.window.set_keyboard_mode(KeyboardMode::None);
            self.popover.set_autohide(false);
        }
    }

    /// Takes it away with the bar.
    pub fn destroy(&self) {
        self.close();
        self.popover.unparent();
    }

    /// Opens it away from the bar's edge.
    pub fn set_position(&self, position: gtk::PositionType) {
        self.popover.set_position(position);
        let down = if position == gtk::PositionType::Top {
            -GAP
        } else {
            GAP
        };
        self.popover.set_offset(0, down);
    }

    pub fn show_agent(&self, agent: &Agent) {
        self.agent.replace(agent.clone());
        if !self.is_free() {
            self.close();
        }
    }

    fn show(&self, load: &Load) {
        let now = rows(load, &self.agent.borrow());
        let same = self
            .rows
            .borrow()
            .iter()
            .map(|s| &s.row.id)
            .eq(now.iter().map(|r| &r.id));
        if !same {
            while let Some(old) = self.list.first_child() {
                self.list.remove(&old);
            }
            let made = now.iter().map(|row| {
                let shown = Shown::new(row);
                self.list.append(&shown.root);
                self.columns[0].add_widget(&shown.memory);
                self.columns[1].add_widget(&shown.processor);
                shown
            });
            let made = made.collect();
            self.rows.replace(made);
        }
        for (shown, row) in self.rows.borrow_mut().iter_mut().zip(now) {
            shown.show(row);
        }
    }
}

/// A label for a figure, as wide whatever it says.
fn figure(width: i32) -> Label {
    let label = Label::new(None);
    label.add_css_class("figure");
    label.set_width_chars(width);
    label.set_xalign(1.0);
    label
}

impl Shown {
    fn new(row: &Row) -> Shown {
        let root = gtk::ListBoxRow::new();
        root.set_activatable(false);
        root.add_css_class(&row.id);
        let lines = gtk::Box::new(Orientation::Vertical, 0);
        root.set_child(Some(&lines));
        let first = gtk::Box::new(Orientation::Horizontal, 8);
        let dot = gtk::Box::new(Orientation::Horizontal, 0);
        dot.set_valign(Align::Center);
        let title = Label::new(Some(&row.title));
        title.add_css_class("title");
        let detail = Label::new(None);
        detail.add_css_class("detail");
        detail.set_xalign(0.0);
        detail.set_hexpand(true);
        detail.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let (memory, processor) = (figure(MEMORY), figure(PROCESSOR));
        let free = ui::button("Free now", Variant::Link);
        ui::dress(&free, Variant::Link, Size::Small);
        ui::speak(&free, &format!("Free the memory of {} now", row.title));
        free.set_focus_on_click(false);
        free.set_visible(false);
        let part = row.id.clone();
        free.connect_clicked(move |button| {
            // Until the next look says that it is gone, or isn't.
            button.set_sensitive(false);
            watch::free_model(part.clone());
        });
        if row.stands == Stands::Unsaid {
            first.append(&title);
            first.append(&detail);
        } else {
            title.set_xalign(0.0);
            title.set_hexpand(true);
            first.append(&dot);
            first.append(&title);
        }
        first.append(&memory);
        first.append(&processor);
        lines.append(&first);
        if row.stands != Stands::Unsaid {
            let second = gtk::Box::new(Orientation::Horizontal, 8);
            second.add_css_class("second");
            // Under the title.
            second.set_margin_start(19);
            second.append(&detail);
            second.append(&free);
            lines.append(&second);
        }
        Shown {
            row: row.clone(),
            root,
            dot,
            detail,
            memory,
            processor,
            free,
        }
    }

    fn show(&mut self, row: Row) {
        self.dot.set_css_classes(&["light", row.stands.class()]);
        self.detail.set_text(&row.detail);
        self.memory.set_text(&row.memory);
        self.processor.set_text(&row.processor);
        self.free.set_visible(row.frees);
        self.free.set_sensitive(true);
        ui::speak(&self.root, &row.spoken());
        self.row = row;
    }
}
