//! Voice: whether the agent hears the person and speaks its answers, with which microphone, speech
//! model and voice. The daemon has all of it (`ai.skyarch.Voice1`), and says why something can't be
//! done.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Label, Orientation, gio, glib};
use skyarch_system::Error;
use skyarch_system::regions::{self, Language};
use skyarch_system::voice::{Device, Now, Problem, Told, Voice, Voice1, language_name};
use skyarch_ui::{self as ui, Row, Select, Toasts, Tone, Variant};

use crate::downloads::Downloads;
use crate::pieces::{Following, Place, Switch, away, follow, keep, tried};
use crate::talk_key::{TalkKeyRow, Which};

const ICON: &str = "lucide-mic-symbolic";
/// How long the speed rests before it's sent.
const SETTLE: Duration = Duration::from_millis(400);
/// For which requests something is done, as the daemon calls it.
const WHEN: [(&str, &str); 3] = [
    ("always", "Always"),
    ("spoken", "When I spoke"),
    ("never", "Never"),
];

/// The page. Keep it for as long as its [`root`](Self::root) is shown.
#[derive(Debug)]
pub struct VoicePage {
    place: Place,
    toasts: Toasts,
    voice: Arc<dyn Voice>,
    now: RefCell<Now>,
    /// This computer's names of languages, once they were read.
    known: RefCell<Vec<Language>>,

    hearing: Part,
    on: Switch,
    talk_key: Rc<TalkKeyRow>,
    dictation_key: Rc<TalkKeyRow>,
    microphone: Select,
    language: Select,
    stop: Select,
    test: Test,
    models: Rc<Downloads>,

    speaking: Part,
    speak: Select,
    interrupt: Switch,
    output: Select,
    speed: Speed,
    sample: gtk::Button,
    voices: Rc<Downloads>,

    following: RefCell<Vec<Following>>,
}

/// Hearing, or speaking: its settings, and why it can't be done.
#[derive(Debug)]
struct Part {
    why: gtk::Box,
    words: Label,
    /// Hidden where this computer or this skyarch can never do it.
    rest: gtk::Box,
    list: gtk::Box,
}

/// Trying the microphone: how loud it is, and what was heard.
#[derive(Debug)]
struct Test {
    start: gtk::Button,
    stop: gtk::Button,
    level: gtk::LevelBar,
    heard: Label,
    /// Whether this page began one that hasn't ended.
    mine: Cell<bool>,
    /// The number of the latest one.
    number: Cell<Option<u32>>,
    /// Whether it was stopped here, and the daemon doesn't know yet.
    unwanted: Cell<bool>,
}

#[derive(Debug)]
struct Speed {
    root: gtk::Box,
    scale: gtk::Scale,
    said: Label,
    /// While the page moves the slider, not the person.
    quiet: Cell<bool>,
    waiting: RefCell<Option<glib::SourceId>>,
}

impl VoicePage {
    pub fn new(toasts: &Toasts) -> Rc<VoicePage> {
        VoicePage::with(Arc::new(Voice1::default()), toasts)
    }

