//! Bluetooth: its switch, the devices that are paired, and those nearby to pair with.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Orientation, glib};
use skyarch_system::Error;
use skyarch_system::bluetooth::{Adapter, Bluetooth, Device, Kind, Manager, Question};
use skyarch_system::inputs::{self, Going};
use skyarch_ui::{self as ui, Dialog, Field, Row, Size, Toasts, Tone, Variant};

use crate::pieces::{Following, Place, Rows, Switch, away, keep, window_of};

pub(crate) const ICON: &str = "lucide-bluetooth-symbolic";

/// The page. Keep it for as long as its [`root`](Self::root) is shown.
#[derive(Debug)]
pub struct BluetoothPage {
    place: Place,
    toasts: Toasts,
    manager: RefCell<Option<Manager>>,
    now: RefCell<Bluetooth>,
    /// The adapter that was asked to look for devices, by its ID.
    looking: RefCell<Option<String>>,
    /// The devices something is under way with, by their IDs.
    busy: RefCell<Vec<String>>,
    /// The dialog of a pairing, and which device it's about.
    asking: RefCell<Option<(String, Dialog)>>,
    /// Codes to type on other devices, for when that dialog is closed.
    later: RefCell<Vec<Question>>,
    on: Switch,
    on_row: Row,
    paired: gtk::Box,
    paired_rows: Rows<(Device, bool)>,
    nearby: gtk::Box,
    nearby_rows: Rows<(Device, bool)>,
    none: gtk::Box,
    following: RefCell<Vec<Following>>,
}

impl BluetoothPage {
    pub fn new(toasts: &Toasts) -> Rc<BluetoothPage> {
        let this = Rc::new_cyclic(|this: &std::rc::Weak<BluetoothPage>| {
            let page = gtk::Box::new(Orientation::Vertical, 12);
            let toggled = this.clone();
            let on = Switch::new(move |on| {
                if let Some(this) = toggled.upgrade() {
                    this.set_on(on);
                }
            });
            let on_row = Row::new("Bluetooth", "")
                .with_icon("lucide-bluetooth-symbolic")
                .with(on.widget());
            let list = ui::list();
            list.append(on_row.root());
            page.append(&list);
            let part = |title: &gtk::Widget| {
                let part = gtk::Box::new(Orientation::Vertical, 12);
                part.append(title);
                let rows = Rows::new();
                part.append(rows.list());
                part.set_visible(false);
                page.append(&part);
                (part, rows)
            };
            let (paired, paired_rows) = part(ui::heading("Paired").upcast_ref());
            let title = gtk::Box::new(Orientation::Horizontal, 8);
            title.append(&ui::heading("Nearby"));
            title.append(&ui::spinner());
            let (nearby, nearby_rows) = part(title.upcast_ref());
            let none = ui::nothing(
                "lucide-bluetooth-symbolic",
                "Nothing found yet. Put the device in pairing mode: most have a button for it.",
            );
            nearby.append(&none);
            BluetoothPage {
                place: Place::new(&page),
                toasts: toasts.clone(),
                manager: RefCell::default(),
                now: RefCell::default(),
                looking: RefCell::default(),
                busy: RefCell::default(),
                asking: RefCell::default(),
                later: RefCell::default(),
                on,
                on_row,
                paired,
                paired_rows,
                nearby,
                nearby_rows,
                none,
                following: RefCell::default(),
            }
        });
        this.start();
        this
    }

    pub fn root(&self) -> &gtk::Widget {
        self.place.root()
    }

    fn start(self: &Rc<Self>) {
        self.place.connect_again(self, BluetoothPage::follow);
        // Looking for devices costs power and slows other radio down: only while it's looked at.
        for shown in [true, false] {
            let this = Rc::downgrade(self);
            let changed = move |_: &gtk::Widget| {
                if let Some(this) = this.upgrade() {
                    this.look(shown);
                }
            };
            match shown {
                true => self.root().connect_map(changed),
                false => self.root().connect_unmap(changed),
            };
        }
        self.follow();
    }

    /// Follows BlueZ from now on.
    fn follow(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        let following = keep(async move {
            let opened = away(|| Manager::system().map(|manager| (manager.watch(), manager))).await;
            let (heard, manager) = match opened {
                Some(Ok(opened)) => opened,
                Some(Err(error)) => {
                    if let Some(this) = this.upgrade() {
                        this.place.show_error(ICON, &error);
                    }
                    return;
                }
                None => return,
            };
            if let Some(this) = this.upgrade() {
                *this.manager.borrow_mut() = Some(manager);
            }
            let mut answers = false;
            while let Ok(now) = heard.recv().await {
                let Some(this) = this.upgrade() else { return };
                match now {
                    Ok(now) => {
                        // Not before there is a BlueZ, and again after it went and came back.
                        if !answers {
                            this.answer_questions();
                        }
                        answers = true;
                        this.show(now);
                    }
                    Err(error) => {
                        answers = false;
                        this.looking.take();
                        match error {
                            Error::Missing(_) => this.show_missing(
                                "Bluetooth isn't running, or this computer has none.",
                            ),
                            error => this.place.show_error(ICON, &error),
                        }
                    }
                }
            }
        });
        *self.following.borrow_mut() = vec![following];
    }

