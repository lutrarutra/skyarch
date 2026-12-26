//! Talking with the agent: the settings, the microphones and outputs there are, the speech models
//! and their downloads, and what is heard. `ai.skyarch.Voice1` (`bus/voice.rs`) shows it all and is
//! told of changes.
//!
//! The microphone opens for a request ([`ears`], [`hearing`]) and closes after it. While the agent
//! works on one that was spoken (or on any, or none: the `stop` setting) it is open as well, for "stop"
//! and nothing else. What was said goes
//! to the shell, which asks it in the chat in front as if it was typed: it passes the same policy.
//! Two things said are no request: "stop", which stops what runs, and a "yes" while an approval waits
//! or a question of the agent's does, which is refused. Both are answered by hand: a video can say yes, too.
//!
//! It opens only while people see that it is open: while a shell has said that it shows it, and not on
//! the lock screen ([`may_open`]).
//!
//! It speaks, too, once that is turned on ([`mouth`], [`prose`]): what came of a request, and that one
//! waits for the person. The microphone is shut meanwhile, unless somebody who speaks over it is to end it
//! (the `interrupt` setting). Not while the screen is locked. What it says is silenced by the talk key and by
//! all that stops the agent.
//!
//! Neither sound nor text is written anywhere here, nor logged.
//!
//! None of it is needed for the daemon to run: without a sound server, a microphone or a speech
//! model there is only a reason to show.

mod dictation;
pub mod ears;
pub mod engines;
pub mod hearing;
mod mouth;
mod prose;
pub mod settings;
mod words;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use skyarch_hypr::{Instance, Monitor, Window};
use skyarch_models::Paths;
use skyarch_models::hf::Hub;
use skyarch_models::speech::{self, SpeechModel};
use skyarch_system::super_key;
use skyarch_system::talk_key::TalkKey;
use skyarch_voice::audio::{self, AudioError, Device, Devices};

use crate::approvals::Approvals;
use crate::audit;
use crate::chats::{self, Chat, Chats, State, Stopped};
use crate::desktop::Place;
use crate::questions::Questions;
use crate::saved::Saved;
use crate::shortcuts;
use crate::talk_key::{self, Which};
use ears::{Doing, Effect, Input, Watch};
use engines::Part;
use hearing::Message;
use mouth::{Order, Silencer, Tools, Words};
use settings::{Settings, When, system_language};

/// The least time between two `Progress` of a download.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);
/// How long the devices must be quiet before they are listed again: one plugged in makes several
/// events.
const SETTLED: Duration = Duration::from_millis(200);
/// How long until the sound server is looked for again.
const RETRY: Duration = Duration::from_secs(5);
/// How often Hyprland is asked whether the screen is about to be locked, while the microphone is open or
/// something is said.
const LOCK_EVERY: Duration = Duration::from_secs(1);
/// How long voice waits for each answer of Hyprland's: the thread that asks has the microphone, and what is
/// said is dropped or let go of there, too.
const HYPRLAND_WITHIN: Duration = Duration::from_secs(1);

/// The most requests that were heard and not asked yet.
const HEARD: usize = 8;
/// How long a request that was heard waits to be asked, and is shown after it was: the shell asks at
/// once. After that nobody has what was said any more.
const HEARD_FOR: Duration = Duration::from_secs(5);
/// How many requests are remembered as spoken: more than can run at once.
const SPOKEN: usize = 64;
/// How long "stop" is listened for at most after a request began: a microphone isn't left open for an
/// afternoon.
const STOP_FOR: Duration = Duration::from_secs(600);

/// What is said of a request that has no answer to read out, that failed, or that waits.
const DONE: &str = "Done.";
const FAILED: &str = "That didn't work. The reason is on the screen.";
const WAITS: &str = "I need your approval.";
const ASKS: &str = "I have a question. It is on the screen.";
/// What a voice says to be judged by.
const SAMPLE: &str = "Hello. This is how I sound when I read an answer to you.";
/// Below this many characters it is over before anybody has said "stop": the microphone isn't opened for
/// that.
const SHORT: usize = 60;
/// So long after an answer the microphone, once it opens, may still hear the end of it.
const AFTER: Duration = Duration::from_secs(1);

/// Why something can't be done: a code for programs, and words for people. Both empty: it can.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Problem {
    pub code: &'static str,
    pub words: String,
}

impl Problem {
    fn new(code: &'static str, words: impl Into<String>) -> Problem {
        Problem {
            code,
            words: words.into(),
        }
    }

    pub fn is_none(&self) -> bool {
        self.code.is_empty()
    }
}

/// What the bus shows: its properties, by the same names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shown {
    pub state: &'static str,
    pub microphone_open: bool,
    pub hearing_problem: Problem,
    pub speaking_problem: Problem,
    pub speaking: bool,
    pub utterance: u32,
    pub transcript: String,
    pub dictating: String,
    pub settings: String,
    pub microphones: String,
    pub outputs: String,
    pub models: String,
    pub voices: String,
}

/// What the bus is told.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// What is shown changed from this.
    Changed(Box<Shown>),
    Level(f64),
    Heard {
        utterance: u32,
        text: String,
    },
    /// What was dictated and isn't in its field, and why; both empty when that is to be let go of.
    Kept {
        text: String,
        why: String,
    },
    Missed(Problem),
    Tested {
        number: u32,
        /// Who tests, by its name on the bus.
        by: Option<String>,
        ok: bool,
        text: String,
    },
    Progress {
        job: u32,
        done: u64,
        total: u64,
    },
    Done {
        job: u32,
        ok: bool,
        message: String,
    },
}

type Tell = Box<dyn Fn(Event) + Send + Sync>;

#[derive(Debug)]
struct Download {
    id: String,
    stop: Arc<AtomicBool>,
}

struct Inner {
    settings: Settings,
    talk_key: TalkKey,
    dictation_key: TalkKey,
    devices: Result<Devices, AudioError>,
    downloads: HashMap<u32, Download>,
    doing: Doing,
    open: bool,
    /// Whether the screen is locked, once it is known.
    locked: Option<bool>,
    /// A program asked for the lock, and the lock screen isn't drawn yet.
    locking: bool,
    /// A thread looks for that ([`Voice::follow_locking`]).
    follows_locking: bool,
    /// Those on the bus that show people that the microphone is open, by their unique names.
    signs: Vec<String>,
    /// Who began each test that isn't over.
    tests: VecDeque<(u32, Option<String>)>,
    /// Those on the bus who are watched, as their tests end with them.
    testers: Vec<String>,
    /// The number of the latest request that was begun to be spoken.
    utterance: u32,
    transcript: String,
    /// When that last changed.
    transcribed: Option<Instant>,
    /// The latest dictation that was begun, and the latest that was dropped, with all before it.
    dictation: u32,
    dropped: u32,
    /// What the text of the latest goes into, until it is there.
    dictating: String,
    /// Somebody has text that didn't get into its field.
    kept: bool,
    /// Where the person was when they began to say each request that isn't made out yet.
    places: VecDeque<(u32, Place)>,
    /// What was heard and waits to be asked, by its number.
    heard: VecDeque<Said>,
    /// The latest requests that were spoken.
    spoken: VecDeque<u32>,
    /// When each request that runs was first seen to.
    began: HashMap<u32, Instant>,
    /// Those that run on though their chat was closed: nothing shows them any more.
    closed: Vec<u32>,
    /// Those that ran when the screens went off: "stop" isn't listened for any more because of them.
    unseen: Vec<u32>,
    /// The chats that were closed last, of which nothing more is said.
    closed_chats: VecDeque<String>,
    /// How "stop" is listened for, as the ears were last told.
    guarding: Option<Guarding>,
    /// What is being said.
    speaking: Option<Speaking>,
    /// When it last ended to speak.
    spoke: Option<Instant>,
    /// Why the latest answer wasn't said, if it wasn't.
    unsaid: Problem,
    /// The talk key ended what was being said; and the request that was begun with that.
    silenced: bool,
    over_speech: Option<u32>,
    /// The approvals and questions that were told of: they are numbered together.
    announced: VecDeque<u32>,
    /// The chat in front of the person, empty if there is none; as the shell says, if it did.
    front: Option<String>,
    shown: Shown,
}

/// Something that is being said.
#[derive(Debug)]
struct Speaking {
    text: String,
    since: Instant,
    chat: Option<String>,
    /// The output it is said through, by its ID.
    output: String,
    /// Whether "stop" is listened for meanwhile.
    over: bool,
}

/// Listening for "stop".
#[derive(Debug, Clone, PartialEq, Eq)]
struct Guarding {
    until: Instant,
    language: String,
    /// The microphone it is with, by its ID.
    microphone: Option<String>,
    /// The output that skyarch speaks through meanwhile, by its ID.
    output: Option<String>,
}

/// A request that was spoken.
#[derive(Debug)]
struct Said {
    at: Instant,
    utterance: u32,
    text: String,
    /// Where the person was when they began to say it.
    place: Option<Place>,
}

impl Inner {
    /// Whether the screen is locked, or about to be; `None` if nobody knows.
    fn is_locked(&self) -> Option<bool> {
        if self.locking {
            Some(true)
        } else {
            self.locked
        }
    }

    /// The microphone that is used, if there is one.
    fn microphone(&self) -> Option<&Device> {
        let devices = self.devices.as_ref().ok()?;
        in_use(&devices.microphones, self.settings.microphone.as_deref())
    }

    fn output(&self) -> Option<&Device> {
        let devices = self.devices.as_ref().ok()?;
        in_use(&devices.outputs, self.settings.output.as_deref())
    }

    /// Whether the chat that `words` are of was closed.
    fn is_closed(&self, words: &Words) -> bool {
        let chat = words.chat.as_ref();
        chat.is_some_and(|chat| self.closed_chats.contains(chat))
    }

    /// Whether what comes of `request` is spoken.
    fn speaks_of(&self, request: u32) -> bool {
        let wanted = match self.settings.speak {
            When::Always => true,
            When::Spoken => self.spoken.contains(&request),
            When::Never => false,
        };
        wanted && !self.closed.contains(&request)
    }

    /// Whether "stop" is listened for because of request `request`, and stops it when it is said
    /// without the key.
    fn stops_by_voice(&self, request: u32) -> bool {
        let wanted = match self.settings.stop {
            When::Always => true,
            When::Spoken => self.spoken.contains(&request),
            When::Never => false,
        };
        wanted && !self.closed.contains(&request) && !self.unseen.contains(&request)
    }
}

