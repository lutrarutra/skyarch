//! The thread that speaks: one voice at a time, over all chats. It says what it is given in turn,
//! through an engine that it loads when something is about to be said and lets go after a while.
//!
//! What it says is not to be heard as the person's. Holding the talk key silences it at once, and so
//! does everything else that listens. For "stop", without the key, the microphone is open while it
//! speaks; then a person is told from its own words by what is played (skyarch-voice's `echo`).

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};

use skyarch_models::Paths;
use skyarch_models::speech::SpeechModel;
use skyarch_voice::audio::{self, AudioError, Speaker};
use skyarch_voice::speak::Speaks;
use skyarch_voice::stretch::Stretch;

use super::engines::{self, Part};
use super::{Problem, Voice};

/// How long the engine stays in memory after it last spoke (about 0.3 GB).
const KEEP: Duration = Duration::from_secs(300);
/// How long what is to be said waits while the person speaks, and then how old it may be at most:
/// an answer that comes much later is about something else by then.
const PATIENCE: Duration = Duration::from_secs(30);
const LOOK: Duration = Duration::from_millis(100);
/// How often it is told how loud it speaks.
const METER: Duration = Duration::from_millis(33);

/// What the mouth is asked to do.
#[derive(Debug)]
pub enum Order {
    /// Something will be said soon.
    Warm,
    Say(Words),
    /// The engine is let go of now, not after a while.
    Free,
}

/// Something to say.
#[derive(Debug, Clone, PartialEq)]
pub struct Words {
    pub text: String,
    pub since: Instant,
    /// Which silence it came after: what was given before the latest isn't said.
    pub silence: u64,
    /// The voice, if not the one that is chosen; and how fast.
    pub voice: Option<&'static SpeechModel>,
    pub speed: Option<f64>,
    /// The request it is about.
    pub request: Option<u32>,
    /// The chat that is in.
    pub chat: Option<String>,
}

/// Silences an [`Output`] at once, from another thread.
pub trait Hush: Send {
    /// For good.
    fn quiet(&self);
    /// For a moment, or no longer.
    fn hold(&self, held: bool);
}

pub type Silencer = Box<dyn Hush>;

impl Hush for audio::Silencer {
    fn quiet(&self) {
        audio::Silencer::quiet(self);
    }

    fn hold(&self, held: bool) {
        audio::Silencer::hold(self, held);
    }
}

/// Where the sound goes.
pub trait Output {
    /// False when no more is wanted.
    fn play(&self, sound: &[f32]) -> bool;
    /// Waits until all of it was heard.
    fn finish(self: Box<Self>) -> bool;
    fn silencer(&self) -> Silencer;
    /// Tells how loud what is heard now is.
    fn loudness(&self) -> Loudness;
}

pub type Loudness = Box<dyn Fn() -> f64 + Send>;

impl Output for Speaker {
    fn play(&self, sound: &[f32]) -> bool {
        Speaker::play(self, sound)
    }

    fn finish(self: Box<Self>) -> bool {
        Speaker::finish(*self)
    }

    fn silencer(&self) -> Silencer {
        Box::new(Speaker::silencer(self))
    }

    fn loudness(&self) -> Loudness {
        Box::new(Speaker::loudness(self))
    }
}

/// What it speaks with, which a test has others of.
pub trait Tools: Send {
    fn engine(&self, voice: &SpeechModel, paths: &Paths) -> Result<Box<dyn Speaks>, String>;
    /// The output of this name, for so many samples a second.
    fn output(&self, name: &str, rate: u32) -> Result<Box<dyn Output>, AudioError>;
}

/// Those of this computer.
pub struct Real;

impl Tools for Real {
    fn engine(&self, voice: &SpeechModel, paths: &Paths) -> Result<Box<dyn Speaks>, String> {
        engine::load(voice, paths)
    }

    fn output(&self, name: &str, rate: u32) -> Result<Box<dyn Output>, AudioError> {
        Ok(Box::new(Speaker::open(Some(name), rate, "Speaking")?))
    }
}

/// Starts the thread. What is sent to the returned sender is done.
pub fn start(voice: &Arc<Voice>, tools: Box<dyn Tools>) -> io::Result<Sender<Order>> {
    let (sender, orders) = mpsc::channel();
    let voice = Arc::downgrade(voice);
    thread::Builder::new().name("mouth".into()).spawn(move || {
        let mut mouth = Mouth {
            voice,
            tools,
            loaded: None,
        };
        // A fault in the engine costs what was being said, no more.
        while catch_unwind(AssertUnwindSafe(|| mouth.run(&orders))).is_err() {
            mouth.free();
            if let Some(voice) = mouth.voice.upgrade() {
                voice.spoke();
                voice.cant_say(Problem::new(
                    "failed",
                    "Speaking stopped at a fault of its own",
                ));
            }
        }
    })?;
    Ok(sender)
}

