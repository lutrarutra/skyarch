//! What stands on the sky: the time above the sun; on the sea who logs in and the field; in the corner what
//! `corner.rs` has.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gtk::accessible::{Property, State};
use gtk::prelude::*;
use gtk::{Align, Label, Orientation, gdk, glib, pango};

use gtk4_layer_shell::{KeyboardMode, Layer, LayerShell};
use skyarch_greeter::corner::{Corner, Heard, Menu};
use skyarch_greeter::greetd::{Ask, Greetd, Told};
use skyarch_greeter::people::{self, Person};
use skyarch_greeter::screens::{Front, tell, text_with_f1};
use skyarch_greeter::secret::Secret;
use skyarch_greeter::sessions::{self, Session};

use crate::Paths;

/// The horizon and the lines of the sun's reflection, as shares of the height (skyarch-wallpaper).
const HORIZON: f64 = 640.0 / 1080.0;
const LINE: f64 = 30.0 / 1080.0;
/// Where the time begins and how high its digits are, and where the person's name is, as shares of the height.
const TIME: f64 = 0.15;
const DIGITS: f64 = 0.13;
const NAME: f64 = 0.715;
/// Higher up with the faces of several people over it.
const FACES: f64 = 0.675;
/// The most faces side by side. Whoever isn't among them types their name.
const MOST: usize = 6;
const WIDTH: i32 = 340;

const PASSWORD: &str = "Password";

type Redraw = RefCell<Option<Box<dyn Fn()>>>;

pub struct Form {
    clock: gtk::Box,
    time: Label,
    date: Label,
    column: gtk::Box,
    faces: gtk::Box,
    name: Label,
    /// For somebody who isn't listed.
    other: gtk::Entry,
    other_field: gtk::Box,
    field: gtk::Box,
    entry: gtk::PasswordEntry,
    note: gtk::Box,
    note_icon: gtk::Image,
    note_text: Label,
    corner: Rc<Corner>,

    greetd: Greetd,
    people: Vec<Person>,
    sessions: Vec<Session>,
    paths: Rc<Paths>,
    chosen: Cell<Option<usize>>,
    /// The one before somebody wanted to type a name: Escape goes back there.
    listed: Cell<Option<usize>>,
    session: Cell<usize>,
    over: RefCell<Option<gtk::Overlay>>,
    step: Cell<Step>,
    /// Who the running login is for.
    asked: RefCell<String>,
    /// What PAM said since the last try, and what is wrong.
    said: RefCell<Vec<String>>,
    wrong: RefCell<Option<String>>,
    redraw: Redraw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// The password is typed.
    Typing,
    /// PAM thinks.
    Waiting,
    /// PAM asks something else.
    Question,
    /// The session starts.
    Gone,
}