/// Voice, shared by the bus and the threads that hear.
pub struct Voice {
    paths: Paths,
    file: PathBuf,
    inner: Mutex<Inner>,
    next: AtomicU32,
    tell: Tell,
    ears: OnceLock<Sender<Message>>,
    mouth: OnceLock<Sender<Order>>,
    writer: OnceLock<Sender<dictation::Order>>,
    /// Counts the times it was silenced: what was to be said before that isn't.
    silences: AtomicU64,
    silencer: Mutex<Option<Silencer>>,
    /// What runs and what waits for an approval.
    agent: Option<(Arc<Chats>, Approvals)>,
    /// What the agent asks the person.
    questions: OnceLock<Questions>,
    /// The compositor, to ask where the person is.
    hyprland: OnceLock<Instance>,
}

impl std::fmt::Debug for Voice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Voice").finish_non_exhaustive()
    }
}

impl Voice {
    /// Voice with the files under `paths`; `tell` is told what changes. Nothing is looked for yet:
    /// [`Voice::watch`] does that.
    pub fn new(
        paths: Paths,
        agent: Option<(Arc<Chats>, Approvals)>,
        tell: impl Fn(Event) + Send + Sync + 'static,
    ) -> Voice {
        let file = Settings::file(&paths);
        let voice = Voice {
            inner: Mutex::new(Inner {
                settings: Settings::load(&file),
                talk_key: talk_key::kept(Which::Talk, &Saved::load()),
                dictation_key: talk_key::kept(Which::Dictate, &Saved::load()),
                devices: Err(AudioError::NoServer("not looked for yet".into())),
                downloads: HashMap::new(),
                doing: Doing::default(),
                open: false,
                locked: None,
                locking: false,
                follows_locking: false,
                signs: Vec::new(),
                tests: VecDeque::new(),
                testers: Vec::new(),
                utterance: 0,
                transcript: String::new(),
                transcribed: None,
                dictation: 0,
                dropped: 0,
                dictating: String::new(),
                kept: false,
                places: VecDeque::new(),
                heard: VecDeque::new(),
                spoken: VecDeque::new(),
                began: HashMap::new(),
                closed: Vec::new(),
                unseen: Vec::new(),
                closed_chats: VecDeque::new(),
                guarding: None,
                speaking: None,
                spoke: None,
                unsaid: Problem::default(),
                silenced: false,
                over_speech: None,
                announced: VecDeque::new(),
                front: None,
                shown: Shown::default(),
            }),
            paths,
            file,
            next: AtomicU32::new(0),
            tell: Box::new(tell),
            ears: OnceLock::new(),
            mouth: OnceLock::new(),
            writer: OnceLock::new(),
            silences: AtomicU64::new(0),
            silencer: Mutex::new(None),
            agent,
            questions: OnceLock::new(),
            hyprland: OnceLock::new(),
        };
        let shown = voice.look(&voice.inner());
        voice.inner().shown = shown;
        voice
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What there is to show now.
    pub fn shown(&self) -> Shown {
        self.inner().shown.clone()
    }

    /// Changes something, and tells what is shown differently after it.
    fn change<T>(&self, change: impl FnOnce(&mut Inner) -> T) -> T {
        let (outcome, before) = {
            let mut inner = self.inner();
            let outcome = change(&mut inner);
            let now = self.look(&inner);
            let changed = now != inner.shown;
            (
                outcome,
                changed.then(|| std::mem::replace(&mut inner.shown, now)),
            )
        };
        if let Some(before) = before {
            (self.tell)(Event::Changed(Box::new(before)));
        }
        outcome
    }

    fn look(&self, inner: &Inner) -> Shown {
        let settings = &inner.settings;
        let model = speech::active(&self.paths, settings.model.as_deref());
        let voice = speech::active_voice(&self.paths, settings.voice.as_deref());
        let hearing_problem = match may_open(settings, inner.is_locked(), !inner.signs.is_empty()) {
            Some(problem) => problem,
            None => hearing_problem(&inner.devices, model, settings.microphone.as_deref()),
        };
        let state = match (inner.doing, hearing_problem.code) {
            (Doing::Listening, _) => "listening",
            (Doing::Testing, _) => "testing",
            (Doing::Recognising, _) => "recognising",
            (Doing::Guarding, _) => "awaiting-stop",
            (Doing::Nothing, "") => "ready",
            (Doing::Nothing, "off") => "off",
            (Doing::Nothing, _) => "unavailable",
        };
        let none = Devices::default();
        let devices = inner.devices.as_ref().unwrap_or(&none);
        Shown {
            state,
            microphone_open: inner.open,
            hearing_problem,
            speaking_problem: match settings.speak {
                When::Never => Problem::new("off", "Answers aren't spoken"),
                _ => Some(self.cant_speak(inner, voice))
                    .filter(|p| !p.is_none())
                    .unwrap_or_else(|| inner.unsaid.clone()),
            },
            speaking: inner.speaking.is_some(),
            utterance: inner.utterance,
            transcript: inner.transcript.clone(),
            dictating: inner.dictating.clone(),
            settings: shown_settings(settings, model, inner).to_string(),
            microphones: listed(&devices.microphones, settings.microphone.as_deref()),
            outputs: listed(&devices.outputs, settings.output.as_deref()),
            models: self.models(inner, speech::MODELS, model).to_string(),
            voices: self.models(inner, speech::VOICES, voice).to_string(),
        }
    }

    fn models(&self, inner: &Inner, of: &[SpeechModel], active: Option<&SpeechModel>) -> Value {
        of.iter()
            .map(|m| {
                let job = inner.downloads.iter().find(|(_, d)| d.id == m.id);
                json!({
                    "id": m.id,
                    "name": m.name,
                    "about": m.about,
                    "size": m.size(),
                    "languages": m.languages,
                    "licence": m.licence,
                    "source": format!("https://huggingface.co/{}", m.files[0].repo),
                    "downloaded": m.is_here(&self.paths),
                    "chosen": active.is_some_and(|a| a.id == m.id),
                    "job": job.map(|(job, _)| job),
                })
            })
            .collect()
    }

    /// Changes a setting, and keeps it.
    pub fn set(&self, setting: &str, value: &str) -> Result<(), String> {
        let key = [Which::Talk, Which::Dictate]
            .into_iter()
            .find(|which| which.setting() == setting);
        if let Some(which) = key {
            talk_key::choose(which, self.hyprland()?, value.trim())?;
            let kept = talk_key::kept(which, &Saved::load());
            self.change(|inner| match which {
                Which::Talk => inner.talk_key = kept,
                Which::Dictate => inner.dictation_key = kept,
            });
            return Ok(());
        }
        self.change(|inner| {
            let mut settings = inner.settings.clone();
            settings.set(setting, value)?;
            settings
                .save(&self.file)
                .map_err(|e| format!("{}: {e}", self.file.display()))?;
            inner.settings = settings;
            inner.unsaid = Problem::default();
            Ok::<_, String>(())
        })?;
        self.shut_if_forbidden();
        if self.inner().settings.speak == When::Never {
            self.quiet();
        }
        Ok(())
    }

    fn hyprland(&self) -> Result<&Instance, String> {
        let hyprland = self.hyprland.get();
        hyprland.ok_or_else(|| "Hyprland doesn't answer".to_owned())
    }

    /// Nothing is heard any more from the moment that the microphone may not be open.
    fn shut_if_forbidden(&self) {
        if SHUT.contains(&self.hearing_problem().code) {
            self.forget();
        }
        self.settle_guard();
    }

    /// The screen is locked, or isn't; `None` if nobody knows.
    pub fn locks(&self, locked: Option<bool>) {
        self.change(|inner| (inner.locked, inner.locking) = (locked, false));
        self.lock_changed();
    }

    fn lock_changed(&self) {
        self.shut_if_forbidden();
        // Whoever is there may not be the person.
        if self.inner().is_locked() != Some(false) {
            self.quiet();
        }
    }

    /// Asks Hyprland whether a program has asked for the lock: it is told of only once the lock screen is
    /// drawn, seconds later with one that hangs, and until then nobody sees the sign either.
    fn look_for_lock(self: &Arc<Voice>) {
        let asked = self.hyprland.get().map(Instance::locked);
        // No answer changes nothing: whether it is locked comes from the compositor all the same.
        if let Some(Ok(locking)) = asked {
            self.is_locking(locking);
            if locking {
                self.follow_locking();
            }
        }
    }

    /// Every screen is off: nobody sees the sign, so the microphone shuts. For "stop" it isn't opened again
    /// by what runs now; the talk key turns a screen on, as every key does.
    fn is_dark(&self) {
        let running: Vec<u32> = self.running().iter().map(|c| c.request).collect();
        {
            let mut inner = self.inner();
            inner.unseen.extend(running);
            if let Some(speaking) = &mut inner.speaking {
                speaking.over = false;
            }
        }
        self.forget();
        self.settle_guard();
    }

    fn is_locking(&self, locking: bool) {
        if self.inner().locking != locking {
            self.change(|inner| inner.locking = locking && inner.locked == Some(false));
            self.lock_changed();
        }
    }

    /// Looks for a lock every [`LOCK_EVERY`] from now on, for as long as the microphone is open or something
    /// is said, or until the lock screen is drawn; and whether the screens went off.
    fn follow_locking(self: &Arc<Voice>) {
        if self.hyprland.get().is_none()
            || std::mem::replace(&mut self.inner().follows_locking, true)
        {
            return;
        }
        let voice = Arc::downgrade(self);
        let follow = move || {
            loop {
                thread::sleep(LOCK_EVERY);
                let Some(voice) = voice.upgrade() else { return };
                {
                    let mut inner = voice.inner();
                    let on = inner.open || inner.speaking.is_some() || inner.locking;
                    if !on || inner.locked != Some(false) {
                        inner.follows_locking = false;
                        return;
                    }
                }
                voice.look_for_lock();
                let monitors = voice.hyprland.get().map(Instance::monitors);
                let dark = |monitors: &Vec<Monitor>| monitors.iter().all(|m| !m.on);
                if voice.inner().open && matches!(monitors, Some(Ok(monitors)) if dark(&monitors)) {
                    voice.is_dark();
                }
            }
        };
        let started = thread::Builder::new().name("locking".into()).spawn(follow);
        if let Err(e) = started {
            self.inner().follows_locking = false;
            eprintln!("skyarchd: the microphone shuts only once the lock screen is drawn: {e}");
        }
    }

    /// `name` on the bus shows people that the microphone is open, for as long as it is there.
    pub fn shows_sign(&self, name: &str) {
        self.change(|inner| {
            if !inner.signs.iter().any(|n| n == name) {
                inner.signs.push(name.to_owned());
            }
        });
        self.shut_if_forbidden();
    }

    /// `name` is gone from the bus.
    pub fn sign_gone(&self, name: &str) {
        self.change(|inner| inner.signs.retain(|n| n != name));
        self.shut_if_forbidden();
    }

    /// Those that show the sign.
    pub fn signs(&self) -> Vec<String> {
        self.inner().signs.clone()
    }

    /// Those who are told how loud it is: who shows the sign, and who has the microphone tested.
    pub fn sees_loudness(&self) -> Vec<String> {
        let inner = self.inner();
        let mut names = inner.signs.clone();
        let testers = inner.tests.iter().filter_map(|(_, by)| by.clone());
        names.extend(testers.filter(|by| !inner.signs.contains(by)));
        names.dedup();
        names
    }

    /// How loud the person or skyarch speaks now, from 0 to 1.
    fn is_loud(&self, level: f64) {
        (self.tell)(Event::Level(level));
    }

    /// Whether `name` is known to show the sign.
    pub fn has_sign(&self, name: &str) -> bool {
        self.inner().signs.iter().any(|n| n == name)
    }

    /// Requests are spoken on `hyprland`.
    pub fn is_on(&self, hyprland: Instance) {
        let _ = self.hyprland.set(hyprland.within(HYPRLAND_WITHIN));
    }

    /// Starts the threads that hear, for [`Voice::talk`] and [`Voice::test`].
    pub fn listen(self: &Arc<Voice>) -> std::io::Result<()> {
        let ears = hearing::start(self)?;
        let _ = self.ears.set(ears);
        let _ = self.writer.set(dictation::start(self)?);
        self.speak_with(Box::new(mouth::Real))
    }

    /// Starts the thread that speaks.
    fn speak_with(self: &Arc<Voice>, tools: Box<dyn Tools>) -> std::io::Result<()> {
        let _ = self.mouth.set(mouth::start(self, tools)?);
        Ok(())
    }

    /// Begins to listen for a request (`how`: the key went down, or [`Input::Start`]), or says why not.
    fn talk(&self, how: Input) {
        if self.quiet() {
            self.inner().silenced = true;
        }
        let problem = self.hearing_problem();
        if problem.is_none() {
            self.tell_ears(how);
        } else {
            (self.tell)(Event::Missed(problem));
        }
    }

    /// Listens for a request until it is quiet.
    pub fn start(&self) -> Result<(), String> {
        self.quiet();
        let problem = self.hearing_problem();
        if problem.is_none() {
            self.tell_ears(Input::Start);
            Ok(())
        } else {
            Err(problem.words)
        }
    }

    /// All of the request is said.
    pub fn finish(&self) {
        self.tell_ears(Input::Finish);
    }

    /// Forgets what is heard and what waits to be asked, closes the microphone and says nothing more.
    pub fn cancel(&self) {
        self.quiet();
        self.forget();
    }

    fn forget(&self) {
        let kept = self.change(|inner| {
            inner.heard.clear();
            inner.dropped = inner.dictation;
            inner.dictating.clear();
            std::mem::take(&mut inner.kept)
        });
        self.tell_ears(Input::Cancel);
        if kept {
            let (text, why) = Default::default();
            (self.tell)(Event::Kept { text, why });
        }
    }

    /// What is dictated as `number` goes into `name`.
    fn dictates_into(&self, number: u32, name: &str) {
        self.change(|inner| {
            if inner.dictation == number && inner.dropped < number {
                inner.dictating = name.to_owned();
            }
        });
    }

    /// Nothing can be dictated where the person is: no use listening any longer.
    fn cant_dictate(&self, number: u32, problem: Problem) {
        let wanted = self.wants_dictation(number);
        self.tell_ears(Input::EndDictation(number));
        if wanted {
            (self.tell)(Event::Missed(problem));
        }
    }

    /// Whether the dictation `number` is still to be typed: the person didn't drop it, and the screen
    /// isn't locked.
    fn wants_dictation(&self, number: u32) -> bool {
        let inner = self.inner();
        inner.dropped < number && inner.is_locked() == Some(false)
    }

    /// `text` was dictated and isn't in its field: the person gets it to copy. It is written down nowhere.
    fn keeps(&self, text: &str, why: &str) {
        self.inner().kept = true;
        (self.tell)(Event::Kept {
            text: text.to_owned(),
            why: why.to_owned(),
        });
    }

    /// The dictation `number` is over, and what it was isn't shown any more.
    fn dictated(&self, number: u32, text: &str) {
        self.change(|inner| {
            if inner.dictation == number {
                inner.dictating.clear();
            }
            if inner.transcript == text {
                inner.transcript.clear();
            }
        });
    }

    fn tell_writer(&self, order: dictation::Order) {
        if let Some(writer) = self.writer.get() {
            let _ = writer.send(order);
        }
    }

    /// Listens to a sentence and tells `by` on the bus what was heard, for the test it returns the
    /// number of.
    pub fn test(&self, by: Option<String>) -> Result<u32, String> {
        let problem = self.hearing_problem();
        if !problem.is_none() {
            return Err(problem.words);
        }
        self.quiet();
        let number = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        {
            let mut inner = self.inner();
            inner.tests.push_back((number, by));
            let over = inner.tests.len().saturating_sub(HEARD);
            inner.tests.drain(..over);
        }
        self.tell_ears(Input::Test(number));
        Ok(number)
    }

    /// Whether `name` on the bus is watched from now on, as its tests end with it; not if it was.
    pub fn watches_tester(&self, name: &str) -> bool {
        let mut inner = self.inner();
        let new = !inner.testers.iter().any(|n| n == name);
        if new {
            inner.testers.push(name.to_owned());
        }
        new
    }

    /// `name` is gone from the bus: nobody waits for its tests, nor can end them.
    pub fn tester_gone(&self, name: &str) {
        self.inner().testers.retain(|n| n != name);
        self.end_tests(|_, by| by == Some(name));
    }

    /// Ends the test `number` of `by`, if it still goes on.
    pub fn end_test(&self, number: u32, by: Option<&str>) {
        self.end_tests(|n, its| n == number && its == by);
    }

    fn end_tests(&self, which: impl Fn(u32, Option<&str>) -> bool) {
        let tests: Vec<u32> = {
            let inner = self.inner();
            let ends = inner
                .tests
                .iter()
                .filter(|(n, by)| which(*n, by.as_deref()));
            ends.map(|(n, _)| *n).collect()
        };
        for number in tests {
            self.tell_ears(Input::EndTest(number));
        }
    }

    /// The request that was heard as `utterance`, once, and where the person was when they began to say
    /// it.
    pub fn take_heard(&self, utterance: u32) -> Option<(String, Option<Place>)> {
        let mut inner = self.inner();
        let at = inner
            .heard
            .iter()
            .position(|said| said.utterance == utterance)?;
        let said = inner.heard.remove(at)?;
        drop(inner);
        // It is in its chat now. What is shown is another's if one is being said already.
        self.change(|inner| {
            if inner.transcript == said.text {
                inner.transcript.clear();
            }
        });
        Some((said.text, said.place))
    }

    /// Forgets what was heard and not asked by `now`, and what is still shown of it. Whether there is
    /// more to forget later.
    pub fn forget_heard(&self, now: Instant) -> bool {
        let (shown, more) = {
            let mut inner = self.inner();
            let old = |at: Instant| now.saturating_duration_since(at) >= HEARD_FOR;
            inner.heard.retain(|said| !old(said.at));
            // While more is said, what is shown is about that.
            let over = matches!(inner.doing, Doing::Nothing | Doing::Guarding);
            let shown = !inner.transcript.is_empty() && over;
            let gone = shown && inner.transcribed.is_none_or(old);
            (gone, !inner.heard.is_empty() || (shown && !gone))
        };
        if shown {
            self.change(|inner| inner.transcript.clear());
        }
        more
    }

    /// Request `request`, which is about to begin, was spoken.
    pub fn was_spoken(&self, request: u32) {
        let mut inner = self.inner();
        if inner.spoken.contains(&request) {
            return;
        }
        inner.spoken.push_back(request);
        let over = inner.spoken.len().saturating_sub(SPOKEN);
        inner.spoken.drain(..over);
        if inner.settings.speak != When::Never && inner.shown.speaking_problem.is_none() {
            self.tell_mouth(Order::Warm);
        }
    }

    /// Whether the answer to `request` will be read aloud, as things are now: the agent is told.
    pub fn will_say(&self, request: u32) -> bool {
        let inner = self.inner();
        inner.speaks_of(request) && inner.shown.speaking_problem.is_none()
    }

    /// The agent of `request`, which works, has read what the person said meanwhile: from now on it is as if the
    /// request was spoken itself.
    pub fn goes_on(&self, request: u32) {
        self.was_spoken(request);
        // "Stop" is listened for as long as for one that begins now.
        self.inner().began.insert(request, Instant::now());
        self.settle_guard();
    }

    /// Request `request` in `chat`, for `goal`, ended: what came of it is spoken, if it is to be.
    pub fn answered(
        &self,
        request: u32,
        chat: Option<&str>,
        goal: &str,
        outcome: &Result<Value, Stopped>,
    ) {
        if !self.inner().speaks_of(request) {
            return;
        }
        let text = match outcome {
            Ok(result) => match chats::last_answer(result) {
                Some(answer) if !prose::is_english(answer) => {
                    let words = "The answer isn't in English, which is all that skyarch can speak";
                    self.cant_say(Problem::new("language", words));
                    return;
                }
                Some(answer) => prose::spoken(answer),
                None => DONE.into(),
            },
            Err(stopped) if stopped.state == State::Failed => FAILED.into(),
            // The person did that themselves.
            Err(_) => return,
        };
        self.say_of(request, chat, goal, &text);
    }

    /// The questions of the agent's are those that wait in `questions`.
    pub fn asks_with(&self, questions: Questions) {
        let _ = self.questions.set(questions);
    }

    /// Tells of the approvals that wait, as [`Approvals`] lists them: that there is one, and nothing of
    /// what it is for.
    pub fn approvals(&self, list: &[Value]) {
        self.announce(list, WAITS);
    }

    /// Tells of the questions that wait, as [`Questions`] lists them, in the same way: not what is asked.
    pub fn asked(&self, list: &[Value]) {
        self.announce(list, ASKS);
    }

    fn announce(&self, list: &[Value], words: &str) {
        let number = |of: &Value, key: &str| of[key].as_u64().and_then(|n| u32::try_from(n).ok());
        for waits in list {
            let (Some(id), Some(request)) = (number(waits, "id"), number(waits, "request")) else {
                continue;
            };
            {
                let mut inner = self.inner();
                if inner.announced.contains(&id) || !inner.speaks_of(request) {
                    continue;
                }
                inner.announced.push_back(id);
                let over = inner.announced.len().saturating_sub(SPOKEN);
                inner.announced.drain(..over);
            }
            let running = self.running();
            let of = running.iter().find(|c| c.request == request);
            let chat = of.and_then(|c| c.chat.as_deref());
            self.say_of(request, chat, of.map_or("", |c| &c.goal), words);
        }
    }

    /// The chat in front of the person is `chat`; empty if none is.
    pub fn in_front(&self, chat: &str) {
        let mut inner = self.inner();
        inner.front = Some(chat.to_owned());
        // It is open again.
        inner.closed_chats.retain(|closed| closed != chat);
    }

    /// What a request for `goal` is called.
    fn titled(&self, request: u32, goal: &str) -> String {
        // Without what went into a password field.
        let masked = |(chats, _): &(Arc<Chats>, _)| {
            chats.by_secrets(Some(request), |secrets| secrets.masked(goal))
        };
        let goal = self.agent.as_ref().map_or_else(|| goal.into(), masked);
        let title = prose::title(&goal);
        if prose::is_english(&title) {
            title
        } else {
            "another request".into()
        }
    }

    /// Says `text` about a request, and which one that is if the person looks at another chat.
    fn say_of(&self, request: u32, chat: Option<&str>, goal: &str, text: &str) {
        let elsewhere = {
            let inner = self.inner();
            chat.is_some() && inner.front.is_some() && inner.front.as_deref() != chat
        };
        let text = if elsewhere {
            let title = self.titled(request, goal);
            format!("About {title}. {text}")
        } else {
            text.to_owned()
        };
        self.tell_mouth(Order::Say(Words {
            text,
            since: Instant::now(),
            silence: self.silence(),
            voice: None,
            speed: None,
            request: Some(request),
            chat: chat.map(str::to_owned),
        }));
    }

    /// Says a sentence in the voice `id` (empty: the one that is used), `speed` times as fast, whether
    /// answers are spoken or not.
    pub fn sample(&self, id: &str, speed: f64) -> Result<(), String> {
        if !settings::SPEEDS.contains(&speed) {
            return Err("the speed is a number from 0.5 to 2".into());
        }
        let voice = {
            let inner = self.inner();
            let voice = match id {
                "" => speech::active_voice(&self.paths, inner.settings.voice.as_deref()),
                id => Some(speech::voice(id).ok_or_else(|| format!("no voice is named {id:?}"))?)
                    .filter(|v| v.is_here(&self.paths)),
            };
            let problem = self.cant_speak(&inner, voice);
            if !problem.is_none() && problem.code != "language" {
                return Err(problem.words);
            }
            voice
        };
        self.quiet();
        self.tell_mouth(Order::Say(Words {
            text: SAMPLE.into(),
            since: Instant::now(),
            silence: self.silence(),
            voice,
            speed: Some(speed),
            request: None,
            chat: None,
        }));
        Ok(())
    }

    /// Ends what is being said, at once, and what waits to be. Whether anything was being said.
    pub fn quiet(&self) -> bool {
        self.silences.fetch_add(1, Ordering::SeqCst);
        let silencer = self.silencer().take();
        if let Some(silencer) = silencer {
            silencer.quiet();
        }
        self.inner().speaking.is_some()
    }

    /// Holds what is being said for a moment, or has it go on.
    fn hold(&self, held: bool) {
        if let Some(silencer) = &*self.silencer() {
            silencer.hold(held);
        }
    }

    fn silencer(&self) -> MutexGuard<'_, Option<Silencer>> {
        self.silencer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The mouth can be silenced with this from now on.
    fn silenced_by(&self, silencer: Option<Silencer>) {
        *self.silencer() = silencer;
    }

    fn silence(&self) -> u64 {
        self.silences.load(Ordering::SeqCst)
    }

    /// How each part of voice stands, for the bus: `id`, the model's `name` (that it holds, else the one that is
    /// chosen; empty without one), whether it is `loaded`, in how many seconds it is let go of (`frees_in`, null
    /// while it is used), the `state` of [`Shown`] or `speaking`, `busy` while it can't be let go of, and its `problem` in words.
    pub fn parts(&self) -> Vec<(Part, Value)> {
        let inner = self.inner();
        let (settings, shown) = (&inner.settings, &inner.shown);
        let now = Instant::now();
        let part = |part: Part,
                    state: &str,
                    busy: bool,
                    problem: &Problem,
                    chosen: Option<&SpeechModel>| {
            let held = engines::held(part);
            let until = held.as_ref().and_then(|held| held.until).filter(|_| !busy);
            let chosen = chosen.map(|model| model.name.to_owned());
            let shown = json!({
                "id": part.id(),
                "loaded": held.is_some(),
                "name": held.map(|held| held.name).filter(|name| !name.is_empty()).or(chosen).unwrap_or_default(),
                "frees_in": until.map(|until| until.saturating_duration_since(now).as_secs()),
                "state": state,
                "busy": busy,
                "problem": problem.words,
            });
            (part, shown)
        };
        let model = speech::active(&self.paths, settings.model.as_deref());
        let voice = speech::active_voice(&self.paths, settings.voice.as_deref());
        let speaks = inner.speaking.is_some();
        let says = if speaks { "speaking" } else { "" };
        vec![
            part(
                Part::Hearing,
                shown.state,
                inner.doing != Doing::Nothing,
                &shown.hearing_problem,
                model,
            ),
            part(Part::Speaking, says, speaks, &shown.speaking_problem, voice),
        ]
    }

    /// Lets go of the model that a part of voice holds: it is loaded again when it is needed. Not while it is
    /// used.
    pub fn free(&self, part: Part) -> Result<(), String> {
        let inner = self.inner();
        match part {
            Part::Hearing if inner.doing != Doing::Nothing => Err("skyarch is listening".into()),
            Part::Speaking if inner.speaking.is_some() => Err("skyarch is speaking".into()),
            Part::Hearing => {
                if let Some(ears) = self.ears.get() {
                    let _ = ears.send(Message::Free);
                }
                Ok(())
            }
            Part::Speaking => {
                self.tell_mouth(Order::Free);
                Ok(())
            }
        }
    }

    /// Whether the person speaks, or what they said is being made out: nothing is said meanwhile.
    fn listens(&self) -> bool {
        !matches!(self.inner().doing, Doing::Nothing | Doing::Guarding)
    }

    /// Whether `words` are still to be said: it wasn't silenced since, nor their chat closed.
    fn wants(&self, words: &Words) -> bool {
        self.silence() == words.silence && !self.inner().is_closed(words)
    }

    /// The voice to say answers with, if they can be said.
    fn speaks_with(&self) -> Option<&'static SpeechModel> {
        let inner = self.inner();
        let voice = speech::active_voice(&self.paths, inner.settings.voice.as_deref());
        let off = inner.settings.speak == When::Never;
        voice.filter(|_| !off && self.cant_speak(&inner, voice).is_none())
    }

