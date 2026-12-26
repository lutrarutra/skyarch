//! Talking with the agent, as the person sees it: `ai.skyarch.Voice1` of the daemon does the hearing.
//!
//! - The microphone in the bar ([`Indicator`]) tells whether the microphone is open (red, for as long
//!   as it is, with "say stop" beside it while that is all it is open for), could be (quiet), or can't
//!   be (struck through). Its menu says what is missing, gets the speech model, and turns voice off;
//!   and has answers spoken, once there is a voice. While something is said, a loudspeaker beside it
//!   ends that.
//! - For as long as the microphone is open, a pill at the bottom of every monitor says so as well
//!   ([`Sign`]), over whatever is fullscreen, where the bar isn't seen: a red dot, and waves that move with the
//!   person's voice ([`waves`]), or in words what it is open for besides a request. The daemon
//!   opens the microphone only while this shell is there to show it (`ShowsSign`). While skyarch speaks they move
//!   with its voice, and the dot has the accent's color.
//! - While a request is spoken, a sheet over the pill ([`Sheet`]) shows what is heard, as it is said;
//!   and what went wrong, a moment longer. Clicks go through it, as through the pills: it may lie over what
//!   somebody works with. Super+Escape drops what is said.
//! - While something is dictated the same sheet shows it, and the app it goes into. What couldn't be put there
//!   is shown to be copied ([`Kept`]).
//!
//! The sheet and the pills are over an approval if they meet it, and a yes doesn't count then: the sheet
//! stays away until none waits, and the pills go to the corner, as the microphone is never open unseen
//! (`cover`). For the window that asks for the password, and for the question about a picture of the
//! screen, both do so at once: neither may hide what is asked there ([`Sheet::hold`], [`Sign::hold`]).
//!
//! What was said is asked as if it was typed, in the chat that was in front when the person began to say
//! it (`Conversation::said`).

mod kept;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Align, Application, ApplicationWindow, Image, Label, Orientation, gdk, gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use serde_json::Value;
use skyarch_system::super_key;
use skyarch_system::talk_key::TalkKey;

use crate::conversation::pass_through;
use crate::cover::{self, Going, Look, Over};
use crate::{watch, waves};
pub use kept::Kept;

/// How wide the text in the sheet is at most, in layout pixels.
const WIDTH: i32 = 490;
/// The room under the pill, how high it is, and the room between it and the sheet, in layout pixels.
const UNDER: i32 = 28;
const PILL: i32 = 52;
const BETWEEN: i32 = 8;
/// How long the sheet shows what went wrong.
const PROBLEM_FOR: Duration = Duration::from_secs(5);
/// How long, when there is a text to read with it, or to copy down.
const TEXT_FOR: Duration = Duration::from_secs(20);
/// How long a pill stays after the one that takes its place was put up.
const BOTH_FOR: Duration = Duration::from_millis(250);
/// How many lines of what is heard show while it is said, and of what wasn't asked.
const LINES: i32 = 4;
const TEXT_LINES: i32 = 18;
const OPEN: &str = "lucide-mic-symbolic";
const SHUT: &str = "lucide-mic-off-symbolic";
const SPEAKS: &str = "lucide-volume-2-symbolic";
/// What an approval says that a pill lies over where there is no other room.
static STAYS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "The sign that the microphone is open lies over this, so a yes doesn't count. Shut the \
         microphone: {}+Escape, or turn Voice off with the microphone in the bar.",
        super_key::cap()
    )
});

/// What the daemon says of voice.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Voice {
    /// Whether the daemon runs, and knows of voice.
    pub there: bool,
    /// `off`, `unavailable`, `ready`, `listening`, `testing`, `recognising`, `awaiting-stop`.
    pub state: String,
    pub microphone_open: bool,
    /// Why nothing can be heard, as a code and in words; empty when it can.
    pub problem: (String, String),
    /// The number of the latest request that was begun to be spoken.
    pub utterance: u32,
    /// What is heard so far.
    pub transcript: String,
    /// The app that what is said now is typed into; empty when it isn't dictated.
    pub dictating: String,
    /// What people call the key to dictate with.
    pub dictation_key: String,
    pub on: bool,
    /// The speech model to get when there is none: its ID and size in bytes.
    pub model: Option<(String, u64)>,
    /// The download of it that runs.
    pub job: Option<u32>,
    pub speech: Speech,
}

/// What the daemon says of speaking.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Speech {
    /// Whether something is being said.
    pub speaking: bool,
    /// Whether any answers are spoken, and whether those to typed requests are, too.
    pub on: bool,
    pub always: bool,
    /// Why nothing can be said, or the latest answer wasn't; as a code and in words.
    pub problem: (String, String),
    /// The voice to get when there is none: its ID and size in bytes.
    pub voice: Option<(String, u64)>,
    /// The download of it that runs.
    pub job: Option<u32>,
    /// Whether there is a voice.
    pub has_voice: bool,
    /// What people call the key to talk with, which also ends what is said.
    pub key: String,
}