    fn show_missing(&self, why: &str) {
        self.place.show_missing(ICON, why);
    }

    fn show(self: &Rc<Self>, now: Bluetooth) {
        let Some(adapter) = &now.adapter else {
            *self.now.borrow_mut() = now;
            self.looking.take();
            self.show_missing("This computer has no Bluetooth adapter.");
            return;
        };
        self.on.show(adapter.on);
        self.on.widget().set_sensitive(!adapter.blocked);
        self.on_row
            .set_detail(&match (adapter.blocked, adapter.on) {
                (true, _) => "Turned off by a key or a switch of this computer".to_owned(),
                (_, true) => format!("Others see this computer as {}", adapter.name),
                (_, false) => "Off".to_owned(),
            });
        let on = adapter.on;
        *self.now.borrow_mut() = now;
        self.show_devices();
        let now = self.now.borrow();
        self.paired.set_visible(on && !now.paired.is_empty());
        self.nearby.set_visible(on);
        self.nearby_rows.list().set_visible(!now.nearby.is_empty());
        self.none.set_visible(now.nearby.is_empty());
        drop(now);
        if !on {
            self.looking.take();
        }
        self.look(self.root().is_mapped());
        self.place.show_page();
    }

    fn show_devices(self: &Rc<Self>) {
        let now = self.now.borrow().clone();
        let busy = self.busy.borrow().clone();
        for (rows, devices) in [
            (&self.paired_rows, now.paired),
            (&self.nearby_rows, now.nearby),
        ] {
            let devices = devices.into_iter().map(|device| {
                let busy = busy.iter().any(|id| id == device.id());
                (device, busy)
            });
            rows.show(devices.collect(), |(device, busy)| {
                self.row(device, *busy).root().clone().upcast()
            });
        }
    }

    fn row(self: &Rc<Self>, device: &Device, busy: bool) -> Row {
        let detail = match (busy, device.connected, device.battery) {
            (true, ..) if !device.paired => "Pairing".to_owned(),
            (true, ..) => "One moment".to_owned(),
            (_, true, Some(battery)) => format!("Connected, battery {battery} %"),
            (_, true, None) => "Connected".to_owned(),
            _ => String::new(),
        };
        let mut row = Row::new(&device.name, &detail).with_icon(icon(device.kind));
        if busy {
            row = row.with(&ui::spinner());
            if !device.paired {
                let stop = ui::icon_button(
                    "lucide-x-symbolic",
                    &format!("Stop pairing with {}", device.name),
                );
                let (this, device) = (Rc::downgrade(self), device.clone());
                stop.connect_clicked(move |_| {
                    let manager = this
                        .upgrade()
                        .and_then(|this| this.manager.borrow().clone());
                    if let Some(manager) = manager {
                        // Pairing itself says how it ended.
                        let device = device.clone();
                        glib::spawn_future_local(away(move || manager.cancel(&device)));
                    }
                });
                row = row.with(&stop);
            }
            return row;
        }
        let (word, variant) = match (device.paired, device.connected) {
            (false, _) => ("Pair", Variant::Outline),
            (true, false) => ("Connect", Variant::Outline),
            (true, true) => ("Disconnect", Variant::Ghost),
        };
        if device.paired {
            let (this, gone) = (Rc::downgrade(self), device.clone());
            let forget = ui::confirm_button(
                "lucide-trash-2-symbolic",
                "Forget",
                &format!("Forget {}", device.name),
                move || {
                    if let Some(this) = this.upgrade() {
                        this.part_with(&gone, "Forget", Manager::forget);
                    }
                },
            );
            row = row.with(&forget);
        }
        let act = ui::button(word, variant);
        ui::dress(&act, variant, Size::Small);
        ui::speak(&act, &format!("{word}: {}", device.name));
        let (this, device) = (Rc::downgrade(self), device.clone());
        act.connect_clicked(move |_| {
            let Some(this) = this.upgrade() else { return };
            match (device.paired, device.connected) {
                (false, _) => this.act(&device, Manager::pair),
                (true, false) => this.act(&device, Manager::connect),
                (true, true) => this.part_with(&device, "Disconnect", Manager::disconnect),
            }
        });
        row.with(&act)
    }

