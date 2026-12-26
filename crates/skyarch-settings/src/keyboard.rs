//! Keyboard & pointer: the layout, how a held key repeats, and how the mouse and the touchpad
//! move and scroll. skyarch's daemon sets it and keeps it.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Orientation, glib};
use skyarch_system::Error;
use skyarch_system::desktop::{self, Desktop, Input, InputChange, Touchpad};
use skyarch_system::light::Light;
use skyarch_system::region::{AtLogin, Consoles, LoginKeyboard, Manager};
use skyarch_system::regions::{self, Keyboard};
use skyarch_ui::{self as ui, Row, Select, Toasts, Variant};

use crate::pieces::{
    Following, Percent, Place, Switch, Warning, away, forget_button, keep, light_row, tried,
};

/// The page. Keep it for as long as its [`root`](Self::root) is shown.
#[derive(Debug)]
pub struct KeyboardPage {
    place: Place,
    toasts: Toasts,
    desktop: RefCell<Option<Desktop>>,
    keyboards: RefCell<Vec<Keyboard>>,
    now: RefCell<Input>,
    /// Of the file that keeps what was chosen.
    warning: Warning,
    /// Has the light under the keys, on a computer with one.
    keys_light: gtk::Box,
    layout: Select,
    layout_row: Row,
    login: RefCell<Option<LoginKeyboard>>,
    consoles: RefCell<Consoles>,
    login_row: Row,
    login_same: gtk::Button,
    delay: Select,
    rate: Select,
    speed: Rc<Percent>,
    acceleration: Switch,
    natural_scroll: Switch,
    left_handed: Switch,
    touchpad: gtk::Box,
    tap: Switch,
    touchpad_natural_scroll: Switch,
    off_while_typing: Switch,
    forget: gtk::Button,
    following: RefCell<Vec<Following>>,
    light: RefCell<Option<Following>>,
}

/// In milliseconds.
const DELAYS: [u32; 6] = [200, 300, 400, 600, 800, 1000];
/// Letters a second.
const RATES: [u32; 6] = [0, 10, 25, 35, 50, 70];
/// What isn't in the list: several layouts of a config.
const OTHER: &str = "other";

type Change = fn(bool) -> InputChange;

