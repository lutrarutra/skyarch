//! The cards in the upper right corner: one for each program, the latest of its notifications in front, and three programs
//! at most. They never take the keyboard by themselves: a press on "Reply" gives it to the field for the answer, until that is
//! sent, Escape, or a press elsewhere. None goes while the pointer is on them or an answer is written.
//!
//! They are one surface, which takes presses only where a card is.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, Orientation, cairo, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use skyarch_notify::{Kept, Note};
use skyarch_ui as ui;

use super::Notes;
use super::card::{Place, card, shows};
use crate::conversation::Elsewhere;
use crate::cover::{self, Going, Look, Screen};
use crate::{password, picture};

/// The surface's name. That it begins with skyarch's keeps agents out of it, and it out of their pictures.
pub const NAMESPACE: &str = "skyarch-notification";
/// A card's width, and the room around the cards for their shadows, in layout pixels (`notes.css`).
const WIDTH: i32 = 360;
const AROUND: i32 = 24;
/// From the screen's side and the bar.
const SIDE: i32 = 12;
const TOP: i32 = 8;
/// How many programs' cards there are at once, and how many on a low screen.
const MOST: usize = 3;
const MOST_LOW: usize = 2;
const LOW: i32 = 900;
/// About how high a card is: for whether there is room before it was drawn.
const HIGH: i32 = 170;
/// How long a card takes to come.
const COMES: Duration = Duration::from_millis(180);

thread_local! {
    static KEYBOARD: Cell<bool> = const { Cell::new(false) };
}

/// Whether an answer is written there.
pub fn has_keyboard() -> bool {
    KEYBOARD.get()
}

type Told = Box<dyn Fn(bool)>;

struct Shown {
    key: String,
    what: (Note, Instant),
    behind: usize,
    reveals: gtk::Revealer,
}

pub struct Popups {
    notes: Weak<Notes>,
    window: ApplicationWindow,
    column: gtk::Box,
    shown: RefCell<Vec<Shown>>,
    /// The one that is being answered: it stays in front.
    writes: Cell<Option<u32>>,
    pointed: Cell<bool>,
    going: Going,
    keyboard: RefCell<Vec<Told>>,
}