    fn act(self: &Rc<Self>, device: &Device, work: fn(&Manager, &Device) -> Result<(), Error>) {
        let Some(manager) = self.manager.borrow().clone() else {
            return;
        };
        let id = device.id().to_owned();
        self.busy.borrow_mut().push(id.clone());
        self.show_devices();
        let (this, device) = (self.clone(), device.clone());
        glib::spawn_future_local(async move {
            let done = away(move || work(&manager, &device)).await;
            this.busy.borrow_mut().retain(|busy| *busy != id);
            this.show_devices();
            this.end_question_of(&id);
            if let Some(Err(error)) = done {
                this.toasts.show(&error.to_string(), Tone::Bad);
            }
        });
    }

    /// What makes a device go; asks first if nothing is left to type or to point with.
    fn part_with(
        self: &Rc<Self>,
        device: &Device,
        word: &str,
        work: fn(&Manager, &Device) -> Result<(), Error>,
    ) {
        let lost = inputs::lost(Going::One(&device.address)).words();
        let (Some(lost), Some(parent)) = (lost, window_of(self.root())) else {
            return self.act(device, work);
        };
        let (this, gone) = (Rc::downgrade(self), device.clone());
        ui::confirm(
            &parent,
            &format!("{word} {}?", device.name),
            &format!("No other {lost} is connected."),
            word,
            move || {
                if let Some(this) = this.upgrade() {
                    this.act(&gone, work);
                }
            },
        );
    }

    /// Turns Bluetooth on or off; asks first if nothing is left to type or to point with.
    fn set_on(self: &Rc<Self>, on: bool) {
        let lost = inputs::lost(Going::AllBluetooth).words();
        let (Some(lost), Some(parent)) = (lost.filter(|_| !on), window_of(self.root())) else {
            return self.switch(on);
        };
        let this = Rc::downgrade(self);
        let dialog = ui::confirm(
            &parent,
            "Turn Bluetooth off?",
            &format!("No other {lost} is connected."),
            "Turn off",
            move || {
                if let Some(this) = this.upgrade() {
                    this.on.show(false);
                    this.switch(false);
                }
            },
        );
        // Closed, however that was: still on, unless it's turned off then.
        let this = Rc::downgrade(self);
        dialog.window().connect_close_request(move |_| {
            if let Some(this) = this.upgrade() {
                this.on.show(true);
            }
            glib::Propagation::Proceed
        });
    }

    fn switch(self: &Rc<Self>, on: bool) {
        let (manager, adapter) = (self.manager.borrow().clone(), self.adapter());
        if let (Some(manager), Some(adapter)) = (manager, adapter) {
            let this = self.clone();
            glib::spawn_future_local(async move {
                if let Some(Err(error)) = away(move || manager.set_on(&adapter, on)).await {
                    this.on.show(!on);
                    this.toasts.show(&error.to_string(), Tone::Bad);
                }
            });
        }
    }

    fn adapter(&self) -> Option<Adapter> {
        self.now.borrow().adapter.clone()
    }

    /// Looks for devices, or stops, if that isn't so already.
    fn look(&self, on: bool) {
        let (manager, adapter) = (self.manager.borrow().clone(), self.adapter());
        let (Some(manager), Some(adapter)) = (manager, adapter.filter(|adapter| adapter.on)) else {
            return;
        };
        // Another one, or one that came back, wasn't asked yet.
        let asked = on.then(|| adapter.id().to_owned());
        if self.looking.replace(asked.clone()) != asked {
            // Not finding any is all there is to see of a failure.
            glib::spawn_future_local(away(move || manager.look(&adapter, on)));
        }
    }

    /// Shows what BlueZ asks about a pairing.
    fn answer_questions(self: &Rc<Self>) {
        let Some(manager) = self.manager.borrow().clone() else {
            return;
        };
        let this = Rc::downgrade(self);
        let answering = keep(async move {
            let Some(Ok(questions)) = away(move || manager.questions()).await else {
                return;
            };
            while let Ok(question) = questions.recv().await {
                let Some(this) = this.upgrade() else { return };
                this.ask(question);
            }
        });
        let mut following = self.following.borrow_mut();
        // The first follows BlueZ; the one before answered for one that is gone.
        following.truncate(1);
        following.push(answering);
    }

    /// Closes the question about this device, if it's open; another's stays.
    fn end_question_of(self: &Rc<Self>, id: &str) {
        self.later.borrow_mut().retain(|later| later.id() != id);
        let its = self
            .asking
            .borrow()
            .as_ref()
            .is_some_and(|(of, _)| of == id);
        if its {
            self.end_question();
        }
    }

    fn end_question(&self) {
        let asked = self.asking.borrow_mut().take();
        if let Some((_, asked)) = asked {
            asked.close();
        }
    }

