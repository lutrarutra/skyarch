//! The pages *Speech* and *Voice* of the setup: which microphone and speech model hear the person,
//! and whether answers are spoken, in which voice. Both show `ai.skyarch.Voice1` as it is
//! (`skyarch_system::voice`), and why something can't be done in the daemon's own words.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Label, Orientation, glib};
use skyarch_settings::downloads::Downloads;
use skyarch_system::Error;
use skyarch_system::talk_key::{DEFAULT, TalkKey};
use skyarch_system::voice::{Device, Now, Standing, Told, Voice};
use skyarch_ui::{self as ui, Field, RadioCards, Select, Toasts, Tone, Variant};

use super::frame::{keys, page};
use crate::later::{Say, later};

/// What the pages say until the daemon has said something.
const WAITING: &str = "Waiting for the system agent to start…";
/// How long the speed slider rests before its step is sent.
const SETTLE: Duration = Duration::from_millis(400);

/// Asks something of the service away from the main loop, and says what went wrong.
fn ask(
    voice: &Arc<dyn Voice>,
    say: &Say,
    what: impl FnOnce(&dyn Voice) -> Result<(), Error> + Send + 'static,
) {
    let (voice, say) = (voice.clone(), say.clone());
    later(
        move || what(voice.as_ref()).map_err(|e| e.to_string()),
        move |done| {
            if let Err(e) = done {
                say(&e, true);
            }
        },
    );
}

/// The microphones or the loudspeakers.
struct Devices {
    field: Field,
    select: Select,
}

impl Devices {
    /// `setting` is the one that chooses.
    fn new(name: &str, setting: &'static str, voice: &Arc<dyn Voice>, say: &Say) -> Devices {
        let select = Select::new(name);
        let field = Field::new(name, select.root());
        let (voice, say) = (voice.clone(), say.clone());
        select.connect_chosen(move |id| {
            let id = id.to_owned();
            ask(&voice, &say, move |voice| voice.set(setting, &id));
        });
        Devices { field, select }
    }

    fn show(&self, devices: &[Device]) {
        let choices: Vec<(&str, String)> = devices
            .iter()
            .map(|device| {
                let muted = if device.muted { " (muted)" } else { "" };
                (device.id.as_str(), format!("{}{muted}", device.name))
            })
            .collect();
        self.select.set_choices(&choices);
        let used = devices.iter().find(|device| device.used);
        self.select.choose(used.map(|device| device.id.as_str()));
        self.field.root().set_visible(!devices.is_empty());
    }
}

/// Whether an error says something of the voice. While the daemon doesn't run, as in the lesson,
/// what is shown stays.
fn is_told(error: &Error) -> bool {
    !matches!(error, Error::Missing(_))
}

/// Why something can't be done; hidden when it can.
struct Why {
    root: gtk::Box,
    words: Label,
}

impl Why {
    fn new() -> Why {
        let (root, words) = ui::notice_with_words(Tone::Plain);
        root.set_visible(false);
        Why { root, words }
    }

    fn show(&self, why: &str) {
        self.words.set_text(why);
        self.root.set_visible(!why.is_empty());
    }
}

/// The caps of the key to talk with, as the daemon writes it.
fn caps_of(key: &str) -> gtk::Box {
    let words = TalkKey::parse(key).unwrap_or_default().words();
    keys(&words.split(" + ").collect::<Vec<_>>())
}

/// The page *Speech*.
pub struct Speech {
    root: gtk::Box,
    voice: Arc<dyn Voice>,
    say: Say,
    why: Why,
    /// The key to talk with, which may be another one by now.
    talk_key: gtk::Box,
    /// All there is to set, hidden where nothing can hear.
    rest: gtk::Box,
    microphones: Devices,
    models: Rc<Downloads>,
    test: gtk::Button,
    level: gtk::LevelBar,
    heard: Label,
    testing: Cell<bool>,
    /// The number of the test, once it is known.
    number: Cell<Option<u32>>,
    /// The page was left during the test.
    left: Cell<bool>,
}