    /// One that shows another voice than the daemon's.
    pub fn with(voice: Arc<dyn Voice>, toasts: &Toasts) -> Rc<VoicePage> {
        let page = gtk::Box::new(Orientation::Vertical, 12);
        let this = Rc::new_cyclic(|this: &std::rc::Weak<VoicePage>| {
            let choice = |spoken: &str, setting: &'static str, searchable: bool| {
                let select = match searchable {
                    true => Select::searchable(spoken),
                    false => Select::new(spoken),
                };
                let asked = this.clone();
                select.connect_chosen(move |id| {
                    if let Some(this) = asked.upgrade() {
                        this.set(setting, id);
                    }
                });
                select
            };

            let hearing = Part::new(&page, "Listening");
            let asked = this.clone();
            let on = Switch::new(move |on| {
                if let Some(this) = asked.upgrade() {
                    this.set("on", if on { "true" } else { "false" });
                }
            });
            let talk = "What you say is turned into text on this computer.";
            hearing.add(
                Row::new("Talk to the agent", talk)
                    .with_icon(ICON)
                    .with(on.widget()),
            );
            let talk_key = TalkKeyRow::new(Which::Talk, &voice);
            hearing.list.append(talk_key.row().root());
            let dictation_key = TalkKeyRow::new(Which::Dictate, &voice);
            hearing.list.append(dictation_key.row().root());
            let microphone = choice("Microphone", "microphone", false);
            hearing.add(Row::new("Microphone", "").with(microphone.root()));
            let language = choice("Language you speak", "language", true);
            hearing.add(
                Row::new("Language you speak", "")
                    .with_icon("lucide-languages-symbolic")
                    .with(language.root()),
            );
            let stop = choice("Listen for “stop”", "stop", false);
            stop.set_choices(&WHEN);
            let about = "While the agent works, the microphone stays open for this word alone.";
            hearing.add(Row::new("Listen for “stop”", about).with(stop.root()));
            let test = Test::new();
            hearing.add(
                Row::new(
                    "Try it",
                    "Say a sentence and see what was heard. Nothing is asked with it.",
                )
                .with(&test.start)
                .with(&test.stop)
                .under(&test.level)
                .under(&test.heard),
            );
            hearing.rest.append(&ui::heading("Speech models"));
            let models = Downloads::new("model", &voice, toasts);
            hearing.rest.append(models.root());

            let speaking = Part::new(&page, "Speaking");
            let speak = choice("Speak the answers", "speak", false);
            speak.set_choices(&WHEN);
            speaking.add(
                Row::new("Speak the answers", "They are written either way. Answers can be personal, and others may hear them.")
                    .with_icon("lucide-volume-2-symbolic")
                    .with(speak.root()),
            );
            let asked = this.clone();
            let interrupt = Switch::new(move |on| {
                if let Some(this) = asked.upgrade() {
                    this.set("interrupt", if on { "true" } else { "false" });
                }
            });
            let about = "Any word ends the answer. The microphone is open meanwhile, and the agent may \
                         take its own voice for yours. The talk key always ends it.";
            speaking.add(Row::new("Let me interrupt it", about).with(interrupt.widget()));
            let output = choice("Loudspeaker", "output", false);
            speaking.add(Row::new("Loudspeaker", "").with(output.root()));
            let speed = Speed::new();
            speaking.add(Row::new("How fast", "").with(&speed.root));
            let sample = ui::button("Play", Variant::Outline);
            speaking.add(Row::new("Hear how it sounds", "").with(&sample));
            speaking.rest.append(&ui::heading("Voices"));
            let voices = Downloads::new("voice", &voice, toasts);
            speaking.rest.append(voices.root());

            VoicePage {
                place: Place::new(&page),
                toasts: toasts.clone(),
                voice,
                now: RefCell::default(),
                known: RefCell::default(),
                hearing,
                on,
                talk_key,
                dictation_key,
                microphone,
                language,
                stop,
                test,
                models,
                speaking,
                speak,
                interrupt,
                output,
                speed,
                sample,
                voices,
                following: RefCell::default(),
            }
        });
        this.connect();
        this.place.connect_again(&this, VoicePage::follow);
        this.follow();
        this
    }

    pub fn root(&self) -> &gtk::Widget {
        self.place.root()
    }

    fn connect(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        self.test.start.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.start_test();
            }
        });
        let this = Rc::downgrade(self);
        self.test.stop.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.stop_test();
            }
        });
        // The microphone is never open for a page nobody sees.
        let this = Rc::downgrade(self);
        self.place.root().connect_unmap(move |_| {
            if let Some(this) = this.upgrade() {
                this.stop_test();
            }
        });
        let this = Rc::downgrade(self);
        self.sample.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                let (voice, speed) = (this.voice.clone(), this.speed.scale.value());
                // In the voice that is chosen.
                let work = move || voice.sample("", speed);
                glib::spawn_future_local(tried(this.toasts.clone(), work));
            }
        });
        let this = Rc::downgrade(self);
        self.speed.scale.connect_value_changed(move |scale| {
            if let Some(this) = this.upgrade() {
                this.speed.say(scale.value());
                if !this.speed.quiet.get() {
                    this.send_speed();
                }
            }
        });
    }

    fn follow(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        let names = keep(async move {
            let known = away(regions::languages).await.unwrap_or_default();
            if let Some(this) = this.upgrade() {
                *this.known.borrow_mut() = known;
                this.show_languages();
            }
        });
        let (this, voice) = (Rc::downgrade(self), self.voice.clone());
        let opened = keep(async move {
            let told = away(move || voice.follow()).await;
            let Some(this) = this.upgrade() else { return };
            match told {
                Some(Ok(told)) => {
                    let news = follow(&this, told, VoicePage::told);
                    this.following.borrow_mut().push(news);
                }
                Some(Err(error)) => this.show_error(&error),
                None => {}
            }
        });
        *self.following.borrow_mut() = vec![names, opened];
    }

    fn told(self: &Rc<Self>, told: Told) {
        match told {
            Told::Now(Ok(now)) => {
                *self.now.borrow_mut() = *now;
                self.show();
            }
            Told::Now(Err(error)) => self.show_error(&error),
            Told::Progress { .. } | Told::Done { .. } => {
                self.models.told(&told);
                self.voices.told(&told);
            }
            Told::Level(level) => {
                if self.test.mine.get() && self.now.borrow().microphone_open {
                    self.test.level.set_value(level.clamp(0.0, 1.0));
                }
            }
            Told::Tested { number, ok, text } => {
                if self.test.number.get() == Some(number) {
                    self.test.unwanted.set(false);
                }
                // It may come before the number does.
                if self.test.mine.get() || self.test.number.get() == Some(number) {
                    self.test.end(&match ok {
                        true => format!("Heard: “{text}”"),
                        false => text,
                    });
                    self.show_test();
                }
            }
        }
    }

    fn show_error(&self, error: &Error) {
        self.test.end("");
        self.place.show_error(ICON, error);
    }

    /// Shows how things are.
    fn show(self: &Rc<Self>) {
        let now = self.now.borrow().clone();
        // The switch says that it's off.
        let off = now.hearing.code == "off";
        self.hearing.show(&now.hearing, !off);
        self.on.show(now.settings.on);
        self.talk_key.show(&now.settings.talk_key);
        self.dictation_key.show(&now.settings.dictation_key);
        show_devices(&self.microphone, &now.microphones);
        self.show_languages();
        self.stop.choose(Some(&now.settings.stop));
        self.models.show(&now.models);
        self.show_test();

        // So does the choice of when to speak.
        self.speaking
            .show(&now.speaking, now.speaking.code != "off");
        self.speak.choose(Some(&now.settings.speak));
        self.interrupt.show(now.settings.interrupt);
        // It is for the requests that "stop" is listened for.
        let listens = now.settings.stop != "never";
        self.interrupt.widget().set_sensitive(listens);
        show_devices(&self.output, &now.outputs);
        self.speed.show(now.settings.speed);
        self.sample.set_sensitive(now.can_sample());
        self.voices.show(&now.voices);
        self.place.show_page();
    }

    fn show_languages(&self) {
        let (now, known) = (self.now.borrow(), self.known.borrow());
        let settings = &now.settings;
        let mut choices = now.languages(&known);
        let system = match (&settings.language, settings.language_used.as_str()) {
            (None, used) if !used.is_empty() => {
                format!("The system's ({})", language_name(used, &known))
            }
            _ => "The system's".into(),
        };
        choices.insert(0, (String::new(), system));
        self.language.set_choices(&choices);
        let chosen = settings.language.as_deref().unwrap_or_default();
        self.language.choose(Some(chosen));
    }

    fn show_test(&self) {
        let now = self.now.borrow();
        let testing = self.test.mine.get();
        self.test.start.set_visible(!testing);
        self.test.start.set_sensitive(now.state == "ready");
        self.test.stop.set_visible(testing);
        self.test.level.set_visible(testing);
        if testing && now.microphone_open {
            self.test.say("Listening…");
        } else {
            self.test.level.set_value(0.0);
        }
    }

    fn start_test(self: &Rc<Self>) {
        self.test.mine.set(true);
        self.test.unwanted.set(false);
        self.test.number.set(None);
        self.test.say("Opening the microphone…");
        self.show_test();
        let (this, voice) = (self.clone(), self.voice.clone());
        glib::spawn_future_local(async move {
            match away(move || voice.test()).await {
                Some(Ok(number)) => {
                    this.test.number.set(Some(number));
                    this.end_unwanted();
                }
                Some(Err(error)) => {
                    this.test.unwanted.set(false);
                    this.test.end(&error.to_string());
                }
                None => this.test.end(""),
            }
            this.show_test();
        });
    }

    fn stop_test(self: &Rc<Self>) {
        if !self.test.mine.get() {
            return;
        }
        self.test.end("");
        self.test.unwanted.set(true);
        self.show_test();
        self.end_unwanted();
    }

    /// Closes the microphone of a test that was stopped, once its number is known.
    fn end_unwanted(&self) {
        let Some(number) = self.test.number.get() else {
            return;
        };
        if !self.test.unwanted.replace(false) {
            return;
        }
        let (voice, toasts) = (self.voice.clone(), self.toasts.clone());
        // Also when the window is being closed.
        let held = gio::Application::default().map(|app| app.hold());
        glib::spawn_future_local(async move {
            tried(toasts, move || voice.end_test(number)).await;
            drop(held);
        });
    }

    /// Asks for a setting; the page shows again what is true if it couldn't be.
    fn set(self: &Rc<Self>, setting: &'static str, value: &str) {
        let (this, voice, value) = (self.clone(), self.voice.clone(), value.to_owned());
        glib::spawn_future_local(async move {
            if !tried(this.toasts.clone(), move || voice.set(setting, &value)).await {
                this.show();
            }
        });
    }

    /// Sends the speed once the slider rests, not at each step on the way.
    fn send_speed(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        let source = glib::timeout_add_local_once(SETTLE, move || {
            if let Some(this) = this.upgrade() {
                this.speed.waiting.take();
                this.set("speed", &format!("{:.1}", this.speed.scale.value()));
            }
        });
        if let Some(before) = self.speed.waiting.replace(Some(source)) {
            before.remove();
        }
    }
}