    fn ask(self: &Rc<Self>, question: Question) {
        let id = question.id().to_owned();
        if matches!(question, Question::Over { .. }) {
            return self.end_question_of(&id);
        }
        let open = {
            let asking = self.asking.borrow();
            asking
                .as_ref()
                .is_some_and(|(of, dialog)| *of != id && dialog.window().is_visible())
        };
        if open {
            self.later.borrow_mut().push(question);
            return;
        }
        self.end_question();
        let Some(parent) = window_of(self.root()) else {
            return;
        };
        let dialog = match question {
            Question::Over { .. } => return,
            Question::Type { device, code, .. } => {
                let dialog = Dialog::new(
                    &parent,
                    &format!("Pair with {device}"),
                    "Type this code on the device, then Enter.",
                );
                dialog.body().append(&shown_code(&code));
                dialog.add_cancel("Close");
                dialog
            }
            Question::SameCode {
                device,
                code,
                answer,
                ..
            } => {
                let dialog = Dialog::new(
                    &parent,
                    &format!("Pair with {device}"),
                    "Does the device show this code too?",
                );
                dialog.body().append(&shown_code(&code));
                dialog.add_cancel("No");
                answers(&dialog, "Yes, pair", move || Some(true), answer);
                dialog
            }
            Question::Allow { device, answer, .. } => {
                let dialog = Dialog::new(
                    &parent,
                    &format!("Let {device} connect?"),
                    "It wants to pair with this computer. Say no if you didn't start that.",
                );
                dialog.add_cancel("No");
                answers(&dialog, "Yes", move || Some(true), answer);
                dialog
            }
            Question::Code {
                device,
                digits,
                answer,
                ..
            } => {
                let dialog = Dialog::new(
                    &parent,
                    &format!("Pair with {device}"),
                    "The device shows a code, or it's on the device or in its papers. Often it's \
                     0000 or 1234.",
                );
                let code = ui::input("");
                code.set_activates_default(true);
                if digits {
                    code.set_input_purpose(gtk::InputPurpose::Digits);
                    code.set_max_length(6);
                }
                dialog.body().append(Field::new("Code", &code).root());
                dialog.add_cancel("Cancel");
                let typed = move || {
                    let code = code.text().trim().to_owned();
                    (!code.is_empty()).then_some(code)
                };
                answers(&dialog, "Pair", typed, answer);
                dialog
            }
        };
        let this = Rc::downgrade(self);
        dialog.window().connect_unmap(move |_| {
            // Not from within what closes it.
            let this = this.clone();
            glib::idle_add_local_once(move || {
                let Some(this) = this.upgrade() else { return };
                let next = {
                    let mut later = this.later.borrow_mut();
                    (!later.is_empty()).then(|| later.remove(0))
                };
                if let Some(next) = next {
                    this.ask(next);
                }
            });
        });
        dialog.present();
        *self.asking.borrow_mut() = Some((id, dialog));
    }
}

/// Adds the button that answers a question with what `given` gives. Closing the dialog in any
/// other way drops the answer with it, which is a no.
fn answers<T: 'static>(
    dialog: &Dialog,
    yes: &str,
    given: impl Fn() -> Option<T> + 'static,
    answer: async_channel::Sender<T>,
) {
    let answer = Rc::new(RefCell::new(Some(answer)));
    let closed = answer.clone();
    dialog.window().connect_close_request(move |_| {
        closed.borrow_mut().take();
        glib::Propagation::Proceed
    });
    let window = dialog.window().downgrade();
    dialog
        .add_action(yes, Variant::Solid)
        .connect_clicked(move |_| {
            let Some(given) = given() else { return };
            if let Some(answer) = answer.borrow_mut().take() {
                let _ = answer.try_send(given);
            }
            if let Some(window) = window.upgrade() {
                window.close();
            }
        });
}

fn shown_code(code: &str) -> gtk::Label {
    let code = ui::page_title(code);
    code.set_xalign(0.5);
    code.set_selectable(true);
    code
}

pub(crate) fn icon(kind: Kind) -> &'static str {
    match kind {
        Kind::Headphones => "lucide-headphones-symbolic",
        Kind::Speaker => "lucide-speaker-symbolic",
        Kind::Keyboard => "lucide-keyboard-symbolic",
        Kind::Mouse => "lucide-mouse-symbolic",
        Kind::Gamepad => "lucide-gamepad-2-symbolic",
        Kind::Tablet => "lucide-touchpad-symbolic",
        Kind::Phone => "lucide-smartphone-symbolic",
        Kind::Computer => "lucide-laptop-symbolic",
        Kind::Printer => "lucide-printer-symbolic",
        Kind::Other => "lucide-bluetooth-symbolic",
    }
}