    fn speed(&self) -> f64 {
        self.inner().settings.speed
    }

    /// `words` are about to be said: through which output, or none if they may not be. While they are,
    /// "stop" is listened for as while the agent works, if the person wants that.
    fn will_speak(&self, words: &Words) -> Option<String> {
        let output = self.change(|inner| {
            // Closed since it was looked at last.
            if inner.is_closed(words) {
                return None;
            }
            let voice = words
                .voice
                .or_else(|| speech::active_voice(&self.paths, inner.settings.voice.as_deref()));
            let problem = self.cant_speak(inner, voice);
            if !problem.is_none() && !(problem.code == "language" && words.request.is_none()) {
                return None;
            }
            let output = inner.output()?.id.clone();
            let stops =
                inner.settings.interrupt && words.request.is_some_and(|r| inner.stops_by_voice(r));
            let worth = inner.guarding.is_some() || words.text.chars().count() >= SHORT;
            inner.unsaid = Problem::default();
            inner.speaking = Some(Speaking {
                text: words.text.clone(),
                since: Instant::now(),
                chat: words.chat.clone(),
                output: output.clone(),
                over: stops && worth,
            });
            Some(output)
        })?;
        self.settle_guard();
        Some(output)
    }

    /// All of it was said, or it was silenced.
    fn spoke(&self) {
        if self.inner().speaking.is_some() {
            self.change(|inner| {
                inner.speaking = None;
                inner.spoke = Some(Instant::now());
            });
        }
        self.settle_guard();
    }