impl KeyboardPage {
    pub fn new(toasts: &Toasts) -> Rc<KeyboardPage> {
        let this = Rc::new_cyclic(|this: &std::rc::Weak<KeyboardPage>| {
            let page = gtk::Box::new(Orientation::Vertical, 12);
            let warning = Warning::default();
            page.append(warning.root());
            let section = |name: &str| {
                let part = gtk::Box::new(Orientation::Vertical, 12);
                part.append(&ui::heading(name));
                let list = ui::list();
                part.append(&list);
                page.append(&part);
                (part, list)
            };
            let switch = |list: &gtk::Box, name: &str, about: &str, change: Change| {
                let asked = this.clone();
                let switch = Switch::new(move |on| {
                    if let Some(this) = asked.upgrade() {
                        this.change(change(on));
                    }
                });
                list.append(Row::new(name, about).with(switch.widget()).root());
                switch
            };

            let (_, keys) = section("Keyboard");
            let layout = Select::searchable("Keyboard layout");
            let layout_row = Row::new("Layout", "")
                .with_icon("lucide-keyboard-symbolic")
                .with(layout.root());
            keys.append(layout_row.root());
            let login_same = ui::button("Use it there too", Variant::Outline);
            let asked = this.clone();
            login_same.connect_clicked(move |_| {
                if let Some(this) = asked.upgrade() {
                    this.use_at_login();
                }
            });
            let login_row = Row::new("At the login screen and in the console", "")
                .with_icon("lucide-log-in-symbolic")
                .with(&login_same);
            login_row.root().set_visible(false);
            let delay = Select::new("Time until a held key repeats");
            keys.append(
                Row::new("Repeat a held key after", "")
                    .with(delay.root())
                    .root(),
            );
            let rate = Select::new("How fast a held key repeats");
            keys.append(Row::new("Then as fast as", "").with(rate.root()).root());
            let field = ui::input("Type here to try it");
            field.set_hexpand(true);
            let row = gtk::Box::new(Orientation::Horizontal, 0);
            row.add_css_class("ui-row");
            row.append(&field);
            keys.append(&row);
            // Last: it asks for the system's keyboard to be changed, and it comes when a layout is
            // chosen, so the key after that mustn't land on it.
            keys.append(login_row.root());

            let keys_light = gtk::Box::new(Orientation::Vertical, 0);
            page.append(&keys_light);

            let (_, mouse) = section("Mouse");
            let asked = this.clone();
            let speed = Percent::new("Pointer speed", 0, move |to, _| {
                let ask = asked.upgrade().map(|this| {
                    this.ask(InputChange {
                        speed: Some((f64::from(to) - 50.0) / 50.0),
                        ..InputChange::default()
                    })
                });
                async move {
                    match ask {
                        Some(ask) => ask.await,
                        None => false,
                    }
                }
            });
            mouse.append(
                Row::new("Speed", "")
                    .with_icon("lucide-mouse-symbolic")
                    .with(speed.root())
                    .root(),
            );
            let acceleration = switch(
                &mouse,
                "Acceleration",
                "The pointer goes further when you move faster",
                |on| InputChange {
                    acceleration: Some(on),
                    ..InputChange::default()
                },
            );
            let natural_scroll = switch(
                &mouse,
                "Natural scrolling",
                "The page moves with the wheel, not against it",
                |on| InputChange {
                    natural_scroll: Some(on),
                    ..InputChange::default()
                },
            );
            let left_handed = switch(
                &mouse,
                "Left-handed",
                "Swaps the left and the right button",
                |on| InputChange {
                    left_handed: Some(on),
                    ..InputChange::default()
                },
            );

            let (touchpad, pad) = section("Touchpad");
            let tap = switch(
                &pad,
                "Tap to click",
                "Two fingers for the right button",
                |on| InputChange {
                    touchpad_tap: Some(on),
                    ..InputChange::default()
                },
            );
            let touchpad_natural_scroll = switch(
                &pad,
                "Natural scrolling",
                "The page moves with your fingers",
                |on| InputChange {
                    touchpad_natural_scroll: Some(on),
                    ..InputChange::default()
                },
            );
            let off_while_typing = switch(
                &pad,
                "Off while typing",
                "So that your palm doesn't move the pointer",
                |on| InputChange {
                    touchpad_off_while_typing: Some(on),
                    ..InputChange::default()
                },
            );
            let asked = this.clone();
            let forget = forget_button("the keyboard and the pointers", move || {
                if let Some(this) = asked.upgrade() {
                    this.forget();
                }
            });
            page.append(&forget);
            KeyboardPage {
                place: Place::new(&page),
                toasts: toasts.clone(),
                desktop: RefCell::default(),
                keyboards: RefCell::default(),
                now: RefCell::default(),
                warning,
                keys_light,
                layout,
                layout_row,
                login: RefCell::default(),
                consoles: RefCell::default(),
                login_row,
                login_same,
                delay,
                rate,
                speed,
                acceleration,
                natural_scroll,
                left_handed,
                touchpad,
                tap,
                touchpad_natural_scroll,
                off_while_typing,
                forget,
                following: RefCell::default(),
                light: RefCell::default(),
            }
        });
        this.connect();
        let start = |this: &Rc<KeyboardPage>| {
            *this.following.borrow_mut() = vec![this.follow(), this.follow_login()];
        };
        this.place.connect_again(&this, start);
        start(&this);
        // The daemon has no part in it.
        *this.light.borrow_mut() = Some(light_row(
            &this.keys_light,
            toasts,
            ("Keyboard light", "lucide-sun-symbolic"),
            Light::keyboard,
        ));
        this
    }