/// The system's own, or one of `devices`.
fn show_devices(select: &Select, devices: &[Device]) {
    let system = match devices.iter().find(|device| device.default) {
        Some(device) => format!("The system's ({})", device.name),
        None => "The system's".into(),
    };
    let mut choices = vec![(String::new(), system)];
    choices.extend(devices.iter().map(|device| {
        let muted = if device.muted { " (muted)" } else { "" };
        (device.id.clone(), format!("{}{muted}", device.name))
    }));
    select.set_choices(&choices);
    let chosen = devices.iter().find(|device| device.chosen);
    select.choose(Some(chosen.map_or("", |device| &device.id)));
}

impl Part {
    fn new(page: &gtk::Box, name: &str) -> Part {
        page.append(&ui::heading(name));
        let why = gtk::Box::new(Orientation::Vertical, 0);
        let (notice, words) = ui::notice_with_words(Tone::Plain);
        why.append(&notice);
        why.set_visible(false);
        page.append(&why);
        let rest = gtk::Box::new(Orientation::Vertical, 12);
        let list = ui::list();
        rest.append(&list);
        page.append(&rest);
        Part {
            why,
            words,
            rest,
            list,
        }
    }

    fn add(&self, row: Row) {
        self.list.append(row.root());
    }

    fn show(&self, problem: &Problem, say: bool) {
        self.words.set_text(&problem.words);
        self.why.set_visible(say && !problem.is_none());
        self.rest.set_visible(!problem.is_for_good());
    }
}

