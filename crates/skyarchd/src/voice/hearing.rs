//! The threads that hear, for [`Ears`]: one has the microphone and does what the ears say, one
//! recognises speech (which takes a processor some tenths of a second), and one waits for each
//! of the keys. The models are loaded when the microphone opens, and let go after a while.

use std::collections::VecDeque;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};

use skyarch_models::speech::{self, SpeechModel};
use skyarch_voice::audio::{AudioError, Microphone};
use skyarch_voice::listen::{self, Pass};
use skyarch_wayland::{Lock, Press, Shortcut};

use super::ears::{Doing, Ears, Effect, Input};
use super::engines::{self, Part};
use super::{Problem, Voice};

/// The keys, as the Hyprland config names them: `hl.dsp.global("ai.skyarch:talk")`.
const APP: &str = "ai.skyarch";
/// How often time is looked at while the microphone is open: a stalled one sends nothing.
const TICK: Duration = Duration::from_millis(100);
/// How long the speech model stays in memory after it was last used (it is 0.2 to 0.5 GB).
const KEEP: Duration = Duration::from_secs(300);
/// How long until the talk key, or the lock screen, is asked for again.
const RETRY: Duration = Duration::from_secs(5);

/// What the thread with the microphone waits for.
#[derive(Debug)]
pub enum Message {
    Input(Input),
    /// Sound of the microphone opened as the given one.
    Sound(u32, Vec<f32>),
    /// What was played meanwhile.
    Played(u32, Vec<f32>),
    /// That microphone closed.
    Closed(u32),
    /// The speech model is let go of now, not after a while.
    Free,
}

/// Sound to recognise.
#[derive(Debug)]
struct Work {
    ticket: u32,
    sound: Vec<f32>,
    pass: Pass,
    model: PathBuf,
    language: String,
}

impl Work {
    /// None: to let go of the model.
    fn none() -> Work {
        Work {
            ticket: 0,
            sound: Vec::new(),
            pass: Pass::Shown,
            model: PathBuf::new(),
            language: String::new(),
        }
    }

    fn is_none(&self) -> bool {
        self.model.as_os_str().is_empty()
    }
}

/// Starts the threads that listen. What is sent to the returned sender is heard.
pub fn start(voice: &Arc<Voice>) -> io::Result<Sender<Message>> {
    let (sender, messages) = mpsc::channel();
    let (work, works) = mpsc::channel();
    let texts = sender.clone();
    let oldest = Arc::new(AtomicU32::new(0));
    let wanted = oldest.clone();
    thread::Builder::new()
        .name("recogniser".into())
        .spawn(move || until_it_ends(&texts, || recognise(&works, &wanted, &texts)))?;
    let voice = Arc::downgrade(voice);
    let sounds = sender.clone();
    thread::Builder::new().name("ears".into()).spawn(move || {
        // Made here: the voice detection stays on the thread that uses it.
        let listener = Listener {
            voice,
            ears: Ears::default(),
            sender: sounds,
            work,
            oldest,
            microphone: None,
            played: None,
            number: 0,
            detection: None,
        };
        listener.run(&messages);
    })?;
    Ok(sender)
}

/// A key of the person's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    Talk,
    /// Says text for the field that has the keyboard.
    Dictate,
    /// Drops what is being said.
    Cancel,
}

impl Key {
    /// Its name, and what Hyprland lists it as.
    fn names(self) -> (&'static str, &'static str) {
        match self {
            Key::Talk => ("talk", "Talk to skyarch"),
            Key::Dictate => ("dictate", "Dictate into the app in front"),
            Key::Cancel => ("cancel", "Drop what is being said to skyarch"),
        }
    }
}

/// Follows the keys on the compositor at `display`, on threads of their own.
pub fn follow_keys(voice: &Arc<Voice>, display: Option<&str>) -> io::Result<()> {
    follow_key(voice, display, Key::Talk)?;
    follow_key(voice, display, Key::Dictate)?;
    follow_key(voice, display, Key::Cancel)
}