impl Form {
    pub fn new(paths: &Rc<Paths>, theme: skyarch_ui::Theme) -> Rc<Form> {
        let last = people::last(&paths.last);
        let people = people::all(paths.people.as_deref(), last.as_deref(), MOST);
        let at = people
            .iter()
            .position(|person| Some(&person.name) == last.as_ref());
        let first = (!people.is_empty()).then(|| at.unwrap_or(0));
        let (send, told) = async_channel::unbounded();
        let greetd = Greetd::start(std::env::var_os("GREETD_SOCK").map(PathBuf::from), send);

        let words = |class: &str| {
            let label = Label::new(None);
            label.add_css_class(class);
            label
        };
        let clock = gtk::Box::new(Orientation::Vertical, 14);
        let (time, date) = (words("time"), words("date"));
        clock.append(&time);
        clock.append(&date);

        let column = gtk::Box::new(Orientation::Vertical, 14);
        let faces = gtk::Box::new(Orientation::Horizontal, 26);
        faces.set_halign(Align::Center);
        faces.set_margin_bottom(2);
        let name = words("person");
        name.set_ellipsize(pango::EllipsizeMode::End);
        name.set_max_width_chars(28);
        let field = || {
            let field = gtk::Box::new(Orientation::Horizontal, 8);
            field.add_css_class("field");
            field.set_size_request(WIDTH, -1);
            field.set_halign(Align::Center);
            field
        };
        let (other_field, field) = (field(), field());
        let other = gtk::Entry::builder()
            .hexpand(true)
            .placeholder_text("Name")
            .build();
        other.update_property(&[Property::Label("Name")]);
        other_field.append(&other);
        other_field.set_visible(false);
        let entry = gtk::PasswordEntry::builder().hexpand(true).build();
        let go = gtk::Button::new();
        go.set_child(Some(&skyarch_ui::icon("lucide-arrow-right-symbolic")));
        go.add_css_class("go");
        go.set_valign(Align::Center);
        go.update_property(&[Property::Label("Log in")]);
        field.append(&entry);
        field.append(&go);
        let note = gtk::Box::new(Orientation::Horizontal, 7);
        note.set_halign(Align::Center);
        note.add_css_class("note");
        let note_icon = skyarch_ui::icon("lucide-arrow-big-up-symbolic");
        // Read out by a screen reader when it changes.
        let note_text: Label = glib::Object::builder()
            .property("accessible-role", gtk::AccessibleRole::Alert)
            .build();
        note_text.set_wrap(true);
        note_text.set_justify(gtk::Justification::Center);
        note_text.set_max_width_chars(46);
        note.append(&note_icon);
        note.append(&note_text);
        for part in [
            faces.upcast_ref::<gtk::Widget>(),
            name.upcast_ref(),
            other_field.upcast_ref(),
            field.upcast_ref(),
            note.upcast_ref(),
        ] {
            column.append(part);
        }

        let corner = Corner::new(paths.state.as_deref(), theme);
        let form = Rc::new(Form {
            clock,
            time,
            date,
            column,
            faces,
            name,
            other,
            other_field,
            field,
            entry,
            note,
            note_icon,
            note_text,
            corner,
            greetd,
            sessions: sessions::all(&paths.sessions),
            people,
            paths: paths.clone(),
            chosen: Cell::new(None),
            listed: Cell::new(first),
            session: Cell::new(0),
            over: RefCell::default(),
            step: Cell::new(Step::Typing),
            asked: RefCell::default(),
            said: RefCell::default(),
            wrong: RefCell::default(),
            redraw: RefCell::default(),
        });
        form.fill_faces();
        form.tick();
        form.listen(told);
        form.connect(&go);
        form.power_menu();
        form.choose(first);
        let weak = Rc::downgrade(&form);
        form.corner.connect(move |heard| {
            let Some(form) = weak.upgrade() else { return };
            match heard {
                Heard::Closed => form.focus(),
                Heard::Look => form.draw_sky(),
                Heard::Keys => form.show_note(),
                Heard::Failed(words) => form.set_wrong(Some(words)),
            }
        });
        form.show_note();
        form
    }

    // Where it is.