    /// Follows the daemon from now on.
    fn follow(self: &Rc<Self>) -> Following {
        let page = Rc::downgrade(self);
        keep(async move {
            let opened = away(|| {
                let desktop = Desktop::session()?;
                Ok::<_, Error>((desktop.watch_input(), desktop, regions::keyboards()))
            });
            let (heard, desktop, keyboards) = match opened.await {
                Some(Ok(opened)) => opened,
                Some(Err(error)) => {
                    if let Some(this) = page.upgrade() {
                        this.missing(&error);
                    }
                    return;
                }
                None => return,
            };
            if let Some(this) = page.upgrade() {
                *this.desktop.borrow_mut() = Some(desktop);
                *this.keyboards.borrow_mut() = keyboards;
            }
            while let Ok(now) = heard.recv().await {
                let Some(this) = page.upgrade() else { return };
                match now {
                    Ok(now) => this.show(now),
                    Err(error) => this.missing(&error),
                }
            }
        })
    }

    /// Follows the keyboard outside the session; without localed the page says nothing of it.
    fn follow_login(self: &Rc<Self>) -> Following {
        let page = Rc::downgrade(self);
        keep(async move {
            let opened = away(|| {
                let heard = Manager::system()?.watch_login_keyboard();
                Ok::<_, Error>((heard, Consoles::read()))
            });
            let Some(Ok((heard, consoles))) = opened.await else {
                return;
            };
            if let Some(this) = page.upgrade() {
                *this.consoles.borrow_mut() = consoles;
            }
            while let Ok(now) = heard.recv().await {
                let Some(this) = page.upgrade() else { return };
                *this.login.borrow_mut() = now.ok();
                this.show_login();
            }
        })
    }

    /// Whether the login screen has the layout of this page.
    fn show_login(&self) {
        let (login, now) = (self.login.borrow(), self.now.borrow().keyboard());
        let Some(login) = login.as_ref().filter(|_| !now.layout.is_empty()) else {
            self.login_row.root().set_visible(false);
            return;
        };
        let compared = self.consoles.borrow().compare(login, &now);
        let console = login.console();
        // Where it's set and the console has only something like it, setting it once more would
        // change nothing.
        let another = matches!(compared, AtLogin::Another { .. });
        self.login_same.set_visible(another);
        self.login_row.set_detail(&match compared {
            AtLogin::Same => "The same layout".to_owned(),
            AtLogin::Similar { y_and_z: true } => format!(
                "The console hasn't got your layout and takes a similar one, “{console}”. Y and Z are \
                 swapped there: mind them when you type a password"
            ),
            AtLogin::Similar { y_and_z: false } => format!(
                "The console hasn't got your layout and takes a similar one, “{console}”. A password \
                 may have to be typed otherwise there"
            ),
            AtLogin::Another { has: true } => format!(
                "It uses “{console}”. A disk's password prompt takes another one only with the next \
                 update of the kernel"
            ),
            AtLogin::Another { has: false } => format!(
                "It uses “{console}”. The console hasn't got your layout: it takes a similar one, \
                 with which a password may have to be typed otherwise"
            ),
        });
        self.login_row.root().set_visible(true);
    }

    fn use_at_login(&self) {
        let keyboard = self.now.borrow().keyboard();
        let work = move || Manager::system()?.set_login_keyboard(&keyboard);
        glib::spawn_future_local(tried(self.toasts.clone(), work));
    }

    /// The selects say what was chosen.
    fn connect(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        self.layout.connect_chosen(move |id| {
            let Some(this) = this.upgrade() else { return };
            let before = this.now.borrow().keyboard();
            let keyboards = this.keyboards.borrow();
            let chosen = keyboards.iter().find(|keyboard| keyboard.id() == id);
            let keyboard = chosen.map(|keyboard| keyboard.xkb().after(&before));
            drop(keyboards);
            if let Some(keyboard) = keyboard {
                this.change(InputChange {
                    keyboard: Some(keyboard),
                    ..InputChange::default()
                });
            }
        });
        let this = Rc::downgrade(self);
        self.delay.connect_chosen(move |id| {
            if let Some(this) = this.upgrade() {
                this.change(InputChange {
                    repeat_delay: id.parse().ok(),
                    ..InputChange::default()
                });
            }
        });
        let this = Rc::downgrade(self);
        self.rate.connect_chosen(move |id| {
            if let Some(this) = this.upgrade() {
                this.change(InputChange {
                    repeat_rate: id.parse().ok(),
                    ..InputChange::default()
                });
            }
        });
    }