impl Test {
    fn new() -> Test {
        let start = ui::button("Try it", Variant::Outline);
        let stop = ui::button("Stop", Variant::Outline);
        let level = ui::meter("How loud it is");
        let heard = ui::muted("");
        heard.set_wrap(true);
        heard.set_xalign(0.0);
        for hidden in [stop.upcast_ref::<gtk::Widget>(), level.upcast_ref()] {
            hidden.set_visible(false);
        }
        heard.set_visible(false);
        Test {
            start,
            stop,
            level,
            heard,
            mine: Cell::default(),
            number: Cell::default(),
            unwanted: Cell::default(),
        }
    }

    fn say(&self, words: &str) {
        self.heard.set_text(words);
        self.heard.set_visible(!words.is_empty());
    }

    fn end(&self, words: &str) {
        self.mine.set(false);
        self.say(words);
    }
}

impl Speed {
    fn new() -> Speed {
        let scale = ui::slider("How fast", (0.5, 2.0), 0.1);
        let said = ui::muted("");
        said.set_width_chars(5);
        said.set_xalign(1.0);
        let root = gtk::Box::new(Orientation::Horizontal, 10);
        root.append(&scale);
        root.append(&said);
        Speed {
            root,
            scale,
            said,
            quiet: Cell::default(),
            waiting: RefCell::default(),
        }
    }

    /// Shows what the daemon has, unless the person's own is still to be sent.
    fn show(&self, speed: f64) {
        if self.waiting.borrow().is_none() {
            self.quiet.set(true);
            self.scale.set_value(speed);
            self.quiet.set(false);
            self.say(speed);
        }
    }

    fn say(&self, speed: f64) {
        self.said.set_text(&format!("{speed:.1} ×"));
    }
}