impl Speech {
    /// Reads the daemon's properties.
    pub fn read(speaking: bool, problem: (String, String), settings: &str, voices: &str) -> Speech {
        let settings: Value = serde_json::from_str(settings).unwrap_or_default();
        let voices: Value = serde_json::from_str(voices).unwrap_or_default();
        let (voice, job) = to_get(&voices);
        let listed = voices.as_array().map(Vec::as_slice).unwrap_or_default();
        Speech {
            speaking,
            on: settings["speak"].as_str().is_some_and(|s| s != "never"),
            always: settings["speak"] == "always",
            problem,
            voice,
            job,
            has_voice: listed.iter().any(|v| v["downloaded"] == true),
            key: TalkKey::parse(settings["talk_key"].as_str().unwrap_or_default())
                .unwrap_or_default()
                .words(),
        }
    }
}

/// Of the models or voices the daemon lists the one that is coming, else the one it recommends, which is
/// the first: its ID and size, and the download that runs.
fn to_get(list: &Value) -> (Option<(String, u64)>, Option<u32>) {
    let listed = list.as_array().map(Vec::as_slice).unwrap_or_default();
    let job = |m: &Value| m["job"].as_u64().and_then(|j| u32::try_from(j).ok());
    let one = listed.iter().find(|m| job(m).is_some()).or(listed.first());
    let named = one.and_then(|m| Some((m["id"].as_str()?.to_owned(), m["size"].as_u64()?)));
    (named, one.and_then(job))
}

impl Voice {
    /// Reads the daemon's properties.
    pub fn read(
        state: String,
        microphone_open: bool,
        problem: (String, String),
        (utterance, transcript, dictating): (u32, String, String),
        settings: &str,
        models: &str,
        speech: Speech,
    ) -> Voice {
        let settings: Value = serde_json::from_str(settings).unwrap_or_default();
        let models: Value = serde_json::from_str(models).unwrap_or_default();
        let (model, job) = to_get(&models);
        Voice {
            there: true,
            state,
            microphone_open,
            problem,
            utterance,
            transcript,
            dictating,
            dictation_key: TalkKey::parse(settings["dictation_key"].as_str().unwrap_or_default())
                .map(|key| key.words())
                .unwrap_or_default(),
            on: settings["on"].as_bool().unwrap_or(false),
            model,
            job,
            speech,
        }
    }
}

impl Voice {
    /// Whether the person says a request, not only what ends one.
    pub fn hears_a_request(&self) -> bool {
        matches!(self.state.as_str(), "listening" | "recognising")
    }

    /// What the person reads when the microphone was shut as nothing was drawn for too long, while this
    /// was the last known.
    pub fn stalled(&self) -> &'static str {
        if self.hears_a_request() {
            "The desktop stood still for a moment, so the microphone was shut. Say it again."
        } else {
            "The desktop stood still for a moment, so the microphone was shut for that long."
        }
    }
}

/// The sheet with what is heard.
pub struct Sheet {
    window: ApplicationWindow,
    /// What went wrong, or that nothing is heard yet.
    state: Label,
    words: Label,
    /// The timer that hides it, while one runs.
    hiding: Rc<RefCell<Option<glib::SourceId>>>,
    /// How long what went wrong is to be seen, if that is what it shows.
    long: Cell<Option<Duration>>,
    /// Whether there is something to show.
    wanted: Rc<Cell<bool>>,
    /// It lay over an approval, and stays away until none waits.
    aside: Cell<bool>,
    /// It stays away while something is asked that it may not hide ([`Sheet::hold`]).
    held: Cell<bool>,
    going: Going,
    /// What people call the key that what is said was begun with.
    key: RefCell<String>,
    /// Who is told whether it shows something.
    shown: Shown,
}

/// Told whether a surface shows something.
type Shown = Rc<RefCell<Option<Box<dyn Fn(bool)>>>>;

impl Sheet {
    /// The sheet, hidden.
    pub fn new(app: &Application) -> Sheet {
        let window = ApplicationWindow::new(app);
        window.add_css_class("conversation-host");
        window.add_css_class("hearing");
        window.set_title(Some("skyarch hears"));
        window.init_layer_shell();
        window.set_namespace(Some(skyarch_hypr::HEARING));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_anchor(Edge::Bottom, true);
        window.set_margin(Edge::Bottom, UNDER + PILL + BETWEEN);
        window.set_default_size(1, 1);
        window.set_can_target(false);
        window.connect_map(pass_through);

        // A live region: a screen reader reads what changes.
        let root: gtk::Box = glib::Object::builder()
            .property("orientation", Orientation::Vertical)
            .property("spacing", 4)
            .property("accessible-role", gtk::AccessibleRole::Status)
            .build();
        root.add_css_class("conversation");
        let label = |class: &str| {
            let label = Label::new(None);
            label.add_css_class(class);
            label.set_wrap(true);
            label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            label.set_justify(gtk::Justification::Center);
            root.append(&label);
            label
        };
        let state = label("state");
        let words = label("words");
        // The newest words stay in sight when it is long.
        words.set_ellipsize(gtk::pango::EllipsizeMode::Start);
        words.set_lines(LINES);
        window.set_child(Some(&root));

        let wanted = Rc::new(Cell::new(false));
        let going = Going::default();
        Sheet {
            window,
            state,
            words,
            hiding: Rc::default(),
            long: Cell::default(),
            wanted,
            aside: Cell::default(),
            held: Cell::default(),
            going,
            key: RefCell::default(),
            shown: Shown::default(),
        }
    }