    pub fn root(&self) -> &gtk::Widget {
        self.place.root()
    }

    fn missing(&self, error: &Error) {
        self.place.show_error("lucide-keyboard-symbolic", error);
    }

    fn show(&self, now: Input) {
        self.warning.show(&now.problem);
        self.forget.set_visible(now.kept);
        self.show_layout(&now.keyboard());
        show_number(&self.delay, &DELAYS, now.repeat_delay, |delay| {
            format!("{} s", f64::from(delay) / 1000.0)
        });
        show_number(&self.rate, &RATES, now.repeat_rate, |rate| match rate {
            0 => "Never".into(),
            rate => format!("{rate} a second"),
        });
        self.speed.show((now.speed * 50.0 + 50.0).round() as u32);
        self.acceleration.show(now.acceleration);
        self.natural_scroll.show(now.natural_scroll);
        self.left_handed.show(now.left_handed);
        self.touchpad.set_visible(now.touchpad.is_some());
        if let Some(Touchpad {
            natural_scroll,
            tap,
            off_while_typing,
        }) = now.touchpad
        {
            self.touchpad_natural_scroll.show(natural_scroll);
            self.tap.show(tap);
            self.off_while_typing.show(off_while_typing);
        }
        *self.now.borrow_mut() = now;
        self.show_login();
        self.place.show_page();
    }

    fn show_layout(&self, now: &desktop::Keyboard) {
        let keyboards = self.keyboards.borrow();
        let set = regions::keyboard_set(now, &keyboards);
        let mut choices: Vec<(String, String)> = keyboards
            .iter()
            .map(|keyboard| (keyboard.id(), keyboard.name.clone()))
            .collect();
        if set.is_none() {
            choices.insert(0, (OTHER.into(), now.layout.clone()));
        }
        self.layout.set_choices(&choices);
        let id = set.map_or_else(|| OTHER.to_owned(), Keyboard::id);
        self.layout.choose(Some(&id));
        let switches = now.options.contains("grp:alt_shift_toggle") && now.layout.contains(',');
        self.layout_row.set_detail(if switches {
            "Alt + Shift switches to the US layout and back"
        } else {
            ""
        });
    }

    fn forget(&self) {
        if let Some(desktop) = self.desktop.borrow().clone() {
            let work = move || desktop.forget_input();
            glib::spawn_future_local(tried(self.toasts.clone(), work));
        }
    }

    fn change(self: &Rc<Self>, change: InputChange) {
        glib::spawn_future_local(self.ask(change));
    }

    /// Asks the daemon, and gives whether that worked; if not, what is true is shown again.
    fn ask(self: &Rc<Self>, change: InputChange) -> impl Future<Output = bool> + use<> {
        let this = self.clone();
        async move {
            let Some(desktop) = this.desktop.borrow().clone() else {
                return false;
            };
            let done = tried(this.toasts.clone(), move || desktop.set_input(&change)).await;
            if !done {
                let now = this.now.borrow().clone();
                this.show(now);
            }
            done
        }
    }
}

/// The choices of a number, with the one that is set among them.
fn show_number(select: &Select, choices: &[u32], now: u32, words: impl Fn(u32) -> String) {
    let mut choices = choices.to_vec();
    if !choices.contains(&now) {
        choices.push(now);
        choices.sort_unstable();
    }
    let choices: Vec<_> = choices.iter().map(|n| (n.to_string(), words(*n))).collect();
    select.set_choices(&choices);
    select.choose(Some(&now.to_string()));
}