impl Speech {
    pub fn new(voice: &Arc<dyn Voice>, say: &Say, toasts: &Toasts) -> Rc<Speech> {
        let root = page(
            "Talk to skyarch",
            "Hold these keys while you speak, or tap them and speak until you're done. What you \
             say is turned into text on this computer.",
        );
        let talk_key = gtk::Box::new(Orientation::Vertical, 0);
        talk_key.append(&caps_of(DEFAULT));
        root.append(&talk_key);
        let why = Why::new();
        why.show(WAITING);
        root.append(&why.root);
        let rest = gtk::Box::new(Orientation::Vertical, 12);
        rest.set_visible(false);
        root.append(&rest);

        rest.append(&ui::heading("Speech model"));
        let models = Downloads::new("model", voice, toasts);
        rest.append(models.root());

        rest.append(&ui::heading("Microphone"));
        let card = ui::card();
        let microphones = Devices::new("Listen with", "microphone", voice, say);
        card.append(microphones.field.root());
        let test = ui::button_with_icon("lucide-mic-symbolic", "Try it", Variant::Outline);
        let level = ui::meter("How loud it is");
        level.set_sensitive(false);
        let line = gtk::Box::new(Orientation::Horizontal, 12);
        line.append(&test);
        line.append(&level);
        card.append(&line);
        let heard = ui::muted("Say a sentence and see what was heard. Nothing is asked with it.");
        card.append(&heard);
        rest.append(&card);

        let speech = Rc::new(Speech {
            root,
            voice: voice.clone(),
            say: say.clone(),
            why,
            talk_key,
            rest,
            microphones,
            models,
            test,
            level,
            heard,
            testing: Cell::default(),
            number: Cell::default(),
            left: Cell::default(),
        });
        let this = Rc::downgrade(&speech);
        speech.test.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.start_test();
            }
        });
        // The microphone isn't left open behind another page.
        let this = Rc::downgrade(&speech);
        speech.root.connect_unmap(move |_| {
            if let Some(this) = this.upgrade()
                && this.testing.get()
            {
                this.end_test("");
                this.left.set(true);
                // Else it is ended once it has begun.
                if let Some(number) = this.number.get() {
                    ask(&this.voice, &this.say, move |voice| voice.end_test(number));
                }
            }
        });
        speech
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// Shows how things are.
    fn show(&self, now: &Now) {
        self.why.show(&now.hearing.words);
        self.rest
            .set_visible(now.hearing_stands() != Standing::Unable);
        ui::clear(&self.talk_key);
        self.talk_key.append(&caps_of(&now.settings.talk_key));
        self.microphones.show(&now.microphones);
        self.models.show(&now.models);
        self.test
            .set_sensitive(now.hearing.is_none() && !self.testing.get());
        if self.testing.get() {
            let open = now.state == "testing" && now.microphone_open;
            self.level.set_sensitive(open);
            if open {
                self.heard.set_text("Listening… say a sentence.");
            }
        }
    }

    /// Nothing can hear.
    fn show_error(&self, error: &Error) {
        if self.testing.get() {
            self.end_test(&error.to_string());
        }
        if is_told(error) {
            self.why.show(&error.to_string());
            self.rest.set_visible(false);
        }
    }

    pub fn told(&self, told: &Told) {
        self.models.told(told);
        match told {
            Told::Now(Ok(now)) => self.show(now),
            Told::Now(Err(error)) => self.show_error(error),
            _ if !self.testing.get() => {}
            Told::Level(level) => self.level.set_value(level.clamp(0.0, 1.0)),
            Told::Tested { ok: true, text, .. } => self.end_test(&format!("Heard: “{text}”")),
            Told::Tested { text, .. } => self.end_test(text),
            _ => {}
        }
    }

    fn start_test(self: &Rc<Self>) {
        self.testing.set(true);
        self.left.set(false);
        self.number.set(None);
        self.test.set_sensitive(false);
        self.heard.set_text("Opening the microphone…");
        let (voice, this) = (self.voice.clone(), Rc::downgrade(self));
        let asked = voice.clone();
        later(
            move || asked.test().map_err(|e| e.to_string()),
            move |started| match (started, this.upgrade()) {
                (Err(e), Some(this)) if !this.left.get() => this.end_test(&e),
                // Left before the test had begun.
                (Ok(number), this) if this.as_ref().is_none_or(|this| this.left.get()) => later(
                    move || voice.end_test(number).map_err(|e| e.to_string()),
                    |ended| {
                        if let Err(e) = ended {
                            eprintln!("skyarch-shell: ending the test of the microphone: {e}");
                        }
                    },
                ),
                (Ok(number), Some(this)) => this.number.set(Some(number)),
                _ => {}
            },
        );
    }

    fn end_test(&self, words: &str) {
        self.testing.set(false);
        self.test.set_sensitive(true);
        self.level.set_value(0.0);
        self.level.set_sensitive(false);
        self.heard.set_text(words);
    }
}