    /// Has `shown` told whether there is something in the sheet, as that changes.
    pub fn connect_shown(&self, shown: impl Fn(bool) + 'static) {
        self.shown.replace(Some(Box::new(shown)));
    }

    fn tell_shown(&self, shows: bool) {
        if let Some(shown) = &*self.shown.borrow() {
            shown(shows);
        }
    }

    /// Who is told that the sheet goes, by itself or not.
    pub fn going(&self) -> &Going {
        &self.going
    }

    /// Goes away if it lies over some of an approval, and says whether it did. It stays away until
    /// [`Sheet::comes_back`]: the next word would put it there again. What is said goes on being heard,
    /// as the pills say.
    pub fn uncover(&self, look: Option<&Look>) -> bool {
        let Some(drawn) = self.window.child() else {
            return false;
        };
        cover::uncover(look, &self.window, &drawn, || {
            self.aside.set(true);
            self.stay();
            self.going.hide(&self.window);
        })
    }

    /// No approval waits any more: what there is to show is seen again, and what went wrong for as long
    /// as it would have been.
    pub fn comes_back(&self) {
        if self.aside.replace(false) {
            self.shows_again();
        }
    }

    /// Stays away while `held`, as the password is asked for or a picture of the screen, and shows again
    /// after that.
    pub fn hold(&self, held: bool) {
        if self.held.replace(held) == held {
            return;
        }
        if held {
            self.stay();
            self.going.hide(&self.window);
        } else {
            self.shows_again();
        }
    }

    fn is_away(&self) -> bool {
        self.aside.get() || self.held.get()
    }

    fn shows_again(&self) {
        if self.wanted.get() && !self.is_away() {
            self.window.present();
            self.time();
        }
    }

    /// Shows what is heard, while a request is; a test shows where it was started.
    pub fn show(&self, voice: &Voice) {
        if voice.hears_a_request() {
            self.key.replace(match voice.dictating.is_empty() {
                true => voice.speech.key.clone(),
                false => voice.dictation_key.clone(),
            });
        }
        let into = format!("Dictating into {}", voice.dictating);
        let dictates = !voice.dictating.is_empty();
        let state = match voice.state.as_str() {
            "listening" if voice.microphone_open && dictates => &into,
            "recognising" if dictates => &into,
            "listening" if voice.microphone_open => "Listening…",
            // It opens: nothing said now would be heard.
            "listening" => "One moment…",
            "recognising" => "Making it out…",
            _ => {
                // What went wrong stays its time.
                let waits = self.is_away() && self.long.get().is_some();
                if self.hiding.borrow().is_none() && !waits {
                    self.hide();
                }
                return;
            }
        };
        // While somebody speaks, the words say that they are heard; where they go is always said.
        let says = dictates || voice.transcript.is_empty();
        self.put(state, &voice.transcript, says, false);
    }

    /// Says why nothing came of it. `heard` is the text that isn't asked, if there is one.
    pub fn problem(&self, code: &str, words: &str, heard: &str) {
        let hint = match code {
            _ if !heard.is_empty() => heard,
            "no-model" => "Get one with the microphone in the bar.",
            "off" => "Turn it on with the microphone in the bar.",
            "nothing-heard" => &format!(
                "Hold {} while you speak, or tap it and speak.",
                self.key.borrow()
            ),
            _ => "",
        };
        // Which one it is, the settings say.
        let words = if code == "muted" {
            "Your microphone is muted"
        } else {
            words
        };
        self.put(words, hint, true, true);
        let (lines, long) = if heard.is_empty() {
            (LINES, PROBLEM_FOR)
        } else {
            (TEXT_LINES, TEXT_FOR)
        };
        self.words.set_lines(lines);
        self.long.set(Some(long));
        self.time();
    }

    /// Has what went wrong hide after its time, once it is seen.
    fn time(&self) {
        let Some(long) = self.long.get().filter(|_| !self.is_away()) else {
            return;
        };
        let window = self.window.downgrade();
        let (hiding, wanted) = (self.hiding.clone(), self.wanted.clone());
        let (going, shown) = (self.going.clone(), self.shown.clone());
        let source = glib::timeout_add_local_once(long, move || {
            // Gone once it has run: never removed again.
            hiding.borrow_mut().take();
            wanted.set(false);
            if let Some(window) = window.upgrade() {
                going.hide(&window);
            }
            if let Some(shown) = &*shown.borrow() {
                shown(false);
            }
        });
        *self.hiding.borrow_mut() = Some(source);
    }