    /// Puts it on the picture of a screen.
    fn enter(self: &Rc<Self>, over: &gtk::Overlay) {
        let parts = [
            self.clock.upcast_ref::<gtk::Widget>(),
            self.column.upcast_ref(),
            self.corner.root().upcast_ref(),
        ];
        for part in parts {
            over.add_overlay(part);
        }
        let weak = Rc::downgrade(self);
        over.connect_get_child_position(move |over, part| {
            let form = weak.upgrade()?;
            let (width, height) = (over.width(), over.height());
            let (_, natural) = part.preferred_size();
            let wide = natural.width().min(width);
            let (x, y) = if part == form.corner.root() {
                (width - wide - 24, height - natural.height() - 22)
            } else if part == &form.column {
                ((width - wide) / 2, form.column_top(height))
            } else {
                ((width - wide) / 2, (f64::from(height) * TIME) as i32)
            };
            Some(gdk::Rectangle::new(
                x.max(0),
                y.max(0),
                wide,
                natural.height(),
            ))
        });
        *self.over.borrow_mut() = Some(over.clone());
        let weak = Rc::downgrade(self);
        // The digits go with the screen's height.
        let last = Cell::new(0);
        over.add_tick_callback(move |over, _| {
            let Some(form) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if last.replace(over.height()) != over.height() {
                form.size_time(over.width(), over.height());
            }
            if form.over.borrow().as_ref() == Some(over) {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    }

    fn column_top(&self, height: i32) -> i32 {
        let share = if self.faces.is_visible() { FACES } else { NAME };
        let (_, natural) = self.column.preferred_size();
        let wanted = (f64::from(height) * share) as i32;
        // On a low screen, or with large text, it goes up rather than out.
        wanted.min(height - natural.height() - 12)
    }

    fn size_time(&self, width: i32, height: i32) {
        let size = (f64::from(height) * DIGITS).min(f64::from(width) * 0.2);
        let size = (size * f64::from(pango::SCALE)) as i32;
        let attributes = pango::AttrList::new();
        attributes.insert(pango::AttrSize::new_size_absolute(size));
        attributes.insert(pango::AttrFontFeatures::new("tnum"));
        attributes.insert(pango::AttrInt::new_line_height_absolute(size));
        self.time.set_attributes(Some(&attributes));
    }

    fn draw_sky(&self) {
        if let Some(heard) = &*self.redraw.borrow() {
            heard();
        }
    }

    /// The keyboard to the field, behind what is typed already: GTK would mark it, and the next key replace it.
    pub fn focus(&self) {
        let text = if self.other_field.is_visible() && self.other.text().is_empty() {
            self.other.delegate()
        } else {
            self.entry.delegate()
        };
        if let Some(text) = text.and_downcast::<gtk::Text>() {
            text.grab_focus_without_selecting();
        }
    }

    // The time.

    fn tick(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let show = move || {
            let form = weak.upgrade()?;
            let now = glib::DateTime::now_local().ok()?;
            let set = |label: &Label, format: &str| {
                if let Ok(text) = now.format(format)
                    && label.text() != text
                {
                    label.set_text(&text);
                }
            };
            set(&form.time, "%H:%M");
            set(&form.date, "%A, %-e %B");
            Some(())
        };
        show();
        glib::timeout_add_local(Duration::from_secs(1), move || match show() {
            Some(()) => glib::ControlFlow::Continue,
            None => glib::ControlFlow::Break,
        });
    }

    // The people.

    fn fill_faces(self: &Rc<Self>) {
        let mut first: Option<gtk::ToggleButton> = None;
        for (index, person) in self.people.iter().enumerate().take(MOST) {
            let initial = person.called.chars().next().unwrap_or('?').to_uppercase();
            let face = gtk::ToggleButton::with_label(&initial.to_string());
            face.add_css_class("face");
            face.set_valign(Align::Center);
            face.set_tooltip_text(Some(&person.called));
            face.update_property(&[Property::Label(&person.called)]);
            face.set_group(first.as_ref());
            let weak = Rc::downgrade(self);
            face.connect_clicked(move |_| {
                if let Some(form) = weak.upgrade() {
                    form.choose(Some(index));
                    form.focus();
                }
            });
            self.faces.append(&face);
            first.get_or_insert(face);
        }
    }

    /// One of the people, or somebody who types their name.
    fn choose(self: &Rc<Self>, person: Option<usize>) {
        if self.step.get() == Step::Gone {
            return;
        }
        if self.step.get() == Step::Question {
            self.greetd.ask(Ask::Cancel);
        }
        self.chosen.set(person);
        self.listed.set(person.or(self.listed.get()));
        self.entry.set_text("");
        self.typing();
        self.said.borrow_mut().clear();
        self.set_wrong(None);
        let known = person.and_then(|index| self.people.get(index));
        self.faces.set_visible(self.people.len() > 1);
        self.name.set_visible(known.is_some());
        self.other_field.set_visible(known.is_none());
        if let Some(person) = known {
            self.name.set_text(&person.called);
            self.corner
                .set_look(people::look(&self.paths.looks, person.id));
        }
        let mut face = self.faces.first_child();
        for at in 0..MOST {
            let Some(widget) = face else { break };
            if let Some(button) = widget.downcast_ref::<gtk::ToggleButton>() {
                button.set_active(Some(at) == person);
            }
            face = widget.next_sibling();
        }
        self.draw_sky();
    }

    /// The one before or after.
    fn step(self: &Rc<Self>, by: isize) {
        let many = self.people.len().min(MOST);
        if let Some(now) = self.chosen.get()
            && many > 1
            && self.step.get() == Step::Typing
        {
            self.choose(Some(now.saturating_add_signed(by).min(many - 1)));
        }
    }

    // The login.

    fn connect(self: &Rc<Self>, go: &gtk::Button) {
        let weak = Rc::downgrade(self);
        let log_in = move || {
            if let Some(form) = weak.upgrade() {
                form.log_in();
            }
        };
        self.entry.connect_activate({
            let log_in = log_in.clone();
            move |_| log_in()
        });
        go.connect_clicked(move |_| log_in());
        let entry = self.entry.clone();
        self.other.connect_activate(move |_| {
            entry.grab_focus();
        });
        // What was wrong is so no longer once something else is typed.
        let weak = Rc::downgrade(self);
        self.entry.connect_changed(move |entry| {
            if let Some(form) = weak.upgrade()
                && !entry.text().is_empty()
                && form.wrong.borrow().is_some()
            {
                form.set_wrong(None);
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(form) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            match key {
                gdk::Key::Escape => {
                    form.entry.set_text("");
                    if form.step.get() == Step::Question || form.chosen.get().is_none() {
                        form.choose(form.chosen.get().or(form.listed.get()));
                        form.focus();
                    }
                }
                gdk::Key::Up => form.step(-1),
                gdk::Key::Down => form.step(1),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        self.column.add_controller(keys);
    }

    fn log_in(&self) {
        match self.step.get() {
            Step::Waiting | Step::Gone => return,
            Step::Question => {
                self.wait();
                self.greetd.ask(Ask::Answer(Secret::take(&self.entry)));
                return;
            }
            Step::Typing => {}
        }
        let person = self.chosen.get().and_then(|index| self.people.get(index));
        let name = match person {
            Some(person) => person.name.clone(),
            None => self.other.text().trim().to_owned(),
        };
        if name.is_empty() {
            self.other.grab_focus();
            return;
        }
        let Some(session) = self.sessions.get(self.session.get()) else {
            return;
        };
        self.asked.borrow_mut().clone_from(&name);
        self.said.borrow_mut().clear();
        self.set_wrong(None);
        self.wait();
        self.greetd.ask(Ask::LogIn {
            name,
            secret: Secret::take(&self.entry),
            start: session.start.clone(),
        });
    }

    /// PAM has it now.
    fn wait(&self) {
        self.step.set(Step::Waiting);
        self.entry.set_placeholder_text(Some("Checking…"));
        self.entry.set_editable(false);
        self.field.update_state(&[State::Busy(true)]);
    }

    /// The field is for the password again.
    fn typing(&self) {
        self.step.set(Step::Typing);
        self.ask_for(PASSWORD, true);
    }

    fn ask_for(&self, words: &str, hidden: bool) {
        self.entry.set_placeholder_text(Some(words));
        self.entry.update_property(&[Property::Label(words)]);
        self.entry.set_editable(true);
        self.field.update_state(&[State::Busy(false)]);
        if let Some(text) = self.entry.delegate().and_downcast::<gtk::Text>() {
            text.set_visibility(!hidden);
        }
    }

    fn listen(self: &Rc<Self>, told: async_channel::Receiver<Told>) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(told) = told.recv().await {
                let Some(form) = weak.upgrade() else { return };
                form.hear(told);
            }
        });
    }

    fn hear(&self, told: Told) {
        match told {
            Told::Message(words) => {
                self.said.borrow_mut().push(words);
                return;
            }
            Told::Question { words, hidden } => {
                self.step.set(Step::Question);
                self.ask_for(words.trim_end_matches(':'), hidden);
                let said = std::mem::take(&mut *self.said.borrow_mut()).join(" ");
                self.set_wrong((!said.is_empty()).then_some(said));
            }
            Told::Wrong => {
                self.typing();
                // PAM's own words say more: that the account is closed for ten minutes.
                let said = std::mem::take(&mut *self.said.borrow_mut()).join(" ");
                let words = if said.is_empty() {
                    "Wrong password".into()
                } else {
                    said
                };
                self.set_wrong(Some(words));
            }
            Told::Empty => self.typing(),
            Told::Broken(why) => {
                self.typing();
                self.set_wrong(Some(why));
            }
            Told::Started => {
                self.step.set(Step::Gone);
                people::remember(&self.paths.last, &self.asked.borrow());
                tell("session");
                return;
            }
        }
        self.focus();
    }

    // The line under the field.

    fn set_wrong(&self, words: Option<String>) {
        if words.is_some() {
            self.field.add_css_class("wrong");
        } else {
            self.field.remove_css_class("wrong");
        }
        let invalid = if words.is_some() {
            gtk::AccessibleInvalidState::True
        } else {
            gtk::AccessibleInvalidState::False
        };
        self.entry.update_state(&[State::Invalid(invalid)]);
        *self.wrong.borrow_mut() = words;
        self.show_note();
    }

    fn show_note(&self) {
        let wrong = self.wrong.borrow();
        let caps = self.corner.has_caps() && wrong.is_none();
        let words = match &*wrong {
            Some(words) => words.as_str(),
            None if caps => "Caps Lock is on",
            // Its line stays, or the field would jump.
            None => "",
        };
        self.note_icon.set_visible(caps);
        for (class, on) in [("caps", caps), ("wrong", wrong.is_some())] {
            if on {
                self.note.add_css_class(class);
            } else {
                self.note.remove_css_class(class);
            }
        }
        if self.note_text.text() != words {
            self.note_text.set_text(words);
            if !words.is_empty() {
                self.note_text
                    .announce(words, gtk::AccessibleAnnouncementPriority::High);
            }
        }
    }

    /// What the login screen has in the menu, beyond what every one has.
    fn power_menu(self: &Rc<Self>) {
        self.corner
            .set_power_menu(|menu| self.fill_power_menu(menu));
    }

    fn fill_power_menu(self: &Rc<Self>, menu: &Menu) {
        let weak = Rc::downgrade(self);
        let icon = gtk::Image::from_icon_name("lucide-user-symbolic");
        menu.item(Some(icon), "Someone else…", move || {
            if let Some(form) = weak.upgrade() {
                form.choose(None);
            }
        });
        let icon = gtk::Image::from_icon_name("lucide-terminal-symbolic");
        menu.item(Some(icon), "Text login (F1)", || tell("text"));
        if self.sessions.len() > 1 {
            menu.line();
            menu.about("Start");
            let checks: Rc<Vec<gtk::Image>> = Rc::new(
                (0..self.sessions.len())
                    .map(|_| gtk::Image::from_icon_name("lucide-check-symbolic"))
                    .collect(),
            );
            for (index, session) in self.sessions.iter().enumerate() {
                let mark = checks[index].clone();
                mark.set_opacity(f64::from(u8::from(index == 0)));
                let (weak, checks) = (Rc::downgrade(self), checks.clone());
                menu.item(Some(mark), &session.name, move || {
                    if let Some(form) = weak.upgrade() {
                        form.session.set(index);
                    }
                    for (at, check) in checks.iter().enumerate() {
                        check.set_opacity(f64::from(u8::from(at == index)));
                    }
                });
            }
        }
    }
}

impl Front for Form {
    const TITLE: &'static str = "Log in to skyarch";
    const LAYER: Layer = Layer::Top;

    fn dress(&self, window: &gtk::ApplicationWindow) {
        text_with_f1(window);
        self.corner.dress(window);
    }

    fn is_dark(&self) -> bool {
        self.corner.is_dark()
    }

    fn connect_look(&self, heard: Box<dyn Fn()>) {
        *self.redraw.borrow_mut() = Some(heard);
    }

    fn lines(&self, over: &gtk::Overlay, height: i32) -> usize {
        if self.over.borrow().as_ref() != Some(over) {
            return skyarch_wallpaper::LINES;
        }
        let top = f64::from(self.column_top(height)) / f64::from(height.max(1));
        let room = (top - HORIZON) / LINE - 0.8;
        room.max(0.0) as usize
    }

    /// On the first of them. Where it is already it stays: somebody may be typing.
    fn arrive(self: &Rc<Self>, window: &gtk::ApplicationWindow, over: &gtk::Overlay) {
        if self.over.borrow().is_some() {
            return;
        }
        self.enter(over);
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        self.focus();
    }

    fn leave(&self, over: &gtk::Overlay) {
        if self.over.borrow().as_ref() != Some(over) {
            return;
        }
        over.remove_overlay(&self.clock);
        over.remove_overlay(&self.column);
        over.remove_overlay(self.corner.root());
        *self.over.borrow_mut() = None;
    }

    fn settled(self: &Rc<Self>) {
        self.focus();
        self.corner.settled();
    }
}