impl Popups {
    pub fn new(app: &Application, notes: Weak<Notes>) -> Rc<Popups> {
        let window = ApplicationWindow::new(app);
        window.add_css_class("notices-host");
        window.set_title(Some("skyarch notifications"));
        window.init_layer_shell();
        window.set_layer(Layer::Overlay);
        window.set_namespace(Some(NAMESPACE));
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Right, true);
        window.set_default_size(1, 1);
        let column = gtk::Box::new(Orientation::Vertical, 0);
        column.add_css_class("notices");
        column.set_margin_top(TOP);
        column.set_margin_end(SIDE);
        column.set_margin_start(AROUND);
        column.set_margin_bottom(AROUND);
        window.set_child(Some(&column));
        let popups = Rc::new(Popups {
            notes,
            window,
            column,
            shown: RefCell::default(),
            writes: Cell::default(),
            pointed: Cell::default(),
            going: Going::default(),
            keyboard: RefCell::default(),
        });
        popups.listen();
        popups
    }

    fn listen(self: &Rc<Self>) {
        let pointer = gtk::EventControllerMotion::new();
        // Where they come up under a pointer that rests, nobody has turned to them yet.
        let came = Rc::new(Cell::new(None));
        let (popups, at) = (Rc::downgrade(self), came.clone());
        pointer.connect_enter(move |_, x, y| at.set(Some((x, y))));
        pointer.connect_motion(move |_, x, y| {
            if came.get() != Some((x, y))
                && let Some(popups) = popups.upgrade()
            {
                popups.set_pointed(true);
            }
        });
        let popups = Rc::downgrade(self);
        pointer.connect_leave(move |_| {
            if let Some(popups) = popups.upgrade() {
                popups.set_pointed(false);
            }
        });
        self.column.add_controller(pointer);
        let popups = Rc::downgrade(self);
        self.window.connect_map(move |window| {
            let (Some(surface), popups) = (window.surface(), popups.clone()) else {
                return;
            };
            surface.connect_layout(move |_, _, _| {
                if let Some(popups) = popups.upgrade() {
                    popups.take_presses();
                }
            });
        });
    }

    fn set_pointed(&self, pointed: bool) {
        if self.pointed.replace(pointed) != pointed
            && let Some(notes) = self.notes.upgrade()
        {
            notes.hold(pointed || self.writes.get().is_some());
        }
    }

    pub fn connect_keyboard(&self, told: impl Fn(bool) + 'static) {
        self.keyboard.borrow_mut().push(Box::new(told));
    }

    /// Who is told that they go, or that one of them does.
    pub fn going(&self) -> &Going {
        &self.going
    }

    /// Whether something else of the shell's is where so many cards are, or one more.
    pub fn is_place_taken(&self, count: usize) -> bool {
        let Some(monitor) = self.notes.upgrade().and_then(|notes| notes.monitor()) else {
            return false;
        };
        let Some(screen) = Screen::now() else {
            return false;
        };
        let high = HIGH * (count.clamp(0, MOST - 1) + 1) as i32;
        let name = monitor.connector().unwrap_or_default();
        screen.is_corner_taken(&name, (WIDTH + SIDE, high.max(self.column.height())))
    }

    pub fn uncover(&self, look: Option<&Look>) -> bool {
        // They wait for the approval, as that is where they were (`is_place_taken`).
        cover::uncover(look, &self.window, &self.column, || {
            self.let_go();
            self.going.hide(&self.window);
        })
    }

    /// Shows those that are up.
    pub fn show(self: &Rc<Self>, notes: &Rc<Notes>) {
        let desk = notes.desk.borrow();
        let monitor = notes.monitor();
        let low = monitor
            .as_ref()
            .is_some_and(|m| m.geometry().height() < LOW);
        let mut up = desk.up();
        if let Some(id) = self.writes.get() {
            let its = |kept: &&Kept| kept.note.id == id;
            for group in &mut up {
                if let Some(at) = group.iter().position(&its) {
                    group[..=at].rotate_right(1);
                }
            }
            // The program took it back meanwhile.
            if !up.iter().flatten().any(its) {
                self.stop_writing();
            }
            up.sort_by_key(|group| !its(&group[0]));
        }
        up.truncate(if low { MOST_LOW } else { MOST });
        if up.is_empty() {
            self.let_go();
            self.pointed.set(false);
            if self.window.is_visible() {
                self.going.hide(&self.window);
            }
            ui::clear(&self.column);
            self.shown.borrow_mut().clear();
            return;
        }
        // A new one comes where the person is, and takes those that are still up along.
        let new = |group: &Vec<&Kept>| {
            let shown = self.shown.borrow();
            !shown.iter().any(|shown| shown.what == shows(group[0]))
        };
        if self.window.is_visible()
            && LayerShell::monitor(&self.window) != monitor
            && !self.pointed.get()
            && self.writes.get().is_none()
            && up.iter().any(new)
        {
            self.window.set_visible(false);
        }
        let first = !self.window.is_visible();
        let mut before = self.shown.take();
        let mut now = Vec::new();
        let mut above: Option<gtk::Widget> = None;
        for group in &up {
            let (front, behind) = (group[0], group.len() - 1);
            let key = front.note.from.key();
            let was = before.iter().position(|shown| shown.key == key);
            let shown = match was.map(|at| before.swap_remove(at)) {
                Some(shown) if shown.what == shows(front) && shown.behind == behind => shown,
                was => {
                    let reveals = was.map(|was| was.reveals).unwrap_or_else(|| {
                        let reveals = gtk::Revealer::new();
                        reveals.set_transition_type(gtk::RevealerTransitionType::SlideDown);
                        reveals.set_transition_duration(COMES.as_millis() as u32);
                        // The first comes with the surface, which the compositor fades in.
                        reveals.set_reveal_child(first);
                        let shows = reveals.clone();
                        glib::idle_add_local_once(move || shows.set_reveal_child(true));
                        reveals
                    });
                    reveals.set_child(Some(&self.stack(notes, front, behind)));
                    Shown {
                        key,
                        what: shows(front),
                        behind,
                        reveals,
                    }
                }
            };
            let widget: gtk::Widget = shown.reveals.clone().upcast();
            if widget.parent().is_none() {
                self.column.insert_child_after(&widget, above.as_ref());
            } else if widget.prev_sibling() != above {
                self.column.reorder_child_after(&widget, above.as_ref());
            }
            above = Some(widget);
            now.push(shown);
        }
        for gone in before {
            self.going.tell(&self.window, &gone.reveals);
            self.column.remove(&gone.reveals);
        }
        *self.shown.borrow_mut() = now;
        // As small as what is on it now.
        self.window.set_default_size(1, 1);
        if first {
            self.window.set_monitor(monitor.as_ref());
            self.window.present();
        }
        self.take_presses();
    }

    /// The card, and the edges of those behind it.
    fn stack(self: &Rc<Self>, notes: &Rc<Notes>, front: &Kept, behind: usize) -> gtk::Box {
        let stack = gtk::Box::new(Orientation::Vertical, 0);
        stack.add_css_class("notice-stack");
        let (popups, id) = (Rc::downgrade(self), front.note.id);
        let card = card(notes, front, Place::Corner { behind }, move |writes| {
            if let Some(popups) = popups.upgrade() {
                match writes {
                    true => popups.write(id),
                    false => popups.let_go(),
                }
            }
        });
        card.set_size_request(WIDTH, -1);
        stack.append(&card);
        for class in ["second", "third"].into_iter().take(behind) {
            let edge = gtk::Box::new(Orientation::Horizontal, 0);
            edge.add_css_class("notice-edge");
            edge.add_css_class(class);
            stack.append(&edge);
        }
        stack
    }

    /// Presses beside the cards go to what is below.
    fn take_presses(&self) {
        let Some(surface) = self.window.surface() else {
            return;
        };
        let cards = cairo::Region::create();
        for shown in self.shown.borrow().iter() {
            if let Some(area) = shown.reveals.compute_bounds(&self.window) {
                let at = |edge: f32| edge.floor() as i32;
                let [x, y] = [at(area.x()), at(area.y())];
                let (width, height) = (at(area.width()) + 1, at(area.height()) + 1);
                let _ = cards.union_rectangle(&cairo::RectangleInt::new(x, y, width, height));
            }
        }
        surface.set_input_region(Some(&cards));
    }

    /// The person answers one: the keyboard goes there.
    fn write(&self, id: u32) {
        if password::is_up() || picture::is_veiled() {
            return;
        }
        self.writes.set(Some(id));
        if !KEYBOARD.replace(true) {
            // What else has it lets go first.
            for told in self.keyboard.borrow().iter() {
                told(true);
            }
            self.window.set_keyboard_mode(KeyboardMode::Exclusive);
        }
        if let Some(notes) = self.notes.upgrade() {
            notes.desk.borrow_mut().hold(true, Instant::now());
        }
    }

    fn stop_writing(&self) -> bool {
        self.writes.set(None);
        if !KEYBOARD.replace(false) {
            return false;
        }
        self.window.set_keyboard_mode(KeyboardMode::None);
        for told in self.keyboard.borrow().iter() {
            told(false);
        }
        true
    }

    /// The keyboard goes back to what had it. What was written stays with the notification.
    pub fn let_go(&self) {
        if !self.stop_writing() {
            return;
        }
        let (notes, pointed) = (self.notes.clone(), self.pointed.get());
        // Not in the midst of what may have caused it.
        glib::idle_add_local_once(move || {
            if let Some(notes) = notes.upgrade() {
                notes.hold(pointed);
            }
        });
    }

    pub fn elsewhere(&self, what: &Elsewhere) {
        let turned = match what {
            // Not known where they are: a press on "Reply" takes the keyboard again.
            Elsewhere::Pressed(x, y) => {
                !cover::not_elsewhere(self.window.upcast_ref(), &self.column)
                    .is_some_and(|ours| ours.iter().any(|area| area.holds(*x, *y)))
            }
            Elsewhere::Focus | Elsewhere::Workspace => true,
            _ => false,
        };
        if turned {
            self.let_go();
        }
    }
}