    /// Hides it: what was said shows in its chat.
    pub fn hide(&self) {
        self.stay();
        self.long.set(None);
        self.wanted.set(false);
        self.going.hide(&self.window);
        self.tell_shown(false);
    }

    /// Shows `state`, if it is said beside the `words`, or above what is done about a problem.
    fn put(&self, state: &str, words: &str, says: bool, problem: bool) {
        self.tell_shown(true);
        self.stay();
        self.long.set(None);
        self.wanted.set(true);
        self.state.set_text(state);
        self.state.set_visible(says);
        self.words.set_text(words);
        self.words.set_visible(!words.is_empty());
        // As wide as the text: a window is as narrow as it can be, which with lines that break is one letter.
        for label in [&self.state, &self.words] {
            let (width, _) = label.create_pango_layout(Some(&label.text())).pixel_size();
            label.set_size_request((width + 2).min(WIDTH), -1);
        }
        self.words.set_lines(LINES);
        if problem {
            self.window.add_css_class("problem");
        } else {
            self.window.remove_css_class("problem");
        }
        if !self.is_away() {
            self.window.present();
        }
    }

    /// Takes the timer that would hide it away.
    fn stay(&self) {
        if let Some(source) = self.hiding.borrow_mut().take() {
            source.remove();
        }
    }
}

/// The pill that says that the microphone is open, on every monitor while it is.
pub struct Sign {
    app: Application,
    monitors: gio::ListModel,
    windows: RefCell<Vec<ApplicationWindow>>,
    /// Those that others took the place of, for the moment that they still show.
    leaving: Rc<RefCell<Vec<ApplicationWindow>>>,
    says: Cell<Says>,
    /// The microphone is muted, which is said until this timer has run.
    muted: Rc<RefCell<Option<glib::SourceId>>>,
    /// It lay over an approval, and is in the corner until none waits.
    aside: Cell<bool>,
    /// It is there while something is asked that it may not hide ([`Sign::hold`]).
    held: Cell<bool>,
    going: Going,
}

impl Sign {
    pub fn new(app: &Application, monitors: &gio::ListModel) -> Rc<Sign> {
        let sign = Rc::new(Sign {
            app: app.clone(),
            monitors: monitors.clone(),
            windows: RefCell::default(),
            leaving: Rc::default(),
            says: Cell::default(),
            muted: Rc::default(),
            aside: Cell::default(),
            held: Cell::default(),
            going: Going::default(),
        });
        let weak = Rc::downgrade(&sign);
        monitors.connect_items_changed(move |_, _, _, _| {
            if let Some(sign) = weak.upgrade() {
                sign.place();
            }
        });
        sign
    }

    pub fn show(&self, voice: &Voice) {
        let says = Says::of(voice);
        let muted = self.says.get().muted;
        if says == Says::default() && muted {
            // That stays its time.
            return;
        }
        if muted && let Some(source) = self.muted.borrow_mut().take() {
            source.remove();
        }
        self.says(says);
    }

    /// Somebody wants to speak, and the microphone is muted: the waves are grey for as long as the sheet says so.
    pub fn muted(self: &Rc<Self>) {
        if self.says.get().is_open {
            return;
        }
        self.says(Says {
            waves: true,
            muted: true,
            ..Says::default()
        });
        let sign = Rc::downgrade(self);
        let over = glib::timeout_add_local_once(PROBLEM_FOR, move || {
            if let Some(sign) = sign.upgrade() {
                sign.muted.borrow_mut().take();
                sign.says(Says::default());
            }
        });
        if let Some(before) = self.muted.borrow_mut().replace(over) {
            before.remove();
        }
    }

    fn says(&self, says: Says) {
        let before = self.says.replace(says);
        if before == says {
            return;
        }
        // The same waves go on when only the microphone opens or shuts: new ones would begin anew. Out of the way
        // the pill is there only for the open microphone.
        let same = before.waves == says.waves
            && (before.muted, before.words) == (says.muted, says.words)
            && (says.is_open || !self.is_aside());
        let windows = self.windows.borrow();
        if !same || !says.waves || windows.is_empty() {
            drop(windows);
            self.place();
            return;
        }
        for window in windows.iter() {
            window.set_title(Some(says.title()));
            if let Some(dot) = window.child().and_then(|row| row.first_child()) {
                dot.set_css_classes(&["dot", says.dot()]);
            }
        }
    }

    fn is_aside(&self) -> bool {
        self.aside.get() || self.held.get()
    }

    /// Who is told that one goes, or is put elsewhere.
    pub fn going(&self) -> &Going {
        &self.going
    }

    /// Something came up that may lie over it: it is put over that.
    pub fn raise(&self) {
        if self.says.get() != Says::default() {
            self.place();
        }
    }