    /// The output that skyarch speaks through while "stop" is listened for, by its ID.
    fn speaks_through(&self) -> Option<String> {
        self.inner().guarding.as_ref()?.output.clone()
    }

    /// The latest answer isn't said, for this reason.
    fn cant_say(&self, why: Problem) {
        self.change(|inner| inner.unsaid = why);
    }

    fn tell_mouth(&self, order: Order) {
        if let Some(mouth) = self.mouth.get() {
            let _ = mouth.send(order);
        }
    }

    /// Why nothing can be said in `voice`; none if it can.
    fn cant_speak(&self, inner: &Inner, voice: Option<&SpeechModel>) -> Problem {
        // A test has a mouth of its own.
        if !cfg!(any(feature = "speech", test)) {
            return Problem::new("no-synthesis", "This build of skyarch can't speak");
        }
        if inner.is_locked() != Some(false) {
            return Problem::new("locked", "Nothing is said while the screen is locked");
        }
        if let Err(e) = &inner.devices {
            return hearing::problem(e);
        }
        let Some(output) = inner.output() else {
            return Problem::new("no-output", "There is no output");
        };
        if output.muted {
            return Problem::new("muted", format!("The output is muted: {}", output.name));
        }
        let Some(voice) = voice else {
            return Problem::new("no-voice", "There is no voice yet");
        };
        let model = speech::active(&self.paths, inner.settings.model.as_deref());
        let language = language(&inner.settings, model);
        if !voice.languages.contains(&language.as_str()) {
            let words = format!("{} doesn't speak the language that is set", voice.name);
            return Problem::new("language", words);
        }
        Problem::default()
    }

