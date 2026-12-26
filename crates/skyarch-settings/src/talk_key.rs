//! Choosing the key to talk with, or the one to dictate with: a click on it, then the key or the mouse button that is wanted. The daemon
//! says whether it is free; what can't be it at all is refused here already, with the reason.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gtk::glib;
use gtk::prelude::*;
use skyarch_system::talk_key::{DEFAULT, DICTATION, TalkKey};
use skyarch_system::voice::Voice;
use skyarch_ui::{self as ui, Row, Variant};

use crate::pieces::away;
use crate::press::{For, Press};

/// Which of the two keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    Talk,
    Dictate,
}

impl Which {
    fn title(self) -> &'static str {
        match self {
            Which::Talk => "Talk key",
            Which::Dictate => "Dictation key",
        }
    }

    fn about(self) -> &'static str {
        match self {
            Which::Talk => "Hold it while you speak, or tap it and speak until you pause.",
            Which::Dictate => {
                "Types what you say into the app in front. Hold it or tap it, as the talk key."
            }
        }
    }

    /// What the daemon calls it.
    fn setting(self) -> &'static str {
        match self {
            Which::Talk => "talk_key",
            Which::Dictate => "dictation_key",
        }
    }

    fn default(self) -> &'static str {
        match self {
            Which::Talk => DEFAULT,
            Which::Dictate => DICTATION,
        }
    }
}

const WAITS: &str =
    "Press the key, the combination or the mouse button you want. Escape leaves it as it is.";
/// How long a key is waited for: shortcuts don't work meanwhile, and Hyprland gives the old key back a little later.
const PATIENCE: Duration = Duration::from_secs(15);

/// The row, with the key as a button.
#[derive(Debug)]
pub struct TalkKeyRow {
    which: Which,
    row: Row,
    key: gtk::Button,
    default: gtk::Button,
    voice: Arc<dyn Voice>,
    /// None where there is none until one is chosen.
    now: RefCell<Option<TalkKey>>,
    /// While it waits for one.
    waits: RefCell<Option<Waits>>,
    /// A key is on its way to the daemon.
    asks: Cell<bool>,
}

/// What listens for a key, on the whole window.
#[derive(Debug)]
struct Waits {
    window: gtk::Window,
    _press: Press,
    focus: Option<glib::SignalHandlerId>,
    patience: Option<glib::SourceId>,
}

impl TalkKeyRow {
    pub fn new(which: Which, voice: &Arc<dyn Voice>) -> Rc<TalkKeyRow> {
        let key = ui::button("", Variant::Outline);
        let default = ui::button("Reset", Variant::Ghost);
        default.set_visible(false);
        let usual = TalkKey::parse(which.default()).unwrap_or_default();
        let again = |key: String| format!("Use {key} again");
        default.set_tooltip_text(Some(&again(usual.words())));
        default.update_property(&[gtk::accessible::Property::Label(&again(usual.spoken()))]);
        let row = Row::new(which.title(), which.about())
            .with_icon("lucide-keyboard-symbolic")
            .with(&default)
            .with(&key);
        let this = Rc::new(TalkKeyRow {
            which,
            row,
            key,
            default,
            voice: voice.clone(),
            now: RefCell::default(),
            waits: RefCell::default(),
            asks: Cell::default(),
        });
        let asked = Rc::downgrade(&this);
        this.key.connect_clicked(move |_| {
            if let Some(this) = asked.upgrade() {
                this.wait();
            }
        });
        let asked = Rc::downgrade(&this);
        this.default.connect_clicked(move |_| {
            if let Some(this) = asked.upgrade() {
                this.ask(String::new());
            }
        });
        // Nothing is waited for on a page that nobody sees.
        let asked = Rc::downgrade(&this);
        this.row.root().connect_unmap(move |_| {
            if let Some(this) = asked.upgrade() {
                this.end();
            }
        });
        this.show(which.default());
        this
    }

    pub fn row(&self) -> &Row {
        &self.row
    }

    /// Shows the one that the daemon has; none for one that isn't understood.
    pub fn show(&self, key: &str) {
        let key = TalkKey::parse(key).ok();
        let other = |key: &TalkKey| key.to_string() != self.which.default();
        self.default.set_visible(key.as_ref().is_some_and(other));
        *self.now.borrow_mut() = key;
        self.show_key();
    }

    fn show_key(&self) {
        let waits = self.waits.borrow().is_some();
        let now = self.now.borrow();
        let words = now.as_ref().map_or("Choose a key".into(), TalkKey::words);
        self.key
            .set_label(if waits { "Press a key…" } else { &words });
        let words = now.as_ref().map_or(words, TalkKey::spoken);
        let spoken = format!("{}: {words}. Choose another one", self.which.title());
        self.key
            .update_property(&[gtk::accessible::Property::Label(&spoken)]);
    }

    fn wait(self: &Rc<Self>) {
        if self.waits.borrow().is_some() || self.asks.get() {
            return;
        }
        let root = self.key.root().and_downcast::<gtk::Window>();
        let Some(window) = root else { return };
        let this = Rc::downgrade(self);
        let press = Press::listen(&window, For::Talking, move |pressed| {
            if let Some(this) = this.upgrade() {
                this.chosen(pressed.talk_key());
            }
        });
        let this = Rc::downgrade(self);
        let focus = window.connect_is_active_notify(move |window| {
            if let Some(this) = this.upgrade()
                && !window.is_active()
            {
                this.end();
            }
        });
        let this = Rc::downgrade(self);
        let patience = glib::timeout_add_local_once(PATIENCE, move || {
            if let Some(this) = this.upgrade() {
                if let Some(waits) = this.waits.borrow_mut().as_mut() {
                    waits.patience = None;
                }
                this.end();
            }
        });
        *self.waits.borrow_mut() = Some(Waits {
            window,
            _press: press,
            focus: Some(focus),
            patience: Some(patience),
        });
        self.row.set_detail(WAITS);
        self.show_key();
    }

    /// Goes on waiting if it can't be that one.
    fn chosen(self: &Rc<Self>, key: String) {
        if key == "Escape" {
            return self.end();
        }
        match TalkKey::parse(&key) {
            Ok(_) => {
                self.end();
                self.ask(key);
            }
            Err(why) => self
                .row
                .set_detail(&format!("{why} Press another one, or Escape.")),
        }
    }

    fn ask(self: &Rc<Self>, key: String) {
        if self.asks.replace(true) {
            return;
        }
        let (this, voice) = (self.clone(), self.voice.clone());
        let setting = self.which.setting();
        glib::spawn_future_local(async move {
            let done = away(move || voice.set(setting, &key)).await;
            this.asks.set(false);
            // The daemon tells of the new one by itself.
            if let Some(Err(error)) = done {
                this.row.set_detail(&error.to_string());
            }
        });
    }

    fn end(&self) {
        let Some(mut waits) = self.waits.borrow_mut().take() else {
            return;
        };
        if let Some(focus) = waits.focus.take() {
            waits.window.disconnect(focus);
        }
        if let Some(patience) = waits.patience.take() {
            patience.remove();
        }
        self.row.set_detail(self.which.about());
        self.show_key();
    }
}