    /// Goes to the corner if it lies over some of an approval, and says whether it did. It never goes
    /// altogether while the microphone is open: where the approval reaches into the corner as well, the
    /// yes has to wait until it is shut.
    pub fn uncover(&self, look: Option<&Look>) -> Over {
        let leaving = !self.leaving.borrow().is_empty();
        let covers = if leaving {
            look.is_none_or(|look| look.is_under_any(skyarch_hypr::SIGN))
        } else {
            self.windows.borrow().iter().any(|window| {
                let drawn = window.child();
                drawn.is_some_and(|drawn| cover::uncover(look, window, &drawn, || ()))
            })
        };
        if !covers {
            return Over::Nothing;
        }
        if (self.aside.replace(true) | self.held.get()) && self.says.get().is_open {
            // It may be the old one, which goes in a moment.
            return if leaving {
                Over::Cleared
            } else {
                Over::Stays(&STAYS)
            };
        }
        self.place();
        Over::Cleared
    }

    /// No approval waits any more: it is in the middle again.
    pub fn comes_back(&self) {
        if self.aside.replace(false) {
            self.place();
        }
    }

    /// Is in the corner while `held`, as the password is asked for or a picture of the screen, and over
    /// what has just come up for that.
    pub fn hold(&self, held: bool) {
        if self.held.replace(held) != held || held {
            self.raise();
        }
    }

    /// Puts it on the monitors there are, or takes it away.
    fn place(&self) {
        let before = self.windows.take();
        let says = self.says.get();
        let aside = self.is_aside();
        // Out of the way only the open microphone is shown: that skyarch speaks is heard.
        let shows = says != Says::default() && (says.is_open || !aside);
        if shows {
            let monitors = self.monitors.iter::<gdk::Monitor>().flatten();
            let windows = monitors.map(|monitor| pill(&self.app, &monitor, says, aside));
            self.windows.replace(windows.collect());
        }
        for window in before {
            self.leaving.borrow_mut().push(window.clone());
            let (going, leaving) = (self.going.clone(), self.leaving.clone());
            let close = move || {
                leaving.borrow_mut().retain(|other| *other != window);
                if let Some(drawn) = window.child() {
                    going.tell(&window, &drawn);
                }
                window.close();
            };
            if !shows {
                close();
            } else {
                // The new ones aren't on the screen yet: Hyprland has to give them a place, and they have to be
                // drawn. Both show for a moment, so that the sign isn't gone for one.
                glib::timeout_add_local_once(BOTH_FOR, close);
            }
        }
    }
}

/// What the pill shows; nothing by default, and then there is none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Says {
    /// Whether the microphone is open.
    is_open: bool,
    speaks: bool,
    muted: bool,
    /// Whether there are waves: of the person's voice, or skyarch's.
    waves: bool,
    /// What the microphone is open for, where the waves don't say it.
    words: &'static str,
}

impl Says {
    fn of(voice: &Voice) -> Says {
        let words = open_for(voice);
        // Also while it is made out what was said, for the sheet not to hang in the air.
        let request = voice.hears_a_request();
        // Who talks over skyarch sees that they are heard: it falls silent, if a moment later.
        let speaks = voice.speech.speaking && !request;
        Says {
            is_open: !words.is_empty(),
            speaks,
            muted: false,
            waves: speaks || request,
            words: if request { "" } else { words },
        }
    }

    fn title(self) -> &'static str {
        if self.is_open {
            "skyarch's microphone is open"
        } else if self.speaks {
            "skyarch speaks"
        } else {
            "skyarch's microphone"
        }
    }

    /// The class of the dot before the waves.
    fn dot(self) -> &'static str {
        if self.speaks {
            "speaks"
        } else if self.is_open {
            "open"
        } else {
            "shut"
        }
    }
}

/// What the microphone is open for, in a few words; empty while it is shut.
fn open_for(voice: &Voice) -> &'static str {
    if !voice.microphone_open {
        return "";
    }
    match voice.state.as_str() {
        "awaiting-stop" => "Listening for “stop”",
        "testing" => "Testing the microphone",
        // For a moment only, before it listens and after.
        _ if voice.speech.speaking => "Listening for “stop”",
        "listening" => "Listening",
        _ => "The microphone is open",
    }
}

/// The pill on one monitor: at the bottom, `aside` in its left corner, as the progress sheet is in the
/// right one.
fn pill(app: &Application, monitor: &gdk::Monitor, says: Says, aside: bool) -> ApplicationWindow {
    let window = ApplicationWindow::new(app);
    window.add_css_class("conversation-host");
    window.add_css_class("sign");
    window.set_title(Some(says.title()));
    window.init_layer_shell();
    window.set_namespace(Some(skyarch_hypr::SIGN));
    window.set_layer(Layer::Overlay);
    window.set_monitor(Some(monitor));
    window.set_keyboard_mode(KeyboardMode::None);
    window.set_anchor(Edge::Bottom, true);
    window.set_margin(Edge::Bottom, if aside { 12 } else { UNDER });
    window.set_anchor(Edge::Left, aside);
    window.set_margin(Edge::Left, if aside { 12 } else { 0 });
    window.set_default_size(1, 1);
    window.set_can_target(false);
    window.connect_map(pass_through);
    let row = gtk::Box::new(Orientation::Horizontal, 10);
    row.add_css_class("conversation");
    let dot = |class: &str| {
        let dot = gtk::Box::new(Orientation::Horizontal, 0);
        dot.add_css_class("dot");
        dot.add_css_class(class);
        dot.set_valign(Align::Center);
        dot
    };
    if says.waves {
        row.add_css_class("waving");
        row.append(&dot(says.dot()));
        row.append(&waves::waves(says.muted));
    }
    if !says.words.is_empty() {
        row.append(&dot("open"));
        row.append(&Label::new(Some(says.words)));
    }
    window.set_child(Some(&row));
    window.present();
    pass_through(&window);
    window
}