    /// The person closed `chat`. What it asked goes on, but "stop" isn't listened for because of it.
    pub fn chat_closed(&self, chat: &str) {
        {
            let running = self.running();
            let of_it = running.iter().filter(|c| c.chat.as_deref() == Some(chat));
            let mut inner = self.inner();
            inner.closed.extend(of_it.map(|c| c.request));
            inner.closed_chats.push_back(chat.to_owned());
            let over = inner.closed_chats.len().saturating_sub(SPOKEN);
            inner.closed_chats.drain(..over);
        }
        let speaks = |s: &Speaking| s.chat.as_deref() == Some(chat);
        if self.inner().speaking.as_ref().is_some_and(speaks) {
            self.quiet();
        }
        self.settle_guard();
    }

    /// Listens for "stop" while something works that it is to stop, and no longer: not while all of
    /// it waits for the person, nor for ever. Called whenever a request does something else.
    pub fn settle_guard(&self) {
        // Looked at and told under the lock, so that of two changes at once the later one counts.
        let mut inner = self.inner();
        let running = self.running();
        let runs = |request: &u32| running.iter().any(|c| c.request == *request);
        inner.began.retain(|request, _| runs(request));
        inner.closed.retain(runs);
        inner.unseen.retain(runs);
        let now = Instant::now();
        for chat in &running {
            inner.began.entry(chat.request).or_insert(now);
        }
        let until = running
            .iter()
            .filter(|c| c.state != State::Asking && inner.stops_by_voice(c.request))
            .filter_map(|c| inner.began.get(&c.request))
            .map(|began| *began + STOP_FOR)
            .max();
        let microphone = inner.microphone();
        // Nobody's music is to sound like a phone call for this, unless they asked for it.
        let spared = microphone.is_some_and(|m| m.bluetooth) && inner.settings.stop != When::Always;
        let microphone = microphone.map(|m| m.id.clone());
        let (until, output) = match &inner.speaking {
            None => (until, None),
            Some(speaking) => (
                speaking.over.then(|| speaking.since + STOP_FOR),
                Some(speaking.output.clone()),
            ),
        };
        let until = until.filter(|_| !spared);
        let until = until.filter(|until| *until > now && inner.shown.hearing_problem.is_none());
        let wanted = until.map(|until| Guarding {
            until,
            language: self.language(&inner),
            microphone,
            output,
        });
        if wanted == inner.guarding {
            return;
        }
        // With another microphone it begins anew: the one before may be the one that was unplugged. So it does
        // when skyarch begins or ends to speak, as it hears what is played then, too.
        if let (Some(before), Some(now)) = (&inner.guarding, &wanted)
            && (&before.microphone, &before.output) != (&now.microphone, &now.output)
        {
            self.tell_ears(Input::Guard(None));
        }
        inner.guarding = wanted.clone();
        let over = inner.speaking.is_some();
        let after = inner.spoke.is_some_and(|at| at.elapsed() < AFTER);
        self.tell_ears(Input::Guard(wanted.map(|w| Watch {
            until: w.until,
            language: w.language,
            over,
            after,
        })));
    }

    /// The language listened for.
    fn language(&self, inner: &Inner) -> String {
        let model = speech::active(&self.paths, inner.settings.model.as_deref());
        language(&inner.settings, model)
    }

    /// The requests that run now.
    fn running(&self) -> Vec<Chat> {
        let Some((chats, _)) = &self.agent else {
            return Vec::new();
        };
        let mut list = chats.snapshot();
        list.retain(|c| c.state.running());
        list
    }

    fn hearing_problem(&self) -> Problem {
        self.inner().shown.hearing_problem.clone()
    }

    fn tell_ears(&self, input: Input) {
        if let Some(ears) = self.ears.get() {
            let _ = ears.send(Message::Input(input));
        }
    }

    /// The speech model, the voice detection and the language to hear with.
    fn engine(&self) -> Result<(PathBuf, PathBuf, String), Problem> {
        let inner = self.inner();
        let problem = &inner.shown.hearing_problem;
        // A microphone unplugged since says so itself when it is opened.
        if problem.code == "no-recognition" || SHUT.contains(&problem.code) {
            return Err(problem.clone());
        }
        let model = speech::active(&self.paths, inner.settings.model.as_deref());
        let files = model.and_then(|m| {
            let own = m.files.first()?.find(&self.paths)?;
            Some((m, own, speech::SILERO.find(&self.paths)?))
        });
        let Some((model, own, detection)) = files else {
            return Err(Problem::new("no-model", NO_MODEL));
        };
        Ok((own, detection, language(&inner.settings, Some(model))))
    }

    /// The microphone to open; none to have the sound server choose.
    fn microphone(&self) -> Option<String> {
        self.inner().microphone().map(|m| m.id.clone())
    }

    fn does(&self, doing: Doing) {
        if self.inner().doing != doing {
            self.change(|inner| inner.doing = doing);
            // An answer may have come since the key was seen to.
            if matches!(doing, Doing::Listening | Doing::Testing) {
                self.quiet();
            }
        }
    }

    fn opened(&self, open: bool) {
        if self.inner().open != open {
            self.change(|inner| inner.open = open);
        }
    }

    /// What came of listening.
    fn heard(&self, effect: Effect) {
        match effect {
            Effect::Transcript(text) => {
                if self.inner().transcript != text {
                    self.change(|inner| {
                        inner.transcript = text;
                        inner.transcribed = Some(Instant::now());
                    });
                }
            }
            Effect::Stop => {
                self.quiet();
                // Maybe not the person's own: only what it was listened for.
                self.stop(|inner, request| inner.stops_by_voice(request));
            }
            Effect::Hold => self.hold(true),
            Effect::GoOn => self.hold(false),
            Effect::Over(text, stop) => {
                let said = self.inner().speaking.as_ref().map(|s| s.text.clone());
                let said = said.unwrap_or_default();
                if stop && !words::own_stop(&text, &said) {
                    self.heard(Effect::Stop);
                } else if !stop && words::repeats(&text, &said) {
                    self.hold(false);
                } else {
                    // Its own "stop", maybe: that is no reason to stop anything else.
                    self.quiet();
                }
            }
            Effect::Began(utterance) => {
                let place = self.hyprland.get().map(Place::now);
                self.change(|inner| {
                    if let Some(place) = place {
                        inner.places.push_back((utterance, place));
                        let over = inner.places.len().saturating_sub(HEARD);
                        inner.places.drain(..over);
                    }
                    inner.utterance = utterance;
                    let silenced = std::mem::take(&mut inner.silenced);
                    inner.over_speech = silenced.then_some(utterance);
                });
            }
            Effect::Dictates(number) => {
                let front = |hyprland: &Instance| {
                    let held = hyprland.keyboard_held().unwrap_or(true);
                    let window: Option<Window> = hyprland.active_window().ok().flatten();
                    window.filter(|_| !held).map(|window| window.address)
                };
                let front = self.hyprland.get().and_then(front);
                self.change(|inner| {
                    inner.dictation = number;
                    inner.dictating.clear();
                    inner.silenced = false;
                });
                self.tell_writer(dictation::Order::Begin(number, front));
            }
            Effect::Dictated(number, text, long) => {
                self.tell_writer(dictation::Order::Write(number, text, long));
            }
            Effect::Level(level) => self.is_loud(level),
            Effect::Heard(utterance, text) => self.said(utterance, text),
            Effect::Missed(problem) => {
                self.change(|inner| inner.dictating.clear());
                (self.tell)(Event::Missed(problem));
            }
            Effect::Tested(number, outcome) => {
                let (ok, text) = match outcome {
                    Ok(text) => (true, text),
                    Err(why) => (false, why),
                };
                let by = {
                    let mut inner = self.inner();
                    let at = inner.tests.iter().position(|(n, _)| *n == number);
                    at.and_then(|at| inner.tests.remove(at))
                };
                (self.tell)(Event::Tested {
                    number,
                    by: by.and_then(|(_, by)| by),
                    ok,
                    text,
                });
            }
            // The microphone's thread does these itself.
            Effect::Open | Effect::Close | Effect::Recognise { .. } => {}
        }
    }

    /// As if all was there to hear with; what the ears are told comes out here.
    #[cfg(all(test, feature = "speech"))]
    pub fn can_hear(&self) -> mpsc::Receiver<Message> {
        std::fs::create_dir_all(&self.paths.speech).unwrap();
        for file in speech::MODELS[0].files {
            let made = std::fs::File::create(self.paths.speech.join(file.name)).unwrap();
            made.set_len(file.size).unwrap();
        }
        let (told, ears) = mpsc::channel();
        self.ears.set(told).unwrap();
        let microphone = Device {
            id: "mic".into(),
            name: "mic".into(),
            default: true,
            muted: false,
            bluetooth: false,
        };
        self.change(|inner| {
            inner.devices = Ok(Devices {
                microphones: vec![microphone],
                outputs: Vec::new(),
            });
        });
        self.locks(Some(false));
        self.shows_sign("a test");
        ears
    }

    /// As if test `number` was over.
    #[cfg(all(test, feature = "speech"))]
    pub fn tested(&self, number: u32) {
        self.heard(Effect::Tested(number, Err("it was stopped".into())));
    }

    /// As if `text` was heard so far.
    #[cfg(test)]
    pub fn hears(&self, text: &str) {
        self.heard(Effect::Transcript(text.into()));
    }

    /// The keys that the shortcut `name` has now; empty if it is off, and `usual` where Hyprland doesn't say.
    fn keys(&self, name: &str, usual: &str) -> String {
        let all = self.hyprland().ok().and_then(|h| shortcuts::read(h).ok());
        let Some(all) = all else {
            return usual.replace("Super", super_key::word());
        };
        let keys = all.find(name).map(|one| one.keys()).unwrap_or_default();
        keys.first()
            .map(|k| k.spoken().replace(" + ", "+"))
            .unwrap_or_default()
    }