/// The page *Voice*.
pub struct Spoken {
    root: gtk::Box,
    voice: Arc<dyn Voice>,
    say: Say,
    why: Why,
    rest: gtk::Box,
    when: RadioCards,
    voices: Rc<Downloads>,
    sample: gtk::Button,
    outputs: Devices,
    speed: gtk::Scale,
    /// While the program moves the slider, not the person.
    quiet: Cell<bool>,
    /// The step of the slider that is still to be sent.
    waiting: RefCell<Option<glib::SourceId>>,
}

impl Spoken {
    pub fn new(voice: &Arc<dyn Voice>, say: &Say, toasts: &Toasts) -> Rc<Spoken> {
        let root = page(
            "Spoken answers",
            "skyarch can say its answers aloud. They are written in the conversation either way.",
        );
        let why = Why::new();
        why.show(WAITING);
        root.append(&why.root);
        let rest = gtk::Box::new(Orientation::Vertical, 12);
        rest.set_visible(false);
        root.append(&rest);
        let when = RadioCards::new("When to speak", Orientation::Vertical);
        for (id, name, detail, icon) in [
            (
                "spoken",
                "When I spoke",
                "What you asked aloud is answered aloud.",
                "lucide-mic-symbolic",
            ),
            (
                "always",
                "Always",
                "What you typed is answered aloud too.",
                "lucide-volume-2-symbolic",
            ),
            (
                "never",
                "Never",
                "Answers are only written.",
                "lucide-volume-x-symbolic",
            ),
        ] {
            when.add(id, name, detail, icon);
        }
        rest.append(when.root());
        rest.append(&ui::heading("Voice"));
        let voices = Downloads::new("voice", voice, toasts);
        rest.append(voices.root());
        let card = ui::card();
        let outputs = Devices::new("Loudspeaker", "output", voice, say);
        card.append(outputs.field.root());
        let speed = ui::slider("How fast", (0.5, 2.0), 0.1);
        card.append(Field::new("How fast", &speed).root());
        let sample = ui::button_with_icon("lucide-volume-2-symbolic", "Hear it", Variant::Outline);
        sample.set_halign(gtk::Align::Start);
        card.append(&sample);
        rest.append(&card);

        let spoken = Rc::new(Spoken {
            root,
            voice: voice.clone(),
            say: say.clone(),
            why,
            rest,
            when,
            voices,
            sample,
            outputs,
            speed,
            quiet: Cell::default(),
            waiting: RefCell::default(),
        });
        spoken.connect();
        spoken
    }

    fn connect(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        self.when.connect_chosen(move |id| {
            if let Some(this) = this.upgrade() {
                let id = id.to_owned();
                ask(&this.voice, &this.say, move |voice| voice.set("speak", &id));
            }
        });
        let this = Rc::downgrade(self);
        self.sample.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                let speed = this.speed.value();
                // In the voice that is chosen.
                ask(&this.voice, &this.say, move |voice| voice.sample("", speed));
            }
        });
        let this = Rc::downgrade(self);
        self.speed.connect_value_changed(move |_| {
            if let Some(this) = this.upgrade()
                && !this.quiet.get()
            {
                this.send_speed();
            }
        });
    }

    /// Sends the speed once the slider rests, not at each step on the way.
    fn send_speed(self: &Rc<Self>) {
        // Kept until then: the window may be closed right after.
        let this = self.clone();
        let source = glib::timeout_add_local_once(SETTLE, move || {
            this.waiting.take();
            let speed = format!("{:.1}", this.speed.value());
            ask(&this.voice, &this.say, move |voice| {
                voice.set("speed", &speed)
            });
        });
        if let Some(before) = self.waiting.replace(Some(source)) {
            before.remove();
        }
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    fn show(&self, now: &Now) {
        // Which the choice below says itself.
        let off = now.speaking.code == "off";
        self.why.show(if off { "" } else { &now.speaking.words });
        self.rest
            .set_visible(now.speaking_stands() != Standing::Unable);
        self.when.choose(Some(&now.settings.speak));
        self.voices.show(&now.voices);
        self.outputs.show(&now.outputs);
        self.sample.set_sensitive(now.can_sample());
        if self.waiting.borrow().is_none() {
            self.quiet.set(true);
            self.speed.set_value(now.settings.speed);
            self.quiet.set(false);
        }
    }

    pub fn told(&self, told: &Told) {
        self.voices.told(told);
        match told {
            Told::Now(Ok(now)) => self.show(now),
            Told::Now(Err(error)) if is_told(error) => {
                self.why.show(&error.to_string());
                self.rest.set_visible(false);
            }
            _ => {}
        }
    }
}