fn follow_key(voice: &Arc<Voice>, display: Option<&str>, which: Key) -> io::Result<()> {
    let voice = Arc::downgrade(voice);
    let display = display.map(str::to_owned);
    let (name, _) = which.names();
    thread::Builder::new()
        .name(format!("{name} key"))
        .spawn(move || {
            let mut said = String::new();
            loop {
                let ended = key(&voice, display.as_deref(), which);
                let Err(e) = ended else {
                    return;
                };
                match voice.upgrade() {
                    Some(voice) if which != Key::Cancel => voice.tell_ears(Input::KeyGone),
                    Some(_) => {}
                    None => return,
                }
                // Said once: it may be so for as long as the session lasts.
                let e = e.to_string();
                if e != said {
                    eprintln!("skyarchd: the {name} key: {e}");
                    said = e;
                }
                thread::sleep(RETRY);
            }
        })
        .map(|_| ())
}

fn key(voice: &Weak<Voice>, display: Option<&str>, which: Key) -> skyarch_wayland::Result<()> {
    let (name, description) = which.names();
    let mut key = Shortcut::register(display, APP, name, description)?;
    loop {
        let press = key.wait()?;
        let Some(voice) = voice.upgrade() else {
            return Ok(());
        };
        match (which, press) {
            (Key::Talk, Press::Down(at)) => voice.talk(Input::Down(at)),
            (Key::Talk, Press::Up(at)) => voice.tell_ears(Input::Up(at)),
            (Key::Dictate, Press::Down(at)) => voice.talk(Input::DictateDown(at)),
            (Key::Dictate, Press::Up(at)) => voice.tell_ears(Input::DictateUp(at)),
            (Key::Cancel, Press::Down(_)) => voice.cancel(),
            (Key::Cancel, Press::Up(_)) => {}
        }
    }
}

/// Follows the lock screen of the compositor at `display`, on a thread of its own. While it isn't known
/// whether the screen is locked, it counts as locked.
pub fn follow_lock(voice: &Arc<Voice>, display: Option<String>) -> io::Result<()> {
    let voice = Arc::downgrade(voice);
    thread::Builder::new()
        .name("lock screen".into())
        .spawn(move || {
            let mut said = String::new();
            loop {
                let Err(e) = lock(&voice, display.as_deref()) else {
                    return;
                };
                match voice.upgrade() {
                    Some(voice) => voice.locks(None),
                    None => return,
                }
                let e = e.to_string();
                if e != said {
                    eprintln!("skyarchd: the microphone stays shut, for the lock screen: {e}");
                    said = e;
                }
                thread::sleep(RETRY);
            }
        })
        .map(|_| ())
}

fn lock(voice: &Weak<Voice>, display: Option<&str>) -> skyarch_wayland::Result<()> {
    let (mut lock, mut locked) = Lock::follow(display)?;
    loop {
        let Some(voice) = voice.upgrade() else {
            return Ok(());
        };
        voice.locks(Some(locked));
        drop(voice);
        locked = lock.wait()?;
    }
}

struct Listener {
    voice: Weak<Voice>,
    ears: Ears,
    sender: Sender<Message>,
    work: Sender<Work>,
    /// The first ticket that is still wanted, for the recogniser.
    oldest: Arc<AtomicU32>,
    microphone: Option<Microphone>,
    /// What the output plays, if it was opened while skyarch speaks.
    played: Option<Microphone>,
    /// Which microphone is open: what a closed one still sent is dropped.
    number: u32,
    detection: Option<Box<dyn listen::Voice>>,
}