    /// The person said `text`: a request for the shell to ask, unless it is "stop" or was meant for an
    /// approval.
    fn said(&self, utterance: u32, text: String) {
        let language = self.language(&self.inner());
        // "Stop" that ended what was being said by the key alone is no request either.
        let over_speech = self.inner().over_speech == Some(utterance);
        if words::is_stop(&text, &language) {
            // Where nothing runs, or no longer: a request it is never.
            if !self.stop(|_, _| true) && !over_speech {
                let nothing = "Nothing is running that could be stopped";
                (self.tell)(Event::Missed(Problem::new("nothing-runs", nothing)));
            }
            return;
        }
        let waits = |(_, approvals): &(_, Approvals)| approvals.any_waits();
        if words::is_answer(&text) && self.agent.as_ref().is_some_and(waits) {
            let (approves, denies) = (
                self.keys("approve", "Super+Y"),
                self.keys("deny", "Super+N"),
            );
            let by_hand =
                format!("Approvals are answered by hand: {approves} approves, {denies} doesn't");
            (self.tell)(Event::Missed(Problem::new("by-hand", &by_hand)));
            return;
        }
        if words::is_answer(&text) && self.questions.get().is_some_and(Questions::any_waits) {
            let keys = self.keys("question", "Super+R");
            let press = if keys.is_empty() {
                keys
            } else {
                format!(", or press {keys}")
            };
            let by_hand = format!("The agent's questions are answered by hand: click one{press}");
            (self.tell)(Event::Missed(Problem::new("by-hand", &by_hand)));
            return;
        }
        {
            let mut inner = self.inner();
            let at = inner.places.iter().position(|(n, _)| *n == utterance);
            let place = at.and_then(|at| inner.places.remove(at));
            // The screen was locked as it was made out: what was heard before is forgotten already.
            if inner.is_locked() != Some(false) {
                return;
            }
            inner.heard.push_back(Said {
                at: Instant::now(),
                utterance,
                text: text.clone(),
                place: place.map(|(_, place)| place),
            });
            let over = inner.heard.len().saturating_sub(HEARD);
            inner.heard.drain(..over);
        }
        (self.tell)(Event::Heard { utterance, text });
    }

    /// Stops the requests that run and that `which` picks, as the shell's stop does. False if there are
    /// none.
    fn stop(&self, which: impl Fn(&Inner, u32) -> bool) -> bool {
        let Some((chats, approvals)) = &self.agent else {
            return false;
        };
        let mut running: Vec<u32> = self.running().iter().map(|c| c.request).collect();
        {
            let inner = self.inner();
            running.retain(|request| which(&inner, *request));
        }
        // One that went on from such a request just now is meant, too.
        let next: Vec<u32> = (running.iter())
            .filter_map(|request| chats.messages.just_followed(*request))
            .collect();
        running.extend(next);
        running.dedup();
        running.retain(|request| chats.stop(*request));
        for request in &running {
            // What waits in its chat isn't sent.
            chats.messages.stop(*request);
            approvals.stop(*request);
            if let Some(questions) = self.questions.get() {
                questions.stop(*request);
            }
            let fields = json!({ "request": request, "running": true, "via": "voice" });
            audit::aside("stop", None, fields);
        }
        !running.is_empty()
    }

    /// Downloads the speech model or the voice `id`, and what it needs. Returns the job that `Progress` and
    /// `Done` name. One that was stopped goes on where it was.
    pub fn download(self: &Arc<Voice>, id: &str) -> Result<u32, String> {
        let model = found(id)?;
        let stop = Arc::new(AtomicBool::new(false));
        let job = self.change(|inner| {
            // They have files in common: one at a time.
            if !inner.downloads.is_empty() {
                return Err("another speech model or voice is downloading".to_owned());
            }
            let job = self.next.fetch_add(1, Ordering::Relaxed) + 1;
            let stop = stop.clone();
            let id = model.id.to_owned();
            inner.downloads.insert(job, Download { id, stop });
            Ok(job)
        })?;
        let voice = self.clone();
        let started = thread::Builder::new()
            .name(format!("speech {job}"))
            .spawn(move || {
                let mut last: Option<Instant> = None;
                let pulled = speech::pull(&Hub::new(None), &voice.paths, model.files, &mut |p| {
                    if p.done == p.total || last.is_none_or(|t| t.elapsed() >= PROGRESS_EVERY) {
                        last = Some(Instant::now());
                        let (done, total) = (p.done, p.total);
                        (voice.tell)(Event::Progress { job, done, total });
                    }
                    !stop.load(Ordering::Relaxed)
                });
                voice.change(|inner| inner.downloads.remove(&job));
                voice.settle_guard();
                let (ok, message) = match pulled {
                    Ok(()) => (true, model.id.to_owned()),
                    Err(e) => (false, e.to_string()),
                };
                (voice.tell)(Event::Done { job, ok, message });
            });
        if let Err(e) = started {
            self.change(|inner| inner.downloads.remove(&job));
            return Err(e.to_string());
        }
        Ok(job)
    }

    /// Stops the download `job`; downloading it again goes on from there.
    pub fn cancel_download(&self, job: u32) -> Result<(), String> {
        let inner = self.inner();
        let download = inner
            .downloads
            .get(&job)
            .ok_or_else(|| format!("no download {job} is running"))?;
        download.stop.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// Deletes the speech model or the voice `id` from this computer.
    pub fn remove(&self, id: &str) -> Result<(), String> {
        let model = found(id)?;
        self.change(|inner| {
            if !inner.downloads.is_empty() {
                return Err("a speech model or voice is downloading".to_owned());
            }
            let kept = speech::files_beside(&self.paths, id);
            speech::remove(&self.paths, model.files, &kept).map_err(|e| e.to_string())?;
            if model.is_here(&self.paths) {
                return Err(format!("{} was installed with the system", model.name));
            }
            Ok(())
        })
    }

    /// Follows the microphones and outputs, on threads that end with this.
    pub fn watch(self: &Arc<Voice>) -> std::io::Result<()> {
        let (changed, changes) = mpsc::channel();
        thread::Builder::new()
            .name("sound devices".into())
            .spawn(move || {
                loop {
                    let watched = audio::watch(|| changed.send(()).is_ok());
                    // It went away, or isn't there yet; or nobody asks any more.
                    if watched.is_ok() || changed.send(()).is_err() {
                        return;
                    }
                    thread::sleep(RETRY);
                }
            })?;
        let voice = Arc::downgrade(self);
        thread::Builder::new()
            .name("sound devices listed".into())
            .spawn(move || follow(&voice, &changes))?;
        Ok(())
    }
}

/// Lists the devices again whenever `changes` have settled.
fn follow(voice: &Weak<Voice>, changes: &mpsc::Receiver<()>) {
    while changes.recv().is_ok() {
        loop {
            match changes.recv_timeout(SETTLED) {
                Ok(()) => {}
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        let devices = audio::devices();
        let Some(voice) = voice.upgrade() else {
            return;
        };
        voice.change(|inner| inner.devices = devices);
        voice.settle_guard();
    }
}

/// The speech model or the voice named `id`.
fn found(id: &str) -> Result<&'static SpeechModel, String> {
    let known = speech::model(id).or_else(|| speech::voice(id));
    known.ok_or_else(|| format!("no speech model or voice is named {id:?}"))
}

const NO_MODEL: &str = "There is no speech model yet";

/// The codes of [`may_open`].
const SHUT: [&str; 3] = ["off", "locked", "no-sign"];

/// Why the microphone may not be open, whether it could or not: people want it shut, or wouldn't see
/// that it is open.
fn may_open(settings: &Settings, locked: Option<bool>, sign: bool) -> Option<Problem> {
    let (code, words) = if !settings.on {
        ("off", "Voice is off")
    } else if locked == Some(true) {
        (
            "locked",
            "The microphone stays shut while the screen is locked",
        )
    } else if !sign {
        (
            "no-sign",
            "The microphone stays shut while skyarch's shell doesn't run, which shows when it is open",
        )
    } else if locked.is_none() {
        (
            "locked",
            "The microphone stays shut: Hyprland doesn't tell whether the screen is locked",
        )
    } else {
        return None;
    };
    Some(Problem::new(code, words))
}

/// Why nothing can be heard with the microphone `chosen`; none if it can.
fn hearing_problem(
    devices: &Result<Devices, AudioError>,
    model: Option<&SpeechModel>,
    chosen: Option<&str>,
) -> Problem {
    if !cfg!(feature = "speech") {
        return Problem::new(
            "no-recognition",
            "This build of skyarch has no speech recognition",
        );
    }
    let devices = match devices {
        Ok(devices) => devices,
        Err(e) => return hearing::problem(e),
    };
    match in_use(&devices.microphones, chosen) {
        None => Problem::new("no-microphone", "There is no microphone"),
        Some(m) if m.muted => Problem::new("muted", format!("The microphone is muted: {}", m.name)),
        Some(_) if model.is_none() => Problem::new("no-model", NO_MODEL),
        Some(_) => Problem::default(),
    }
}

/// The device used: the one chosen if it is there, else the default, else any.
fn in_use<'a>(devices: &'a [Device], chosen: Option<&str>) -> Option<&'a Device> {
    devices
        .iter()
        .find(|d| Some(d.id.as_str()) == chosen)
        .or_else(|| devices.iter().find(|d| d.default))
        .or_else(|| devices.first())
}

fn listed(devices: &[Device], chosen: Option<&str>) -> String {
    let used = in_use(devices, chosen);
    let list: Value = devices
        .iter()
        .map(|d| {
            json!({
                "id": d.id,
                "name": d.name,
                "default": d.default,
                "muted": d.muted,
                "bluetooth": d.bluetooth,
                "chosen": Some(d.id.as_str()) == chosen,
                "used": used == Some(d),
            })
        })
        .collect();
    list.to_string()
}

/// The settings as the bus has them, with the language that is heard now, and the keys, which are kept
/// with the keyboard's.
fn shown_settings(settings: &Settings, model: Option<&SpeechModel>, inner: &Inner) -> Value {
    let mut shown = json!(settings);
    shown["talk_key"] = json!(inner.talk_key.to_string());
    let dictation = talk_key::dictates(&inner.dictation_key);
    shown["dictation_key"] = json!(dictation.map(TalkKey::to_string).unwrap_or_default());
    shown["language_used"] = json!(language(settings, model));
    shown
}