/// The microphone in a bar, and its menu.
pub struct Indicator {
    button: gtk::MenuButton,
    icon: Image,
    /// What the microphone is open for, when no key is held.
    hint: Label,
    status: Label,
    talk: gtk::Button,
    get: gtk::Button,
    bar: gtk::ProgressBar,
    on: gtk::Switch,
    /// Ends what is being said; there while something is.
    quiet: gtk::Button,
    speaks: gtk::Switch,
    speech: Label,
    get_voice: gtk::Button,
    voice_bar: gtk::ProgressBar,
    voice: RefCell<Voice>,
    /// A switch is being set to what the daemon says, not by the person.
    showing: Cell<bool>,
    /// Whether a pointer that rests on it is told what it is.
    hints: Cell<bool>,
}

impl Indicator {
    pub fn new() -> Rc<Indicator> {
        let icon = Image::from_icon_name(OPEN);
        let button = gtk::MenuButton::new();
        let face = gtk::Box::new(Orientation::Horizontal, 6);
        // In the middle of the button, which is wider than the icon alone.
        face.set_halign(Align::Center);
        face.append(&icon);
        let hint = Label::new(Some("say “stop”"));
        face.append(&hint);
        button.set_child(Some(&face));
        button.add_css_class("microphone");
        button.set_valign(Align::Center);
        button.set_visible(false);

        let content = gtk::Box::new(Orientation::Vertical, 8);
        content.add_css_class("voice-menu");
        let row = gtk::Box::new(Orientation::Horizontal, 12);
        let title = Label::new(Some("Voice"));
        title.add_css_class("title");
        title.set_xalign(0.0);
        title.set_hexpand(true);
        row.append(&title);
        let on = gtk::Switch::new();
        on.set_valign(Align::Center);
        on.update_property(&[gtk::accessible::Property::Label("Voice")]);
        row.append(&on);
        content.append(&row);
        let status = Label::new(None);
        status.add_css_class("muted");
        status.set_wrap(true);
        status.set_max_width_chars(34);
        status.set_xalign(0.0);
        content.append(&status);
        let talk = gtk::Button::with_label("Talk");
        content.append(&talk);
        let get = gtk::Button::new();
        get.add_css_class("primary");
        content.append(&get);
        let bar = gtk::ProgressBar::new();
        bar.update_property(&[gtk::accessible::Property::Label("Download")]);
        content.append(&bar);
        let row = gtk::Box::new(Orientation::Horizontal, 12);
        row.set_margin_top(8);
        let title = Label::new(Some("Speak answers"));
        title.add_css_class("title");
        title.set_xalign(0.0);
        title.set_hexpand(true);
        row.append(&title);
        let speaks = gtk::Switch::new();
        speaks.set_valign(Align::Center);
        speaks.update_property(&[gtk::accessible::Property::Label("Speak answers")]);
        row.append(&speaks);
        content.append(&row);
        let speech = Label::new(None);
        speech.add_css_class("muted");
        speech.set_wrap(true);
        speech.set_max_width_chars(34);
        speech.set_xalign(0.0);
        content.append(&speech);
        let get_voice = gtk::Button::new();
        get_voice.add_css_class("primary");
        content.append(&get_voice);
        let voice_bar = gtk::ProgressBar::new();
        voice_bar.update_property(&[gtk::accessible::Property::Label("Download")]);
        content.append(&voice_bar);
        let quiet = gtk::Button::from_icon_name(SPEAKS);
        quiet.add_css_class("speaking");
        quiet.set_valign(Align::Center);
        quiet.set_tooltip_text(Some("skyarch speaks: click for quiet"));
        quiet.update_property(&[gtk::accessible::Property::Label("Quiet")]);
        quiet.set_visible(false);
        quiet.connect_clicked(|_| watch::voice_call("Quiet", ()));
        let menu = gtk::Popover::new();
        menu.add_css_class("app-menu");
        menu.set_child(Some(&content));
        button.set_popover(Some(&menu));

        let indicator = Rc::new(Indicator {
            button,
            icon,
            hint,
            status,
            talk,
            get,
            bar,
            on,
            quiet,
            speaks,
            speech,
            get_voice,
            voice_bar,
            voice: RefCell::default(),
            showing: Cell::new(false),
            hints: Cell::new(true),
        });
        let weak = Rc::downgrade(&indicator);
        indicator.on.connect_state_set(move |_, on| {
            if weak.upgrade().is_some_and(|i| !i.showing.get()) {
                watch::voice_call("Set", ("on", if on { "true" } else { "false" }));
            }
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(&indicator);
        indicator.speaks.connect_state_set(move |_, on| {
            if weak.upgrade().is_some_and(|i| !i.showing.get()) {
                // Those to spoken requests: the settings have the rest.
                let wanted = if on { "spoken" } else { "never" };
                watch::voice_call("Set", ("speak", wanted));
            }
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(&indicator);
        indicator.talk.connect_clicked(move |_| {
            if let Some(indicator) = weak.upgrade() {
                indicator.button.popdown();
                let listening = indicator.voice.borrow().state == "listening";
                watch::voice_call(if listening { "Finish" } else { "Start" }, ());
            }
        });
        let weak = Rc::downgrade(&indicator);
        indicator.get.connect_clicked(move |_| {
            let Some(indicator) = weak.upgrade() else {
                return;
            };
            let voice = indicator.voice.borrow();
            get_or_stop(voice.job, voice.model.as_ref());
        });
        let weak = Rc::downgrade(&indicator);
        indicator.get_voice.connect_clicked(move |_| {
            if let Some(indicator) = weak.upgrade() {
                let voice = indicator.voice.borrow();
                get_or_stop(voice.speech.job, voice.speech.voice.as_ref());
            }
        });
        indicator.show(&Voice::default());
        indicator
    }

    pub fn widget(&self) -> &gtk::MenuButton {
        &self.button
    }

    /// The button that ends what is being said, beside the other.
    pub fn quiet(&self) -> &gtk::Button {
        &self.quiet
    }

    /// Whether a pointer that rests on the two is told what they are: not while something else shows there.
    pub fn set_hints(&self, hints: bool) {
        self.hints.set(hints);
        self.button.set_has_tooltip(hints);
        self.quiet.set_has_tooltip(hints);
    }

    /// Opens the menu away from the bar's edge.
    pub fn set_direction(&self, direction: gtk::ArrowType) {
        self.button.set_direction(direction);
    }

    pub fn show(&self, voice: &Voice) {
        self.button.set_visible(voice.there);
        for class in ["open", "cant"] {
            self.button.remove_css_class(class);
        }
        let can = voice.problem.0.is_empty();
        let awaits_stop = voice.microphone_open && voice.state == "awaiting-stop";
        let words = if voice.microphone_open {
            self.button.add_css_class("open");
            if awaits_stop {
                "The microphone is open: say “stop” to stop the agent"
            } else {
                "The microphone is open"
            }
        } else if can {
            &format!("Hold {} and speak, or tap it and speak", voice.speech.key)
        } else {
            self.button.add_css_class("cant");
            voice.problem.1.as_str()
        };
        self.hint.set_visible(awaits_stop);
        let shut = !can && !voice.microphone_open;
        self.icon
            .set_icon_name(Some(if shut { SHUT } else { OPEN }));
        self.button
            .update_property(&[gtk::accessible::Property::Label(&format!("Voice: {words}"))]);
        self.button.set_tooltip_text(Some(words));
        self.button.set_has_tooltip(self.hints.get());
        self.status.set_text(words);
        self.talk.set_visible(can);
        self.talk.set_label(if voice.state == "listening" {
            "Done"
        } else {
            "Talk"
        });
        let wanted = voice.problem.0 == "no-model" || voice.job.is_some();
        self.get.set_visible(wanted && voice.model.is_some());
        self.bar.set_visible(voice.job.is_some());
        if let Some((_, size)) = &voice.model {
            self.get.set_label(&if voice.job.is_some() {
                "Stop the download".to_owned()
            } else {
                format!("Get the speech model · {} MB", size / 1_000_000)
            });
        }
        if voice.job.is_none() {
            self.bar.set_fraction(0.0);
        }
        self.show_speech(&voice.speech);
        self.showing.set(true);
        self.on.set_active(voice.on);
        self.speaks.set_active(voice.speech.on);
        self.showing.set(false);
        *self.voice.borrow_mut() = voice.clone();
    }

    fn show_speech(&self, speech: &Speech) {
        self.quiet.set_visible(speech.speaking);
        let words = match speech.problem.0.as_str() {
            "" if speech.always => &format!("Every answer. Hold {} for quiet.", speech.key),
            "" => &format!("When you asked by voice. Hold {} for quiet.", speech.key),
            "off" if speech.has_voice => "skyarch can read answers out, on this computer.",
            "off" => "skyarch can read answers out, with a voice on this computer.",
            _ => speech.problem.1.as_str(),
        };
        self.speech.set_text(words);
        // A switch to on that nothing comes of is no use: first the voice.
        let wanted = !speech.has_voice || speech.job.is_some();
        self.get_voice
            .set_visible(wanted && speech.voice.is_some() && speech.problem.0 != "no-synthesis");
        if let Some((_, size)) = &speech.voice {
            self.get_voice.set_label(&if speech.job.is_some() {
                "Stop the download".to_owned()
            } else {
                format!("Get a voice · {} MB", size / 1_000_000)
            });
        }
        self.voice_bar.set_visible(speech.job.is_some());
        if speech.job.is_none() {
            self.voice_bar.set_fraction(0.0);
        }
    }

    /// How far the download `job` is, from 0 to 1.
    pub fn progress(&self, job: u32, done: f64) {
        let voice = self.voice.borrow();
        if voice.job == Some(job) {
            self.bar.set_fraction(done);
        } else if voice.speech.job == Some(job) {
            self.voice_bar.set_fraction(done);
        }
    }

    /// Says what went wrong with a download, until something changes.
    pub fn failed(&self, why: &str) {
        self.status.set_text(why);
    }
}

/// Stops the download that runs, or gets what there is to get.
fn get_or_stop(job: Option<u32>, wanted: Option<&(String, u64)>) {
    match (job, wanted) {
        (Some(job), _) => watch::voice_call("CancelDownload", (job,)),
        (None, Some((id, _))) => watch::voice_call("Download", (id.clone(),)),
        (None, None) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stall_asks_to_say_again_only_what_was_being_said() {
        let stalled = |state: &str| {
            let state = state.into();
            Voice {
                state,
                ..Voice::default()
            }
            .stalled()
            .contains("again")
        };
        assert!(stalled("listening") && stalled("recognising"));
        assert!(!stalled("awaiting-stop") && !stalled("testing") && !stalled(""));
    }

    #[test]
    fn the_pill_shows_waves_for_requests_and_answers_and_words_for_the_rest() {
        let says = |state: &str, open: bool, speaking: bool| {
            Says::of(&Voice {
                state: state.into(),
                microphone_open: open,
                speech: Speech {
                    speaking,
                    ..Speech::default()
                },
                ..Voice::default()
            })
        };
        assert_eq!(says("ready", false, false), Says::default());
        let hears = says("listening", true, false);
        assert!(hears.waves && hears.is_open && hears.words.is_empty());
        assert_eq!(hears.dot(), "open");
        let speaks = says("ready", false, true);
        assert!(speaks.waves && !speaks.is_open && speaks.words.is_empty());
        assert_eq!(speaks.dot(), "speaks");
        assert_eq!(says("listening", true, true), hears);
        // Both at once: the dot is skyarch's, and the words have the microphone's own.
        let both = says("awaiting-stop", true, true);
        assert!(both.waves && both.is_open && !both.words.is_empty());
        // Without waves there are words: the open microphone is never unseen.
        for state in ["awaiting-stop", "testing", "ready", "off", "unavailable"] {
            let says = says(state, true, false);
            assert!(!says.waves && !says.words.is_empty(), "{state}");
        }
    }

    #[test]
    fn an_open_microphone_always_says_so() {
        let voice = |state: &str, microphone_open| Voice {
            state: state.into(),
            microphone_open,
            ..Voice::default()
        };
        for state in ["listening", "testing", "awaiting-stop", "ready", "new"] {
            assert!(!open_for(&voice(state, true)).is_empty(), "{state}");
            assert!(open_for(&voice(state, false)).is_empty(), "{state}");
        }
    }

    #[test]
    fn the_model_to_get_is_the_one_that_comes_or_the_first() {
        let read = |models: &str| {
            Voice::read(
                "unavailable".into(),
                false,
                ("no-model".into(), "There is no speech model yet".into()),
                (0, String::new(), String::new()),
                r#"{"on":true,"microphone":null}"#,
                models,
                Speech::default(),
            )
        };
        let voice = read(
            r#"[{"id":"base","size":60592723,"job":null},{"id":"small","size":190970585,"job":null}]"#,
        );
        assert!(voice.on && voice.there);
        assert_eq!(voice.model, Some(("base".into(), 60_592_723)));
        assert_eq!(voice.job, None);
        let voice = read(
            r#"[{"id":"base","size":60592723,"job":null},{"id":"small","size":190970585,"job":3}]"#,
        );
        assert_eq!(
            (voice.model.unwrap().0.as_str(), voice.job),
            ("small", Some(3))
        );
        // An older daemon, or one that says something else.
        assert_eq!(read("").model, None);
    }

    #[test]
    fn a_voice_is_offered_until_there_is_one() {
        let read = |voices: &str| {
            let off = ("off".into(), "Answers aren't spoken".into());
            Speech::read(false, off, r#"{"speak":"never"}"#, voices)
        };
        let speech =
            read(r#"[{"id":"phonon-harper","size":103362657,"downloaded":false,"job":4}]"#);
        assert!(!speech.on && !speech.has_voice);
        assert_eq!(speech.voice, Some(("phonon-harper".into(), 103_362_657)));
        assert_eq!(speech.job, Some(4));
        assert!(read(r#"[{"id":"a","size":1,"downloaded":true,"job":null}]"#).has_voice);
        // An older daemon.
        assert_eq!(read("[]").voice, None);
        let on = Speech::read(true, Default::default(), r#"{"speak":"always"}"#, "[]");
        assert!(on.on && on.always && on.speaking);
    }
}