/// Tells how loud it speaks, many times a second, until it is dropped.
struct Meter(Arc<()>);

impl Meter {
    /// None without a thread for it: then the waves stay flat.
    fn start(voice: &Arc<Voice>, loudness: Loudness) -> Option<Meter> {
        let meter = Meter(Arc::new(()));
        let (runs, voice) = (Arc::downgrade(&meter.0), Arc::downgrade(voice));
        let tells = move || {
            while runs.strong_count() > 0
                && let Some(voice) = voice.upgrade()
            {
                voice.is_loud(loudness());
                drop(voice);
                thread::sleep(METER);
            }
        };
        let started = thread::Builder::new().name("loudness".into()).spawn(tells);
        started.ok().map(|_| meter)
    }
}

struct Mouth {
    voice: Weak<Voice>,
    tools: Box<dyn Tools>,
    /// The engine, with the voice of this ID.
    loaded: Option<(&'static str, Box<dyn Speaks>)>,
}

impl Mouth {
    fn run(&mut self, orders: &Receiver<Order>) {
        loop {
            let order = if self.loaded.is_some() {
                engines::rests(Part::Speaking, KEEP);
                match orders.recv_timeout(KEEP) {
                    Ok(order) => order,
                    Err(RecvTimeoutError::Timeout) => {
                        self.free();
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            } else {
                match orders.recv() {
                    Ok(order) => order,
                    Err(_) => return,
                }
            };
            let Some(voice) = self.voice.upgrade() else {
                return;
            };
            match order {
                Order::Warm => {
                    if let Some(speaks) = voice.speaks_with() {
                        let _ = self.engine(&voice, speaks);
                    }
                }
                Order::Free => self.free(),
                Order::Say(words) => {
                    let said = self.say(&voice, &words);
                    voice.spoke();
                    if let Err(why) = said {
                        voice.cant_say(why);
                    }
                }
            }
        }
    }

    fn free(&mut self) {
        engines::frees(Part::Speaking, || self.loaded = None);
    }

    fn engine(
        &mut self,
        voice: &Voice,
        with: &'static SpeechModel,
    ) -> Result<&mut Box<dyn Speaks>, Problem> {
        if self.loaded.as_ref().is_none_or(|(id, _)| *id != with.id) {
            // Not two at a time.
            self.free();
            let load = || self.tools.engine(with, &voice.paths);
            let engine = engines::loads(Part::Speaking, with.name, with.size(), load);
            self.loaded = Some((with.id, engine.map_err(|e| Problem::new("failed", e))?));
        }
        let (_, engine) = self.loaded.as_mut().expect("it was loaded above");
        Ok(engine)
    }

    fn say(&mut self, voice: &Arc<Voice>, words: &Words) -> Result<(), Problem> {
        while voice.listens() {
            if words.since.elapsed() > PATIENCE {
                return Ok(());
            }
            thread::sleep(LOOK);
        }
        let wanted = || voice.wants(words);
        let old = words.since.elapsed() > 2 * PATIENCE;
        let Some(with) = words.voice.or_else(|| voice.speaks_with()) else {
            return Ok(());
        };
        if old || !wanted() {
            return Ok(());
        }
        self.engine(voice, with)?;
        voice.look_for_lock();
        let Some(output) = voice.will_speak(words) else {
            return Ok(());
        };
        voice.follow_locking();
        // The person began to speak meanwhile.
        if voice.listens() {
            return Ok(());
        }
        let (_, engine) = self.loaded.as_mut().expect("it was loaded above");
        let rate = engine.rate();
        let mut stretch = Stretch::new(rate, words.speed.unwrap_or_else(|| voice.speed()));
        let mut speaker: Option<Box<dyn Output>> = None;
        let mut meter = None;
        let mut failed = None;
        // Opened with the first sound at hand, so that none is waited for with it open.
        let tools = &*self.tools;
        let mut play = |sound: &[f32]| {
            if !wanted() {
                return false;
            }
            if speaker.is_none() {
                match tools.output(&output, rate) {
                    Ok(opened) => {
                        voice.silenced_by(Some(opened.silencer()));
                        meter = Meter::start(voice, opened.loudness());
                        speaker = Some(opened);
                    }
                    Err(e) => {
                        failed = Some(super::hearing::problem(&e));
                        return false;
                    }
                }
            }
            // Silenced while it was opened: nobody had what silences it then.
            wanted() && speaker.as_ref().is_some_and(|s| s.play(sound))
        };
        let said = engines::uses(Part::Speaking, || {
            engine.say(&words.text, &mut |sound| {
                let sound = stretch.push(sound);
                sound.is_empty() || play(&sound)
            })
        });
        let rest = stretch.finish();
        if said.is_ok() && !rest.is_empty() {
            play(&rest);
        }
        if let Some(speaker) = speaker
            && wanted()
        {
            speaker.finish();
        }
        drop(meter);
        voice.silenced_by(None);
        match (failed, said) {
            (Some(problem), _) => Err(problem),
            (None, Err(e)) => Err(Problem::new("failed", e.to_string())),
            (None, Ok(())) => Ok(()),
        }
    }
}

#[cfg(feature = "speech")]
mod engine {
    use std::path::PathBuf;

    use skyarch_models::Paths;
    use skyarch_models::speech::{SpeechFile, SpeechModel};
    use skyarch_voice::phonon::{Files, Phonon};
    use skyarch_voice::speak::Speaks;

    pub fn load(voice: &SpeechModel, paths: &Paths) -> Result<Box<dyn Speaks>, String> {
        let find = |file: &SpeechFile| -> Result<PathBuf, String> {
            let missing = || format!("{} isn't here any more", voice.name);
            file.find(paths).ok_or_else(missing)
        };
        // Every voice there is is one of Phonon's. Another engine's are told apart here.
        let [own, weights, config, words] = voice.files else {
            return Err(format!("nothing here can speak with {}", voice.name));
        };
        let files = Files {
            voice: find(own)?,
            weights: find(weights)?,
            config: find(config)?,
            words: find(words)?,
        };
        match Phonon::load(&files) {
            Ok(phonon) => Ok(Box::new(phonon)),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// Built without speech: [`super::speaking_problem`] says so before any of this is asked.
#[cfg(not(feature = "speech"))]
mod engine {
    use skyarch_models::Paths;
    use skyarch_models::speech::SpeechModel;
    use skyarch_voice::speak::Speaks;

    pub fn load(_: &SpeechModel, _: &Paths) -> Result<Box<dyn Speaks>, String> {
        Err("this build of skyarch can't speak".into())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use serde_json::json;
    use skyarch_models::speech;
    use skyarch_voice::audio::{Device, Devices};
    use skyarch_voice::speak::SpeakError;

    #[cfg(feature = "speech")]
    use super::super::ears::Watch;
    use super::super::ears::{Doing, Effect, Input};
    use super::super::hearing::Message;
    use super::*;
    use crate::approvals::Approvals;
    use crate::chats::{Chats, Stopped};

    /// Takes ten milliseconds for each word, with sound of 0.1 s.
    struct Engine;

    impl Speaks for Engine {
        fn rate(&self) -> u32 {
            1000
        }

        fn say(
            &mut self,
            text: &str,
            sound: &mut dyn FnMut(&[f32]) -> bool,
        ) -> Result<(), SpeakError> {
            assert!(!text.contains("panic"), "a fault, for the test");
            for _ in text.split(' ') {
                thread::sleep(Duration::from_millis(10));
                if !sound(&[0.5; 100]) {
                    return Ok(());
                }
            }
            Ok(())
        }
    }

    /// What was played, and through what.
    #[derive(Default)]
    struct Heard {
        outputs: Mutex<Vec<String>>,
        samples: AtomicUsize,
        quiet: AtomicBool,
        held: AtomicBool,
    }

    struct Output(Arc<Heard>);

    impl super::Output for Output {
        fn play(&self, sound: &[f32]) -> bool {
            self.0.samples.fetch_add(sound.len(), Ordering::SeqCst);
            !self.0.quiet.load(Ordering::SeqCst)
        }

        fn finish(self: Box<Self>) -> bool {
            true
        }

        fn silencer(&self) -> Silencer {
            Box::new(Quieter(self.0.clone()))
        }
        fn loudness(&self) -> super::Loudness {
            Box::new(|| 0.5)
        }
    }

    struct Quieter(Arc<Heard>);

    impl Hush for Quieter {
        fn quiet(&self) {
            self.0.quiet.store(true, Ordering::SeqCst);
        }

        fn hold(&self, held: bool) {
            self.0.held.store(held, Ordering::SeqCst);
        }
    }

    struct Fake(Arc<Heard>);

    impl Tools for Fake {
        fn engine(&self, _: &SpeechModel, _: &Paths) -> Result<Box<dyn Speaks>, String> {
            Ok(Box::new(Engine))
        }

        fn output(&self, name: &str, _: u32) -> Result<Box<dyn super::Output>, AudioError> {
            self.0.outputs.lock().unwrap().push(name.into());
            self.0.quiet.store(false, Ordering::SeqCst);
            Ok(Box::new(Output(self.0.clone())))
        }
    }

    /// Without speech recognition some of it is only kept.
    #[cfg_attr(not(feature = "speech"), allow(dead_code))]
    struct Room {
        voice: Arc<Voice>,
        chats: Arc<Chats>,
        heard: Arc<Heard>,
        ears: Receiver<Message>,
    }

    fn device(id: &str, bluetooth: bool) -> Device {
        Device {
            id: id.into(),
            name: id.into(),
            default: true,
            muted: false,
            bluetooth,
        }
    }

    /// A computer that can hear and speak, with speaking as `speak`.
    fn room(name: &str, speak: &str) -> Room {
        let folder =
            std::env::temp_dir().join(format!("skyarch-mouth-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let paths = Paths::under(&folder);
        fs::create_dir_all(&paths.speech).unwrap();
        for file in speech::VOICES[0]
            .files
            .iter()
            .chain(speech::model("base").unwrap().files)
        {
            let made = fs::File::create(paths.speech.join(file.name)).unwrap();
            made.set_len(file.size).unwrap();
        }
        let chats = Arc::new(Chats::default());
        let agent = (chats.clone(), Approvals::new(chats.clone()));
        let voice = Arc::new(Voice::new(paths, Some(agent), |_| ()));
        let heard = Arc::new(Heard::default());
        let (told, ears) = mpsc::channel();
        voice.ears.set(told).unwrap();
        voice.speak_with(Box::new(Fake(heard.clone()))).unwrap();
        voice.change(|inner| {
            inner.devices = Ok(Devices {
                microphones: vec![device("mic", false)],
                outputs: vec![device("speaker", false)],
            });
        });
        voice.locks(Some(false));
        voice.shows_sign("the test");
        voice.set("language", "en").unwrap();
        voice.set("speak", speak).unwrap();
        ears.try_iter().count();
        Room {
            voice,
            chats,
            heard,
            ears,
        }
    }

    impl Drop for Room {
        fn drop(&mut self) {
            if let Some(folder) = self.voice.file.ancestors().find(|f| {
                let name = f.file_name().unwrap_or_default();
                name.to_string_lossy().starts_with("skyarch-mouth-")
            }) {
                let _ = fs::remove_dir_all(folder);
            }
        }
    }

    impl Room {
        /// Request `request` in `chat`, spoken or typed, is answered.
        fn answers(&self, request: u32, chat: &str, spoken: bool, answer: &str) {
            if spoken {
                self.voice.was_spoken(request);
            }
            let outcome = Ok(json!({ "steps": [{ "answer": answer }] }));
            self.voice
                .answered(request, Some(chat), "tidy up", &outcome);
        }

        fn until(&self, what: &str, is: impl Fn(&Room) -> bool) {
            let begun = Instant::now();
            while !is(self) {
                assert!(begun.elapsed().as_secs() < 5, "never: {what}");
                thread::sleep(Duration::from_millis(2));
            }
        }

        fn speaks(&self) -> bool {
            self.voice.shown().speaking
        }

        /// The words it said, once it is quiet.
        fn words(&self) -> usize {
            self.until("all is said", |r| r.voice.tell_and_wait());
            self.heard.samples.swap(0, Ordering::SeqCst) / 100
        }
    }

    impl Voice {
        /// Whether nothing is being said, nor waits to be.
        fn tell_and_wait(&self) -> bool {
            thread::sleep(Duration::from_millis(30));
            self.inner().speaking.is_none()
        }
    }

    const LONG: &str = "This is an answer of many plain words that goes on for a good while, \
        so that somebody can speak over it meanwhile, too.";

    #[test]
    fn only_what_was_asked_by_voice_is_answered_by_voice() {
        let room = room("spoken", "spoken");
        room.answers(1, "a", false, "It is done now.");
        assert_eq!(room.words(), 0);
        room.answers(2, "a", true, "It is done now.");
        assert_eq!(room.words(), 4);
        // Not when its chat is closed, nor when nothing is to be spoken.
        room.voice.inner().closed.push(3);
        room.answers(3, "a", true, "It is done now.");
        assert_eq!(room.words(), 0);
        room.voice.set("speak", "never").unwrap();
        room.answers(4, "a", true, "It is done now.");
        assert_eq!(room.words(), 0);
        assert_eq!(room.voice.shown().speaking_problem.code, "off");
        room.voice.set("speak", "always").unwrap();
        room.answers(5, "a", false, "It is done now.");
        assert_eq!(room.words(), 4);
        assert!(room.voice.shown().speaking_problem.is_none());
    }

    #[test]
    fn how_a_request_ended_is_said_but_not_why() {
        let room = room("ended", "always");
        let words = |text: &str| text.split(' ').count();
        let failed: Result<_, Stopped> = Err("The password hunter2 is wrong".into());
        room.voice.answered(1, None, "log in", &failed);
        assert_eq!(room.words(), words(super::super::FAILED));
        let stopped = Err(Stopped::by_person());
        room.voice.answered(2, None, "log in", &stopped);
        assert_eq!(room.words(), 0);
        room.voice
            .answered(3, None, "open firefox", &Ok(json!({ "steps": [] })));
        assert_eq!(room.words(), 1);
        // An approval: once, and none of what it is for.
        let list = [json!({ "id": 7, "request": 4, "action": "Delete it all" })];
        room.voice.approvals(&list);
        room.voice.approvals(&list);
        assert_eq!(room.words(), words(super::super::WAITS));
        // Nor is a question read out.
        room.voice
            .asked(&[json!({ "id": 8, "request": 4, "goal": "Is it hunter2?" })]);
        assert_eq!(room.words(), words(super::super::ASKS));
        // From another chat, it says so.
        room.voice.in_front("a");
        room.answers(5, "b", false, "Yes.");
        assert_eq!(room.words(), words("About tidy up. Yes."));
        room.answers(6, "a", false, "Yes.");
        assert_eq!(room.words(), 1);
        // Not by what was typed into a password field.
        room.chats
            .begin(7, Some("b"), (1, "1"), "ask tiger about it");
        let typed = skyarch_tools::Action::Type {
            text: "tiger".into(),
        };
        room.chats.judged_secret(7, &typed, true);
        room.chats.done(7, &typed, true);
        let yes = Ok(json!({ "steps": [{ "answer": "Yes." }] }));
        room.voice
            .answered(7, Some("b"), "ask tiger about it", &yes);
        let said = room.voice.titled(7, "ask tiger about it");
        assert!(!said.contains("tiger"), "{said}");
        room.words();
    }

    #[test]
    fn the_agent_is_told_of_what_will_be_said() {
        let room = room("told", "spoken");
        room.voice.was_spoken(2);
        assert!(!room.voice.will_say(1) && room.voice.will_say(2));
        room.voice.set("speak", "always").unwrap();
        assert!(room.voice.will_say(1));
        room.voice.set("speak", "never").unwrap();
        assert!(!room.voice.will_say(2));
    }

    #[test]
    fn another_language_is_shown_and_not_read() {
        let room = room("language", "always");
        room.answers(
            1,
            "a",
            false,
            "Firefox ist jetzt offen und das Fenster ist vorne.",
        );
        assert_eq!(room.words(), 0);
        assert_eq!(room.voice.shown().speaking_problem.code, "language");
        room.answers(2, "a", false, "Firefox is open.");
        assert_eq!(room.words(), 3);
        assert!(room.voice.shown().speaking_problem.is_none());
        room.voice.set("language", "de").unwrap();
        assert_eq!(room.voice.shown().speaking_problem.code, "language");
        room.answers(3, "a", false, "Firefox is open.");
        assert_eq!(room.words(), 0);
    }

    #[test]
    fn all_that_stops_the_agent_ends_the_speech() {
        let room = room("quiet", "always");
        type Way = fn(&Voice);
        let ways: [Way; 8] = [
            |v| v.talk(Input::Down(Duration::ZERO)),
            |v| drop(v.start()),
            |v| drop(v.test(None)),
            |v| v.cancel(),
            |v| v.heard(Effect::Stop),
            |v| v.locks(Some(true)),
            |v| v.set("speak", "never").unwrap(),
            |v| v.chat_closed("a"),
        ];
        for (n, way) in (1..).zip(ways) {
            // Without speech recognition there is no test.
            if n == 3 && !cfg!(feature = "speech") {
                continue;
            }
            room.answers(n, "a", false, LONG);
            // One that waits is gone, too.
            room.answers(n, "a", false, LONG);
            room.until("it speaks", |r| r.heard.samples.load(Ordering::SeqCst) > 0);
            assert!(room.speaks());
            way(&room.voice);
            let silent = room.heard.quiet.load(Ordering::SeqCst);
            assert!(silent, "way {n}");
            let words = room.words();
            assert!((1..15).contains(&words), "way {n}: {words}");
            room.voice.locks(Some(false));
            room.voice.set("speak", "always").unwrap();
        }
    }

    #[test]
    fn nothing_is_said_while_the_screen_is_locked_or_the_person_speaks() {
        let room = room("locked", "always");
        for locked in [Some(true), None] {
            room.voice.locks(locked);
            room.answers(1, "a", false, "It is done now.");
            assert_eq!(room.words(), 0);
            assert_eq!(room.voice.shown().speaking_problem.code, "locked");
            assert!(room.voice.sample("", 1.0).is_err());
        }
        room.voice.locks(Some(false));
        room.voice.does(Doing::Listening);
        room.answers(2, "a", false, "It is done now.");
        assert_eq!(room.words(), 0);
        room.voice.does(Doing::Nothing);
        room.until("it is said", |r| {
            r.heard.samples.load(Ordering::SeqCst) == 400
        });
    }

    /// What the ears were told of listening for "stop".
    #[cfg(feature = "speech")]
    fn guards(room: &Room) -> Vec<bool> {
        watches(room).iter().map(Option::is_some).collect()
    }

    #[cfg(feature = "speech")]
    fn watches(room: &Room) -> Vec<Option<Watch>> {
        let told = room.ears.try_iter();
        told.filter_map(|m| match m {
            Message::Input(Input::Guard(wanted)) => Some(wanted),
            _ => None,
        })
        .collect()
    }

    /// As [`watches`], once it was told `times`: a moment after the last word is said.
    #[cfg(feature = "speech")]
    fn told(room: &Room, times: usize) -> Vec<Option<Watch>> {
        let told = std::cell::RefCell::new(Vec::new());
        room.until("the microphone is told", |r| {
            told.borrow_mut().extend(watches(r));
            told.borrow().len() >= times
        });
        told.into_inner()
    }

    #[cfg(feature = "speech")]
    #[test]
    fn stop_is_listened_for_while_it_speaks() {
        let room = room("besides", "spoken");
        // Only if the person wants it.
        room.answers(1, "a", true, LONG);
        assert!(room.words() > 20);
        assert!(guards(&room).is_empty());
        room.voice.set("interrupt", "true").unwrap();
        room.answers(1, "a", true, LONG);
        room.until("it speaks", |r| r.heard.samples.load(Ordering::SeqCst) > 0);
        assert!(room.speaks());
        assert_eq!(room.voice.speaks_through().as_deref(), Some("speaker"));
        assert_eq!(guards(&room), [true]);
        assert!(room.words() > 20);
        assert_eq!(told(&room, 1), [None]);
        assert_eq!(room.voice.speaks_through(), None);
        // A few words are over before anybody stops them.
        room.answers(2, "a", true, "Yes.");
        room.words();
        room.voice.set("stop", "never").unwrap();
        room.answers(4, "a", true, LONG);
        room.words();
        assert!(guards(&room).is_empty());
    }

    #[cfg(feature = "speech")]
    #[test]
    fn the_microphone_opens_anew_when_it_begins_and_ends_to_speak() {
        let room = room("anew", "spoken");
        room.voice.set("interrupt", "true").unwrap();
        let work = |request| {
            room.voice.was_spoken(request);
            let place = (1, "1");
            room.chats.begin(request, Some("a"), place, "tidy up");
            room.voice.settle_guard();
        };
        // Another spoken request goes on, for which the microphone is open.
        work(9);
        assert_eq!(guards(&room), [true]);
        room.answers(2, "b", true, LONG);
        room.words();
        // What it hears right after an answer may be the end of that.
        let after = told(&room, 4).into_iter().map(|w| w.map(|w| w.after));
        let after: Vec<_> = after.collect();
        assert_eq!(after, [None, Some(false), None, Some(true)]);
        // For what was only typed nobody listens: then the microphone is shut while it speaks.
        room.voice.set("speak", "always").unwrap();
        room.answers(3, "b", false, LONG);
        room.words();
        let listens: Vec<bool> = told(&room, 2).iter().map(Option::is_some).collect();
        assert_eq!(listens, [false, true]);
    }

    #[cfg(feature = "speech")]
    #[test]
    fn the_microphone_is_shut_while_it_speaks_as_ever() {
        for forbid in [
            |v: &Voice| v.set("on", "false").unwrap(),
            |v: &Voice| v.sign_gone("the test"),
            |v: &Voice| v.locks(None),
            |v: &Voice| v.is_locking(true),
            |v: &Voice| v.is_dark(),
        ] {
            let room = room("shut", "spoken");
            room.voice.set("interrupt", "true").unwrap();
            room.answers(1, "a", true, LONG);
            room.until("it speaks", |r| r.heard.samples.load(Ordering::SeqCst) > 0);
            assert_eq!(guards(&room), [true]);
            forbid(&room.voice);
            assert_eq!(guards(&room), [false]);
            room.words();
        }
    }

    #[test]
    fn nothing_is_said_of_a_chat_that_was_closed() {
        let room = room("closed", "always");
        // One that is being said, and one that waits.
        room.answers(1, "b", false, LONG);
        room.answers(2, "a", false, LONG);
        room.until("it speaks", |r| r.heard.samples.load(Ordering::SeqCst) > 0);
        room.voice.chat_closed("a");
        assert!(room.speaks());
        assert_eq!(room.words(), LONG.split(' ').count());
        room.answers(3, "a", false, "It is done now.");
        assert_eq!(room.words(), 0);
        // Closed at the last moment.
        let words = |chat: &str| Words {
            text: "It is done now.".into(),
            since: Instant::now(),
            silence: room.voice.silence(),
            voice: None,
            speed: None,
            request: Some(4),
            chat: Some(chat.into()),
        };
        assert_eq!(room.voice.will_speak(&words("a")), None);
        assert!(!room.speaks());
        // It was opened again.
        room.voice.in_front("a");
        room.answers(5, "a", false, "It is done now.");
        assert_eq!(room.words(), 4);
    }

    #[test]
    fn an_answer_that_comes_with_the_talk_key_isnt_said_into_the_request() {
        let room = room("with", "always");
        room.answers(1, "a", false, LONG);
        room.until("it speaks", |r| r.heard.samples.load(Ordering::SeqCst) > 0);
        // It came after the key was seen to, and before the ears listened.
        room.voice.does(Doing::Listening);
        assert!(room.heard.quiet.load(Ordering::SeqCst));
        assert!(room.words() < 15);
        room.answers(2, "a", false, LONG);
        assert_eq!(room.words(), 0);
        room.voice.does(Doing::Nothing);
    }

    #[cfg(feature = "speech")]
    #[test]
    fn its_own_stop_stops_nothing_else() {
        let room = room("own", "spoken");
        room.voice.was_spoken(9);
        room.chats.begin(9, Some("b"), (1, "1"), "tidy up");
        let runs = |room: &Room| !room.chats.stopping(9);
        room.answers(1, "a", true, &format!("The next bus stop is far. {LONG}"));
        room.until("it speaks", |r| r.voice.silencer().is_some());
        room.voice.heard(Effect::Over("Stop.".into(), true));
        assert!(room.heard.quiet.load(Ordering::SeqCst) && runs(&room));
        room.until("it is quiet", |r| !r.speaks());
        // Nobody but a person says it here.
        room.answers(2, "a", true, LONG);
        room.until("it speaks", |r| r.voice.silencer().is_some());
        room.voice.heard(Effect::Over("Stop.".into(), true));
        assert!(room.heard.quiet.load(Ordering::SeqCst) && !runs(&room));
        room.until("it is quiet", |r| !r.speaks());
    }

    #[test]
    fn somebody_who_speaks_over_it_ends_it_and_its_own_words_dont() {
        let room = room("across", "spoken");
        room.answers(1, "a", true, LONG);
        room.until("it speaks", |r| r.voice.silencer().is_some());
        let held = || room.heard.held.load(Ordering::SeqCst);
        room.voice.heard(Effect::Hold);
        assert!(held());
        room.voice.heard(Effect::GoOn);
        assert!(!held());
        // Two words in a row of what is being said got through.
        let own: Vec<&str> = LONG.split(' ').skip(2).take(2).collect();
        room.voice.heard(Effect::Hold);
        room.voice
            .heard(Effect::Over(format!("{}!", own.join(" ")), false));
        assert!(!held() && !room.heard.quiet.load(Ordering::SeqCst));
        room.voice.heard(Effect::Hold);
        room.voice.heard(Effect::Over("So.".into(), false));
        assert!(room.heard.quiet.load(Ordering::SeqCst));
        room.until("it is quiet", |r| !r.speaks());
    }

    #[test]
    fn stop_said_with_the_key_over_speech_is_no_request() {
        let room = room("over", "spoken");
        room.answers(1, "a", true, LONG);
        room.until("it speaks", |r| r.speaks());
        room.voice.talk(Input::Down(Duration::ZERO));
        room.voice.heard(Effect::Began(5));
        room.voice.said(5, "Stop.".into());
        assert!(room.voice.take_heard(5).is_none());
        // Nothing was said over: it is one.
        room.words();
        room.voice.talk(Input::Down(Duration::ZERO));
        room.voice.heard(Effect::Began(6));
        room.voice.said(6, "Stop.".into());
        assert!(room.voice.take_heard(6).is_some());
    }

    /// With a voice and a speech model in the folder `SKYARCH_SPEECH_TEST/speech`, a microphone that hears
    /// the output, and somebody who says "stop" once `SKYARCH_SPEECH_TEST/speaks` is there (or doesn't, and
    /// makes `SKYARCH_SPEECH_TEST/silent` before that).
    #[cfg(feature = "speech")]
    #[test]
    #[ignore = "needs an output, a microphone, a voice and a speech model"]
    fn an_answer_is_spoken_until_stop() {
        let folder = std::env::var_os("SKYARCH_SPEECH_TEST").unwrap();
        let folder = std::path::PathBuf::from(folder);
        let chats = Arc::new(Chats::default());
        let agent = (chats.clone(), Approvals::new(chats.clone()));
        let voice = Arc::new(Voice::new(Paths::under(&folder), Some(agent), |_| ()));
        voice.listen().unwrap();
        voice.watch().unwrap();
        voice.locks(Some(false));
        voice.shows_sign("a test");
        voice.set("language", "en").unwrap();
        voice.set("speak", "spoken").unwrap();
        voice.set("interrupt", "true").unwrap();
        let begun = Instant::now();
        while !(voice.shown().state == "ready" && voice.shown().speaking_problem.is_none()) {
            let shown = voice.shown();
            assert!(
                begun.elapsed().as_secs() < 10,
                "{:?}",
                shown.speaking_problem
            );
            thread::sleep(Duration::from_millis(50));
        }
        let answer = "I found three letters from the bank in your downloads. Two are from last year, and the \
            newest one is from March. I moved all of them to the folder Bank, and I left the originals \
            where they were, in case you still need them there. The newest letter says that your card \
            expires at the end of the month, and that a new one is on its way.";
        voice.was_spoken(1);
        // As long as a request takes at least: the engine is loaded meanwhile.
        thread::sleep(Duration::from_secs(1));
        let asked = Instant::now();
        let outcome = Ok(json!({ "steps": [{ "answer": answer }] }));
        voice.answered(1, None, "look for letters", &outcome);
        while voice.silencer().is_none() {
            assert!(asked.elapsed().as_secs() < 10);
            thread::sleep(Duration::from_millis(1));
        }
        let first = asked.elapsed();
        thread::sleep(Duration::from_millis(300));
        let shown = voice.shown();
        println!(
            "speaks after {first:?}: {}, {}",
            shown.state, shown.microphone_open
        );
        fs::write(folder.join("speaks"), "").unwrap();
        while voice.shown().speaking {
            assert!(asked.elapsed().as_secs() < 60);
            thread::sleep(Duration::from_millis(5));
        }
        let long = asked.elapsed();
        let shown = voice.shown();
        println!(
            "quiet after {long:?}: {}, {}",
            shown.state, shown.microphone_open
        );
        // All of it takes longer.
        let whole = folder.join("silent").exists();
        assert_eq!(whole, long.as_secs() > 15);
        thread::sleep(Duration::from_millis(500));
        assert!(!voice.shown().microphone_open);
        let left = skyarch_voice::audio::devices().unwrap();
        assert!(!left.microphones.is_empty());
    }

    #[test]
    fn a_fault_of_the_engine_costs_one_answer() {
        let room = room("fault", "always");
        room.answers(1, "a", false, "Don't panic now.");
        room.until("it fell over", |r| {
            r.voice.shown().speaking_problem.code == "failed"
        });
        room.answers(2, "a", false, "It is done now.");
        assert_eq!(room.words(), 4);
        // A voice is tried whether answers are spoken or not.
        room.voice.set("speak", "never").unwrap();
        room.voice.sample("", 2.0).unwrap();
        assert!(room.words() > 3);
        assert!(room.voice.sample("phonon-hugh", 1.0).is_err());
        assert!(room.voice.sample("nobody", 1.0).is_err());
        assert!(room.voice.sample("", 9.0).is_err());
    }
}