/// The language listened for: the one chosen, else the system's, but for a model that knows only
/// one.
fn language(settings: &Settings, model: Option<&SpeechModel>) -> String {
    match model {
        Some(SpeechModel {
            languages: [only], ..
        }) => (*only).to_owned(),
        _ => settings.language.clone().unwrap_or_else(system_language),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, default: bool, muted: bool) -> Device {
        Device {
            id: id.into(),
            name: id.to_uppercase(),
            default,
            muted,
            bluetooth: false,
        }
    }

    fn with(microphones: Vec<Device>) -> Result<Devices, AudioError> {
        Ok(Devices {
            microphones,
            outputs: Vec::new(),
        })
    }

    #[test]
    fn a_microphone_unplugged_gives_way_to_the_default() {
        let there = [device("a", false, false), device("b", true, false)];
        assert_eq!(in_use(&there, Some("a")).unwrap().id, "a");
        assert_eq!(in_use(&there, Some("gone")).unwrap().id, "b");
        assert_eq!(in_use(&there[..1], None).unwrap().id, "a");
        assert_eq!(in_use(&[], Some("a")), None);
    }

    #[test]
    fn says_why_nothing_is_heard() {
        let model = speech::model("base");
        let code = |devices, model| {
            let problem = hearing_problem(&devices, model, None);
            assert_eq!(problem.is_none(), problem.words.is_empty());
            problem.code
        };
        if cfg!(feature = "speech") {
            let gone = Err(AudioError::NoServer("gone".into()));
            assert_eq!(code(gone, model), "no-sound");
            assert_eq!(code(with(vec![]), model), "no-microphone");
            let muted = with(vec![device("a", true, true)]);
            assert_eq!(code(muted, model), "muted");
            let there = with(vec![device("a", true, false)]);
            assert_eq!(code(there.clone(), None), "no-model");
            assert_eq!(code(there, model), "");
        } else {
            assert_eq!(code(with(vec![]), model), "no-recognition");
        }
    }

    #[test]
    fn the_microphone_opens_only_where_people_see_that_it_is() {
        let settings = Settings::default();
        let code = |settings: &Settings, locked, sign| {
            may_open(settings, locked, sign).map_or("", |problem| problem.code)
        };
        assert_eq!(code(&settings, Some(false), true), "");
        assert_eq!(code(&settings, Some(true), true), "locked");
        assert_eq!(code(&settings, None, true), "locked");
        assert_eq!(code(&settings, Some(false), false), "no-sign");
        let off = Settings {
            on: false,
            ..settings
        };
        assert_eq!(code(&off, Some(false), true), "off");
    }

    #[test]
    fn the_microphone_shuts_on_the_lock_screen_and_without_a_shell() {
        let (voice, _chats, told) = heard_by_a_test("shut");
        let cancelled = || {
            let mut inputs = told.try_iter();
            inputs.any(|m| matches!(m, Message::Input(Input::Cancel)))
        };
        voice.shows_sign(":1.7");
        voice.locks(Some(false));
        let _ = cancelled();
        voice.locks(Some(true));
        assert!(cancelled() && voice.shown().hearing_problem.code == "locked");
        assert!(voice.start().is_err() && voice.test(None).is_err());
        assert!(voice.engine().is_err_and(|p| p.code == "locked"));
        voice.locks(Some(false));
        assert!(!cancelled());
        // Asked for, and not drawn yet; or given up.
        voice.is_locking(true);
        assert!(cancelled() && voice.engine().is_err_and(|p| p.code == "locked"));
        voice.is_locking(false);
        assert!(!cancelled() && voice.shown().hearing_problem.code != "locked");
        voice.is_locking(true);
        voice.locks(Some(true));
        voice.is_locking(true);
        voice.locks(Some(false));
        assert_ne!(voice.shown().hearing_problem.code, "locked");
        // More than one of them.
        let _ = told.try_iter().count();
        voice.shows_sign(":1.8");
        voice.sign_gone(":1.7");
        assert!(!cancelled());
        voice.sign_gone(":1.8");
        assert!(cancelled() && voice.shown().hearing_problem.code == "no-sign");
        assert!(voice.start().is_err() && voice.engine().is_err());
    }

    #[test]
    fn a_setting_is_kept_and_told_once() {
        let folder = std::env::temp_dir().join(format!("skyarch-voice1-{}", std::process::id()));
        let paths = Paths::under(&folder);
        let (tell, told) = mpsc::channel();
        let voice = Voice::new(paths.clone(), None, move |event| {
            let _ = tell.send(event);
        });
        voice.set("on", "false").unwrap();
        assert_eq!(voice.shown().state, "off");
        assert!(matches!(told.try_recv(), Ok(Event::Changed(before)) if before.state != "off"));
        voice.set("on", "false").unwrap();
        assert!(voice.set("speed", "fast").is_err());
        assert!(told.try_recv().is_err());
        assert!(!Voice::new(paths, None, |_| ()).inner().settings.on);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    #[ignore = "downloads the smallest speech model, 60 MB"]
    fn a_download_stops_and_goes_on() {
        let folder = std::env::temp_dir().join(format!("skyarch-pull-{}", std::process::id()));
        let paths = Paths::under(&folder);
        let (tell, told) = mpsc::channel();
        let voice = Arc::new(Voice::new(paths.clone(), None, move |event| {
            let _ = tell.send(event);
        }));
        let part = paths.downloads.join("speech/ggml-base-q5_1.bin.part");

        let job = voice.download("base").unwrap();
        assert!(voice.download("small").is_err());
        assert!(voice.shown().models.contains(&format!("\"job\":{job}")));
        loop {
            match told.recv().unwrap() {
                Event::Progress { .. } => voice.cancel_download(job).unwrap_or(()),
                Event::Done { ok, message, .. } => break assert!(!ok, "{message}"),
                _ => {}
            }
        }
        let had = std::fs::metadata(&part).unwrap().len();
        assert!(had > 0 && had < 59_707_625);
        assert!(!speech::model("base").unwrap().is_here(&paths));

        let again = voice.download("base").unwrap();
        let mut first = None;
        loop {
            match told.recv().unwrap() {
                Event::Progress { done, .. } => {
                    first.get_or_insert(done);
                }
                Event::Done { job, ok, message } => {
                    break assert!(ok && job == again, "{message}");
                }
                _ => {}
            }
        }
        println!("stopped at {had} bytes, went on to {first:?} first");
        assert!(first.unwrap() > had);
        assert!(speech::model("base").unwrap().is_here(&paths) && !part.exists());
        voice.remove("base").unwrap();
        assert_eq!(speech::active(&paths, None), None);
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// Voice whose ears are this test's, with an agent that runs nothing yet.
    fn heard_by_a_test(name: &str) -> (Voice, Arc<Chats>, mpsc::Receiver<Message>) {
        let folder = std::env::temp_dir().join(format!("skyarch-{name}-{}", std::process::id()));
        let chats = Arc::new(Chats::default());
        let agent = Some((chats.clone(), Approvals::new(chats.clone())));
        let voice = Voice::new(Paths::under(&folder), agent, |_| {});
        let (ears, told) = mpsc::channel();
        let _ = voice.ears.set(ears);
        voice.inner().shown.hearing_problem = Problem::default();
        voice.inner().locked = Some(false);
        (voice, chats, told)
    }

    /// Whether the ears were told to listen for "stop", if they were told anything.
    fn guards(told: &mpsc::Receiver<Message>) -> Option<bool> {
        told.try_iter().last().map(|message| match message {
            Message::Input(Input::Guard(until)) => until.is_some(),
            other => panic!("{other:?}"),
        })
    }

    #[test]
    fn stop_is_listened_for_while_a_spoken_request_works() {
        let (voice, chats, told) = heard_by_a_test("guard");
        chats.begin(1, Some("a"), (1, "1"), "typed");
        voice.settle_guard();
        assert_eq!(guards(&told), None);
        voice.was_spoken(2);
        chats.begin(2, Some("b"), (1, "1"), "spoken");
        voice.settle_guard();
        assert_eq!(guards(&told), Some(true));
        // It waits for the person's hand, for as long as they take.
        chats.state(2, State::Asking);
        voice.settle_guard();
        assert_eq!(guards(&told), Some(false));
        chats.state(2, State::Acting);
        voice.settle_guard();
        assert_eq!(guards(&told), Some(true));
        // Long at it already.
        let early = Instant::now().checked_sub(STOP_FOR).unwrap();
        voice.inner().began.insert(2, early);
        voice.settle_guard();
        assert_eq!(guards(&told), Some(false));
        voice.was_spoken(3);
        chats.begin(3, Some("c"), (1, "1"), "spoken too");
        voice.settle_guard();
        assert_eq!(guards(&told), Some(true));
        voice.chat_closed("c");
        assert_eq!(guards(&told), Some(false));
        voice.was_spoken(4);
        chats.begin(4, Some("d"), (1, "1"), "spoken as well");
        voice.settle_guard();
        assert_eq!(guards(&told), Some(true));
        // The screens go off, and with them the sign: not for what runs then, but its answer is still said.
        voice.is_dark();
        voice.settle_guard();
        assert_eq!(guards(&told), Some(false));
        voice.inner().settings.speak = When::Spoken;
        assert!(voice.inner().speaks_of(4));
    }

    #[test]
    fn stop_is_listened_for_with_the_microphone_in_use_but_no_headset() {
        let (voice, chats, told) = heard_by_a_test("headset");
        let plug = |microphone: Device| {
            voice.inner().devices = with(vec![microphone]);
            voice.settle_guard();
        };
        voice.was_spoken(1);
        chats.begin(1, Some("a"), (1, "1"), "spoken");
        plug(device("a", true, false));
        assert_eq!(guards(&told), Some(true));
        // Another one: shut, and opened again.
        plug(device("b", true, false));
        assert_eq!(
            (told.try_iter().next().is_some(), guards(&told)),
            (true, Some(true))
        );
        let headset = Device {
            bluetooth: true,
            ..device("bluez_input.1", true, false)
        };
        plug(headset);
        assert_eq!(guards(&told), Some(false));
        voice.inner().settings.stop = When::Always;
        voice.settle_guard();
        assert_eq!(guards(&told), Some(true));
    }

    #[test]
    fn a_stop_said_aloud_sends_nothing_that_waits_in_the_chat() {
        use crate::messages::{Message, Sent, When as Read};
        let (voice, chats, _told) = heard_by_a_test("messages");
        let message = |number| Message {
            number,
            chat: "a".into(),
            text: "in blue".into(),
            attached: Vec::new(),
            skills: Vec::new(),
            peer: audit::Peer {
                pid: std::process::id(),
                exe: None,
            },
            choice: None,
            spoken: Some(crate::messages::Spoken::default()),
        };
        chats.messages.begins(1, "a", &None);
        chats.begin(1, Some("a"), (1, "1"), "typed");
        assert_eq!(chats.messages.send(message(2)), Ok(Sent::Waits(Read::End)));
        // What was typed is as if it was spoken, once its agent has read what was.
        voice.heard(Effect::Stop);
        assert!(!chats.stopping(1));
        voice.goes_on(1);
        voice.heard(Effect::Stop);
        assert!(chats.stopping(1));
        assert_eq!(chats.messages.over(1), crate::messages::Over::default());
    }

    #[test]
    fn stop_without_the_key_stops_only_what_was_spoken() {
        let (voice, chats, _told) = heard_by_a_test("spoken");
        voice.was_spoken(2);
        chats.begin(1, Some("a"), (1, "1"), "typed");
        chats.begin(2, Some("b"), (1, "1"), "spoken");
        voice.heard(Effect::Stop);
        assert!(chats.stopping(2) && !chats.stopping(1));
        // With the key it is the person, and stops everything.
        voice.said(1, "Stop!".into());
        assert!(chats.stopping(1));
    }

    #[test]
    fn a_request_keeps_where_the_person_was_when_they_began_it() {
        let (voice, _chats, _told) = heard_by_a_test("place");
        voice.heard(Effect::Began(4));
        assert_eq!(voice.shown().utterance, 4);
        // As the compositor would have said.
        voice.inner().places.push_back((4, Place::default()));
        voice.heard(Effect::Began(5));
        voice.said(5, "Here.".into());
        voice.said(4, "There.".into());
        let (text, place) = voice.take_heard(4).unwrap();
        assert!(text == "There." && place.is_some());
        assert!(voice.take_heard(5).unwrap().1.is_none());
    }

    #[test]
    fn a_test_is_told_to_who_began_it() {
        let folder = std::env::temp_dir().join(format!("skyarch-tested-{}", std::process::id()));
        let (tell, told) = mpsc::channel();
        let voice = Voice::new(Paths::under(&folder), None, move |event| {
            let _ = tell.send(event);
        });
        let who = |n| Some(format!(":1.{n}"));
        voice.inner().tests = VecDeque::from([(1, who(7)), (2, who(8))]);
        for (number, by) in [(2, who(8)), (1, who(7)), (1, None)] {
            voice.heard(Effect::Tested(number, Ok("One.".into())));
            let text = String::from("One.");
            let tested = Event::Tested {
                number,
                by,
                ok: true,
                text,
            };
            assert_eq!(told.try_recv().unwrap(), tested);
        }
    }

    #[test]
    fn a_question_of_the_agents_isnt_answered_by_voice() {
        let folder = std::env::temp_dir().join(format!("skyarch-asked-{}", std::process::id()));
        let chats = Arc::new(Chats::default());
        let agent = Some((chats.clone(), Approvals::new(chats.clone())));
        let (tell, told) = mpsc::channel();
        let voice = Voice::new(Paths::under(&folder), agent, move |event| {
            let _ = tell.send(event);
        });
        voice.inner().locked = Some(false);
        let questions = Questions::new(chats.clone());
        voice.asks_with(questions.clone());
        chats.begin(1, Some("a"), (1, "1"), "make a poster");
        let asking = {
            let questions = questions.clone();
            let question = skyarch_tools::control::Question {
                question: "Blue?".into(),
                text: true,
                ..Default::default()
            };
            thread::spawn(move || questions.ask(1, &[question], &|| false))
        };
        while !questions.any_waits() {
            thread::sleep(Duration::from_millis(5));
        }
        let _ = told.try_iter().count();
        voice.said(1, "Yes.".into());
        assert!(matches!(
            told.try_recv(),
            Ok(Event::Missed(Problem {
                code: "by-hand",
                ..
            }))
        ));
        assert!(questions.any_waits() && voice.take_heard(1).is_none());
        // Anything else is a request of its own, and "stop" ends the wait.
        voice.said(2, "Open Firefox.".into());
        assert_eq!(voice.take_heard(2).unwrap().0, "Open Firefox.");
        voice.said(3, "Stop.".into());
        let ended = asking.join().unwrap();
        assert_eq!(ended.outcome, crate::questions::Outcome::Stopped);
    }

    #[test]
    fn what_was_said_is_forgotten_soon() {
        let (voice, _chats, _told) = heard_by_a_test("forget");
        voice.heard(Effect::Transcript("Open the letter.".into()));
        voice.said(1, "Open the letter.".into());
        let now = Instant::now();
        assert!(voice.forget_heard(now));
        assert_eq!(voice.shown().transcript, "Open the letter.");
        assert!(!voice.forget_heard(now + HEARD_FOR));
        assert!(voice.shown().transcript.is_empty() && voice.take_heard(1).is_none());
        // Dropped by the person.
        voice.said(2, "Send it.".into());
        voice.cancel();
        assert!(voice.take_heard(2).is_none());
    }

    #[test]
    fn what_is_dictated_goes_to_the_writer_alone() {
        let (voice, chats, _told) = heard_by_a_test("dictated");
        let (writer, orders) = mpsc::channel();
        let _ = voice.writer.set(writer);
        chats.begin(1, Some("a"), (1, "1"), "tidy up");
        voice.heard(Effect::Dictates(3));
        voice.dictates_into(3, "Writer");
        assert_eq!(voice.shown().dictating, "Writer");
        voice.heard(Effect::Transcript("Stop.".into()));
        voice.heard(Effect::Dictated(3, "Stop.".into(), false));
        // It is no word to the agent, nor a request.
        assert!(!chats.stopping(1) && voice.take_heard(3).is_none());
        assert!(matches!(
            orders.try_iter().collect::<Vec<_>>()[..],
            [
                dictation::Order::Begin(3, None),
                dictation::Order::Write(3, _, false)
            ]
        ));
        assert!(voice.wants_dictation(3));
        voice.dictated(3, "Stop.");
        let shown = voice.shown();
        assert!(shown.dictating.is_empty() && shown.transcript.is_empty());
    }

    #[test]
    fn what_is_dictated_is_dropped_with_the_rest_and_as_the_screen_is_locked() {
        let folder = std::env::temp_dir().join(format!("skyarch-kept-{}", std::process::id()));
        let (tell, told) = mpsc::channel();
        let voice = Voice::new(Paths::under(&folder), None, move |event| {
            let _ = tell.send(event);
        });
        voice.inner().locked = Some(false);
        let kept = || {
            let mut events = told.try_iter();
            events.find_map(|event| match event {
                Event::Kept { text, .. } => Some(text),
                _ => None,
            })
        };
        voice.heard(Effect::Dictates(1));
        voice.heard(Effect::Dictates(2));
        // The first is still being typed as the next is said.
        assert!(voice.wants_dictation(1) && voice.wants_dictation(2));
        voice.keeps("Dear all,", "The keyboard was somewhere else by then.");
        assert_eq!(kept().unwrap(), "Dear all,");
        voice.cancel();
        assert!(!voice.wants_dictation(1) && !voice.wants_dictation(2));
        assert_eq!(kept().unwrap(), "");
        voice.cancel();
        assert_eq!(kept(), None);
        voice.heard(Effect::Dictates(3));
        voice.dictates_into(2, "Another");
        assert!(voice.shown().dictating.is_empty());
        voice.keeps("And so on.", "");
        let _ = kept();
        voice.locks(Some(true));
        assert!(!voice.wants_dictation(3));
        assert_eq!(kept().unwrap(), "");
    }

    #[test]
    fn stop_said_stops_what_runs() {
        let folder = std::env::temp_dir().join(format!("skyarch-stop-{}", std::process::id()));
        let chats = Arc::new(Chats::default());
        let approvals = Approvals::new(chats.clone());
        let (tell, told) = mpsc::channel();
        let agent = Some((chats.clone(), approvals));
        let voice = Voice::new(Paths::under(&folder), agent, move |event| {
            let _ = tell.send(event);
        });
        voice.inner().locked = Some(false);
        // Nothing runs: no request all the same, and the person is told.
        let nothing_runs = || {
            let told: Vec<Event> = told.try_iter().collect();
            matches!(&told[..], [Event::Missed(why)] if why.code == "nothing-runs")
        };
        voice.said(1, "Stop.".into());
        assert!(nothing_runs() && voice.take_heard(1).is_none());
        voice.said(1, "Open Firefox.".into());
        voice.heard(Effect::Transcript("Open Firefox.".into()));
        assert_eq!(voice.take_heard(1).unwrap().0, "Open Firefox.");
        assert!(voice.shown().transcript.is_empty());
        assert!(voice.take_heard(1).is_none());
        let _ = told.try_iter().count();
        // Said four times while a request takes its time to end, and once more just after it has.
        chats.begin(6, Some("a"), (1, "1"), "open the settings");
        for utterance in 20..24 {
            voice.said(utterance, "Stop.".into());
            assert!(chats.stopping(6) && voice.take_heard(utterance).is_none());
        }
        assert!(told.try_iter().next().is_none());
        chats.finish(6, &Err(crate::chats::Stopped::by_person()));
        voice.said(24, "Stop!".into());
        assert!(nothing_runs() && voice.take_heard(24).is_none());

        chats.begin(7, Some("a"), (1, "1"), "tidy up");
        chats.begin(8, Some("b"), (2, "2"), "write a letter");
        voice.said(2, "Stop!".into());
        assert!(chats.stopping(7) && chats.stopping(8));
        assert!(told.try_recv().is_err() && voice.take_heard(2).is_none());
        // A request with the word in it is one.
        voice.said(3, "Stop the music at ten.".into());
        assert!(matches!(
            told.try_recv(),
            Ok(Event::Heard { utterance: 3, .. })
        ));

        // Made out only once the screen was locked, or nobody knows: "stop" stops, and nothing is asked.
        for (locked, locking, request) in [
            (Some(true), false, 9),
            (None, false, 10),
            (Some(false), true, 11),
        ] {
            voice.inner().locked = locked;
            voice.inner().locking = locking;
            voice.said(request, "Open Firefox.".into());
            assert!(told.try_recv().is_err() && voice.take_heard(request).is_none());
            chats.begin(request, Some("c"), (1, "1"), "goes on");
            voice.said(request, "Stop.".into());
            assert!(chats.stopping(request));
        }
    }

    #[test]
    fn a_model_for_english_hears_english() {
        let settings = Settings {
            language: Some("de".into()),
            ..Settings::default()
        };
        assert_eq!(language(&settings, speech::model("base-en")), "en");
        assert_eq!(language(&settings, speech::model("base")), "de");
    }
}