impl Listener {
    fn run(mut self, messages: &Receiver<Message>) {
        loop {
            let waits = |voice: Arc<Voice>| voice.forget_heard(Instant::now());
            let waits = self.voice.upgrade().is_some_and(waits);
            let message = if self.ears.doing() == Doing::Nothing && !waits {
                match messages.recv() {
                    Ok(message) => message,
                    Err(_) => return,
                }
            } else {
                match messages.recv_timeout(TICK) {
                    Ok(message) => message,
                    Err(RecvTimeoutError::Timeout) => Message::Input(Input::Tick),
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            };
            let input = match message {
                Message::Input(input) => input,
                Message::Sound(number, sound) if number == self.number => Input::Sound(sound),
                Message::Played(number, sound) if number == self.number => Input::Played(sound),
                Message::Closed(number) if number == self.number => Input::Lost,
                Message::Sound(..) | Message::Played(..) | Message::Closed(_) => continue,
                Message::Free => {
                    let _ = self.work.send(Work::none());
                    continue;
                }
            };
            let Some(voice) = self.voice.upgrade() else {
                return;
            };
            self.hear(&voice, input);
        }
    }

    fn hear(&mut self, voice: &Arc<Voice>, input: Input) {
        let mut inputs = VecDeque::from([input]);
        while let Some(input) = inputs.pop_front() {
            let mut deaf = Deaf;
            let detection = self.detection.as_deref_mut().unwrap_or(&mut deaf);
            let effects = self.ears.hear(Instant::now(), detection, input);
            self.oldest.store(self.ears.oldest(), Ordering::Relaxed);
            // Shown before it is done: the microphone is never open unseen.
            voice.does(self.ears.doing());
            for effect in effects {
                match effect {
                    Effect::Open => inputs.push_back(Input::Opened(self.open(voice))),
                    Effect::Close => self.close(voice),
                    Effect::Recognise {
                        ticket,
                        sound,
                        pass,
                    } => {
                        if let Err(why) = self.recognise(voice, ticket, sound, pass) {
                            inputs.push_back(Input::Text(ticket, Err(why)));
                        }
                    }
                    effect => voice.heard(effect),
                }
            }
        }
    }

    fn open(&mut self, voice: &Arc<Voice>) -> Result<(), Problem> {
        let failed = |why: String| Problem::new("failed", why);
        voice.look_for_lock();
        let (model, detection, _) = voice.engine()?;
        if self.detection.is_none() {
            self.detection = Some(engine::detection(&detection).map_err(failed)?);
        }
        // The model is read from the disk while the first words are said.
        let warm = Work {
            ticket: 0,
            sound: Vec::new(),
            pass: Pass::Shown,
            model,
            language: String::new(),
        };
        self.work
            .send(warm)
            .map_err(|_| failed("speech recognition ended".into()))?;
        self.number = self.number.wrapping_add(1);
        let end = End {
            number: self.number,
            sender: self.sender.clone(),
        };
        voice.opened(true);
        voice.follow_locking();
        let opened = Microphone::open(voice.microphone().as_deref(), move |sound| {
            let _ = end.sender.send(Message::Sound(end.number, sound.to_vec()));
        });
        let opened = opened.and_then(|microphone| {
            // Without what is played nobody could be told from skyarch itself.
            let played = voice.speaks_through().map(|output| {
                let (sender, number) = (self.sender.clone(), self.number);
                Microphone::of_output(&output, move |sound| {
                    let _ = sender.send(Message::Played(number, sound.to_vec()));
                })
            });
            Ok((microphone, played.transpose()?))
        });
        match opened {
            Ok((microphone, played)) => {
                (self.microphone, self.played) = (Some(microphone), played);
                Ok(())
            }
            Err(e) => {
                // The microphone may have been open for a moment: what it sent isn't heard.
                self.number = self.number.wrapping_add(1);
                voice.opened(false);
                Err(problem(&e))
            }
        }
    }

    fn close(&mut self, voice: &Voice) {
        // What it still sends is no longer heard.
        self.number = self.number.wrapping_add(1);
        if let Some(microphone) = self.microphone.take() {
            microphone.close();
        }
        if let Some(played) = self.played.take() {
            played.close();
        }
        voice.opened(false);
    }

    fn recognise(
        &self,
        voice: &Voice,
        ticket: u32,
        sound: Vec<f32>,
        pass: Pass,
    ) -> Result<(), String> {
        let (model, _, language) = voice.engine().map_err(|p| p.words)?;
        let work = Work {
            ticket,
            sound,
            pass,
            model,
            language,
        };
        self.work
            .send(work)
            .map_err(|_| "speech recognition ended".to_owned())
    }
}

/// Hears no speech: there is no microphone open.
struct Deaf;

impl listen::Voice for Deaf {
    fn heard(&mut self, _: &[f32]) -> f32 {
        0.0
    }
    fn forget(&mut self) {}
}

/// Tells that the microphone closed, when what heard it is dropped.
struct End {
    number: u32,
    sender: Sender<Message>,
}

impl Drop for End {
    fn drop(&mut self) {
        let _ = self.sender.send(Message::Closed(self.number));
    }
}

pub fn problem(e: &AudioError) -> Problem {
    match e {
        AudioError::NoServer(_) => Problem::new(
            "no-sound",
            format!("The sound server doesn't answer: {e} (pipewire-pulse)"),
        ),
        AudioError::NoMicrophone => Problem::new("no-microphone", "There is no microphone"),
        AudioError::NoOutput => Problem::new("no-output", "There is no output"),
        AudioError::Muted => Problem::new("muted", "The microphone is muted"),
        AudioError::Failed(_) => Problem::new("failed", e.to_string()),
    }
}

/// Does `work` again if it panics, and tells the ears that what it was given is lost.
fn until_it_ends(texts: &Sender<Message>, mut work: impl FnMut()) {
    while catch_unwind(AssertUnwindSafe(&mut work)).is_err() {
        if texts.send(Message::Input(Input::Broke)).is_err() {
            return;
        }
    }
}

/// Recognises what comes, in turn, but for what nobody waits for any more (before the ticket
/// `oldest`). A text that is only for showing is skipped when more waits.
fn recognise(works: &Receiver<Work>, oldest: &AtomicU32, texts: &Sender<Message>) {
    let mut loaded: Option<(PathBuf, engine::Recogniser)> = None;
    let mut waiting = VecDeque::new();
    loop {
        if waiting.is_empty() {
            engines::rests(Part::Hearing, KEEP);
            match works.recv_timeout(KEEP) {
                Ok(work) => waiting.push_back(work),
                Err(RecvTimeoutError::Timeout) => {
                    engines::frees(Part::Hearing, || loaded = None);
                    match works.recv() {
                        Ok(work) => waiting.push_back(work),
                        Err(_) => return,
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        waiting.extend(works.try_iter());
        let Some(work) = waiting.pop_front() else {
            continue;
        };
        if loaded.as_ref().is_none_or(|(path, _)| *path != work.model) {
            engines::frees(Part::Hearing, || loaded = None);
            if work.is_none() {
                continue;
            }
            let (name, size) = called(&work.model);
            let load = || engine::Recogniser::load(&work.model);
            match engines::loads(Part::Hearing, name, size, load) {
                Ok(recogniser) => loaded = Some((work.model.clone(), recogniser)),
                Err(why) => {
                    let _ = texts.send(Message::Input(Input::Text(work.ticket, Err(why))));
                    continue;
                }
            }
        }
        // Only to have the model ready, or of no use any more.
        let wanted = || work.ticket >= oldest.load(Ordering::Relaxed);
        if work.sound.is_empty() || !wanted() {
            continue;
        }
        let text = match &mut loaded {
            _ if work.pass == Pass::Shown && !waiting.is_empty() => Ok(String::new()),
            Some((_, recogniser)) => engines::uses(Part::Hearing, || {
                recogniser.text(&work.sound, &work.language, work.pass, &wanted)
            }),
            None => continue,
        };
        // Given up on, or done for nothing.
        if !wanted() {
            continue;
        }
        if texts
            .send(Message::Input(Input::Text(work.ticket, text)))
            .is_err()
        {
            return;
        }
    }
}

/// What people call the speech model in this file, and its size.
fn called(model: &Path) -> (&'static str, u64) {
    let its = |m: &&SpeechModel| model.ends_with(m.files[0].name);
    let known = speech::MODELS.iter().find(its);
    known.map_or(("", 0), |m| (m.name, m.files[0].size))
}

#[cfg(feature = "speech")]
mod engine {
    use std::path::Path;

    use skyarch_voice::listen::{self, Pass};
    use skyarch_voice::whisper::{Silero, Whisper};

    #[derive(Debug)]
    pub struct Recogniser(Whisper);

    impl Recogniser {
        pub fn load(model: &Path) -> Result<Recogniser, String> {
            Whisper::load(model)
                .map(Recogniser)
                .map_err(|e| e.to_string())
        }

        pub fn text(
            &mut self,
            sound: &[f32],
            language: &str,
            pass: Pass,
            wanted: &dyn Fn() -> bool,
        ) -> Result<String, String> {
            self.0
                .text(sound, language, pass, wanted)
                .map_err(|e| e.to_string())
        }
    }

    pub fn detection(model: &Path) -> Result<Box<dyn listen::Voice>, String> {
        match Silero::load(model) {
            Ok(silero) => Ok(Box::new(silero)),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// Built without speech recognition: [`Voice::engine`] says so before any of this is asked.
#[cfg(not(feature = "speech"))]
mod engine {
    use std::path::Path;

    use skyarch_voice::listen::{self, Pass};

    const WITHOUT: &str = "this build of skyarch has no speech recognition";

    #[derive(Debug)]
    pub struct Recogniser;

    impl Recogniser {
        pub fn load(_: &Path) -> Result<Recogniser, String> {
            Err(WITHOUT.into())
        }

        pub fn text(
            &mut self,
            _: &[f32],
            _: &str,
            _: Pass,
            _: &dyn Fn() -> bool,
        ) -> Result<String, String> {
            Err(WITHOUT.into())
        }
    }

    pub fn detection(_: &Path) -> Result<Box<dyn listen::Voice>, String> {
        Err(WITHOUT.into())
    }
}

#[cfg(test)]
mod faults {
    use super::*;

    #[test]
    fn a_recogniser_that_panics_says_so_and_goes_on() {
        let (texts, told) = mpsc::channel();
        let mut works = VecDeque::from([1, 0, 1]);
        until_it_ends(&texts, || {
            while let Some(work) = works.pop_front() {
                assert!(work == 1, "a fault, for the test");
            }
        });
        let told: Vec<Message> = told.try_iter().collect();
        assert!(matches!(told[..], [Message::Input(Input::Broke)]));
        assert!(works.is_empty());
    }
}

#[cfg(all(test, feature = "speech"))]
mod tests {
    use super::*;
    use crate::voice::Event;
    use skyarch_models::Paths;

    /// For a person or a script to talk to, with the speech models of the folder
    /// `SKYARCH_SPEECH_TEST/speech`: it presses the key, says that it listens, and lets go once
    /// `SKYARCH_SPEECH_TEST/said` is there.
    #[test]
    #[ignore = "needs a microphone, something said, and a speech model"]
    fn what_is_said_is_heard() {
        let folder = PathBuf::from(std::env::var_os("SKYARCH_SPEECH_TEST").unwrap());
        let (tell, told) = mpsc::channel();
        let voice = Arc::new(Voice::new(Paths::under(&folder), None, move |event| {
            let _ = tell.send(event);
        }));
        voice.listen().unwrap();
        voice.watch().unwrap();
        voice.locks(Some(false));
        voice.shows_sign("a test");
        while voice.shown().state != "ready" {
            thread::sleep(Duration::from_millis(100));
        }
        let shown = voice.shown();
        assert!(!shown.microphone_open);
        println!("microphones: {}", shown.microphones);
        voice.talk(Input::Down(Duration::ZERO));
        let started = Instant::now();
        let mut listening = false;
        let mut said: Option<Instant> = None;
        let text = loop {
            let shown = voice.shown();
            if shown.microphone_open && !listening {
                assert_eq!(shown.state, "listening");
                println!("listening after {:?}", started.elapsed());
                listening = true;
            }
            if said.is_none() && folder.join("said").exists() {
                voice.tell_ears(Input::Up(started.elapsed()));
                said = Some(Instant::now());
            }
            match told.recv_timeout(Duration::from_millis(50)) {
                Ok(Event::Heard { text, .. }) => break text,
                Ok(Event::Missed(problem)) => panic!("{problem:?}"),
                Ok(Event::Changed(before)) => {
                    let now = voice.shown().transcript;
                    if now != before.transcript {
                        println!("{:?} so far: {now}", started.elapsed());
                    }
                }
                _ => {}
            }
        };
        println!(
            "heard {:?} after the key came up: {text}",
            said.map(|s| s.elapsed())
        );
        assert!(!voice.shown().microphone_open);
        assert!(text.to_lowercase().contains("country"), "{text}");
    }

    /// The processor's time that this process has used.
    fn used() -> Duration {
        let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
        let after = stat.rsplit(')').next().unwrap();
        let mut fields = after.split_whitespace().skip(11);
        let ticks: u64 = fields
            .by_ref()
            .take(2)
            .map(|f| f.parse::<u64>().unwrap())
            .sum();
        Duration::from_millis(ticks * 10)
    }

    /// What listening for "stop" costs, and what it finds, while the clip plays, with the voice
    /// detection `SKYARCH_VAD`.
    #[test]
    #[ignore = "needs a clip and a speech model"]
    fn a_pass_that_nobody_waits_for_ends_and_the_next_is_right() {
        let (samples, model) = clip();
        let mut recogniser = engine::Recogniser::load(&model).unwrap();
        let mut text = |wanted: &dyn Fn() -> bool| {
            let begun = Instant::now();
            let text = recogniser.text(&samples, "en", Pass::Whole, wanted);
            (text, begun.elapsed())
        };
        let (whole, long) = text(&|| true);
        let (ended, short) = text(&|| false);
        let (again, _) = text(&|| true);
        println!("{long:?}, given up after {short:?}: {whole:?}");
        assert!(ended.is_err() && short < long);
        assert_eq!(whole.unwrap(), again.unwrap());
    }

    /// The WAV file `SKYARCH_CLIP` (16 kHz, 16 bits, one channel) and the model `SKYARCH_MODEL`.
    fn clip() -> (Vec<f32>, PathBuf) {
        let file = |name: &str| PathBuf::from(std::env::var_os(name).unwrap());
        let bytes = std::fs::read(file("SKYARCH_CLIP")).unwrap();
        let data = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
        let (samples, _) = bytes[data..].as_chunks::<2>();
        let samples = samples
            .iter()
            .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
            .collect();
        (samples, file("SKYARCH_MODEL"))
    }

    #[test]
    #[ignore = "needs a clip and a speech model"]
    fn what_listening_for_stop_costs() {
        let (samples, model) = clip();
        let vad = PathBuf::from(std::env::var_os("SKYARCH_VAD").unwrap());
        let mut detection = engine::detection(&vad).unwrap();
        let mut recogniser = engine::Recogniser::load(&model).unwrap();
        let mut ears = Ears::default();
        // The clip's clock: a text comes as much later as it took.
        let start = Instant::now();
        let mut now = start;
        let mut waiting: VecDeque<(Instant, Input)> = VecDeque::new();
        let until = start + Duration::from_secs(3600);
        let mut inputs = VecDeque::from([Input::Guard(Some(super::super::ears::Watch {
            until,
            language: "en".into(),
            over: false,
            after: false,
        }))]);
        let (mut passes, mut took, mut stops) = (0, Duration::ZERO, Vec::new());
        let before = used();
        let mut frames = samples.chunks(listen::FRAME);
        // It is quiet for a while after it.
        let mut quiet = 0;
        loop {
            while let Some(input) = inputs.pop_front() {
                for effect in ears.hear(now, &mut *detection, input) {
                    match effect {
                        Effect::Open => inputs.push_back(Input::Opened(Ok(()))),
                        Effect::Recognise {
                            ticket,
                            sound,
                            pass,
                        } => {
                            let begun = Instant::now();
                            let text = recogniser.text(&sound, "en", pass, &|| true);
                            let length = begun.elapsed();
                            passes += 1;
                            took += length;
                            println!(
                                "  {:.1?}, {:?}, {length:.0?}: {text:?}",
                                now - start,
                                sound.len() / 16
                            );
                            waiting.push_back((now + length, Input::Text(ticket, text)));
                        }
                        Effect::Stop => stops.push(now - start),
                        _ => {}
                    }
                }
            }
            if waiting.front().is_some_and(|(at, _)| *at <= now) {
                inputs.extend(waiting.pop_front().map(|(_, text)| text));
                continue;
            }
            let Some(frame) = frames.next() else {
                if waiting.is_empty() && quiet > 60 {
                    break;
                }
                quiet += 1;
                now += Duration::from_millis(32);
                inputs.push_back(Input::Sound(vec![0.0; listen::FRAME]));
                continue;
            };
            now += Duration::from_millis(32);
            inputs.push_back(Input::Sound(frame.to_vec()));
        }
        let (length, used) = (now - start, used().saturating_sub(before));
        println!(
            "{length:.1?}: {passes} passes of {:.2?} each, {:.0} % of a core; stop at {stops:.1?}",
            took / passes.max(1),
            100.0 * used.as_secs_f64() / length.as_secs_f64(),
        );
    }
}
