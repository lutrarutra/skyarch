//! Talking with the agent, as `ai.skyarch.Voice1` has it (its contract is the documentation of
//! skyarchd's `bus::voice`): what the settings and the first start show of it, and do.
//!
//! [`Voice`] is what they need of it: [`Voice1`] is the daemon's, [`MadeUp`] a stand-in for
//! pictures and tests. Why something can't be done is the daemon's to say, in its own words.

use std::collections::HashMap;
use std::fmt::Debug;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use async_channel::{Receiver, Sender};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use zbus::Message;
use zbus::blocking::Connection;
use zbus::zvariant::{DynamicDeserialize, DynamicType, OwnedValue};

use crate::Error;
use crate::bus::{self, Properties, proxy, sentence, value};
use crate::regions::Language;
use crate::talk_key::{DEFAULT, DICTATION};

const SERVICE: &str = "ai.skyarch.Agent1";
const PATH: &str = "/ai/skyarch/Voice1";
const INTERFACE: &str = "ai.skyarch.Voice1";
/// How the service is called in an error.
const NAME: &str = "The skyarch daemon";

/// A microphone or a loudspeaker.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// The system's own choice.
    pub default: bool,
    pub muted: bool,
    /// Chosen in the settings.
    pub chosen: bool,
    /// The one taken now.
    pub used: bool,
}

/// A speech model, or a voice.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub about: String,
    /// In bytes.
    pub size: u64,
    /// ISO 639 codes.
    pub languages: Vec<String>,
    pub licence: String,
    pub downloaded: bool,
    /// The one that hears or speaks.
    pub chosen: bool,
    /// While it is downloading.
    pub job: Option<u32>,
}

/// The settings that are shown.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Whether the microphone may ever be opened.
    pub on: bool,
    /// None: the system's.
    pub language: Option<String>,
    pub language_used: String,
    /// While which requests "stop" is listened for: `always`, `spoken` or `never`.
    pub stop: String,
    /// Whether it is listened for while an answer is spoken, too.
    pub interrupt: bool,
    /// Which answers are spoken, in the same words.
    pub speak: String,
    pub speed: f64,
    /// The key to talk with, as [`crate::talk_key`] writes it.
    pub talk_key: String,
    /// The key to dictate with; empty where there is none until one is chosen.
    pub dictation_key: String,
}

/// Why something can't be done, as a code and in words. Neither: it can.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Problem {
    pub code: String,
    pub words: String,
}

impl Problem {
    pub fn is_none(&self) -> bool {
        self.code.is_empty()
    }

    /// Whether nothing that is plugged in or set would change it.
    pub fn is_for_good(&self) -> bool {
        matches!(
            self.code.as_str(),
            "not-available" | "no-recognition" | "no-synthesis" | "processor"
        )
    }

    /// Whether the person can change it where voice is set: the rest is the computer's, or
    /// skyarch's.
    fn can_be_solved(&self) -> bool {
        matches!(
            self.code.as_str(),
            "off" | "muted" | "no-model" | "no-voice" | "language"
        )
    }

    /// Whether it says nothing of what is set up: the screen is locked, or skyarch's shell doesn't run,
    /// which shows when the microphone is open.
    fn passes(&self) -> bool {
        matches!(self.code.as_str(), "locked" | "no-sign")
    }
}

/// How hearing or speaking stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// Not here: no microphone or loudspeaker, or a skyarch without it.
    Unable,
    /// To be set up.
    Open,
    /// Works, or the person turned it off.
    Settled,
}

/// Everything there is to show, at one moment.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Now {
    /// `off`, `unavailable`, `ready`, `listening`, `recognising`, `testing`, `awaiting-stop`.
    pub state: String,
    /// Whatever the reason.
    pub microphone_open: bool,
    pub hearing: Problem,
    pub speaking: Problem,
    pub settings: Settings,
    pub microphones: Vec<Device>,
    pub outputs: Vec<Device>,
    pub models: Vec<Model>,
    pub voices: Vec<Model>,
}

impl Now {
    pub fn hearing_stands(&self) -> Standing {
        match self.hearing.code.as_str() {
            // Turned off by the person: they have decided.
            "" | "off" => Standing::Settled,
            _ if self.hearing.passes() => stands_with(&self.models),
            _ if self.hearing.can_be_solved() => Standing::Open,
            _ => Standing::Unable,
        }
    }

    pub fn speaking_stands(&self) -> Standing {
        if self.settings.speak == "never" || self.speaking.is_none() {
            Standing::Settled
        } else if self.speaking.passes() {
            stands_with(&self.voices)
        } else if self.speaking.can_be_solved() {
            Standing::Open
        } else {
            Standing::Unable
        }
    }

    /// Whether a voice can be tried: also while answers aren't spoken, as most people decide by it.
    pub fn can_sample(&self) -> bool {
        let here = self.voices.iter().any(|voice| voice.chosen);
        self.speaking.is_none()
            || (here && matches!(self.speaking.code.as_str(), "off" | "language"))
    }

    /// Whether a speech model or a voice is being downloaded.
    pub fn is_downloading(&self) -> bool {
        self.models
            .iter()
            .chain(&self.voices)
            .any(|m| m.job.is_some())
    }

    /// The languages the speech models know: each one's code, and its name as `known` has it.
    pub fn languages(&self, known: &[Language]) -> Vec<(String, String)> {
        let mut languages: Vec<(String, String)> = Vec::new();
        for code in self.models.iter().flat_map(|model| &model.languages) {
            if languages.iter().all(|(listed, _)| listed != code) {
                languages.push((code.clone(), language_name(code, known)));
            }
        }
        languages.sort_by_key(|(_, name)| name.to_lowercase());
        languages
    }
}

/// How it stands by what there is to hear or speak with alone.
fn stands_with(models: &[Model]) -> Standing {
    match models.iter().any(|model| model.chosen) {
        true => Standing::Settled,
        false => Standing::Open,
    }
}

/// `de` as `Deutsch`; the code itself where this computer has no word for it.
pub fn language_name(code: &str, known: &[Language]) -> String {
    // Whisper's own codes for two of them.
    let locale = match code {
        "no" => "nb",
        "jw" => "jv",
        code => code,
    };
    let of = |language: &&Language| {
        let rest = language.id.strip_prefix(locale);
        rest.is_some_and(|rest| rest.starts_with('_'))
    };
    match known.iter().find(of) {
        // Without its country.
        Some(language) => match language.name.split_once(" (") {
            Some((name, _)) => name.to_owned(),
            None => language.name.clone(),
        },
        None => code.to_owned(),
    }
}

/// What [`Voice::follow`] tells.
#[derive(Debug, Clone, PartialEq)]
pub enum Told {
    /// Everything, at first and after each change.
    Now(Result<Box<Now>, Error>),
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
    /// How loud the microphone is during a test, from 0 to 1.
    Level(f64),
    /// What a test heard, or why nothing was.
    Tested {
        number: u32,
        ok: bool,
        text: String,
    },
}

/// What a window needs. The calls wait for their answer: make them away from the main loop.
pub trait Voice: Debug + Send + Sync {
    /// What there is to show, until it's dropped.
    fn follow(&self) -> Result<Receiver<Told>, Error>;
    fn set(&self, setting: &str, value: &str) -> Result<(), Error>;
    /// Gets a speech model or a voice; gives the download's number.
    fn download(&self, id: &str) -> Result<u32, Error>;
    fn cancel_download(&self, job: u32) -> Result<(), Error>;
    /// Deletes a speech model or a voice.
    fn remove(&self, id: &str) -> Result<(), Error>;
    /// Listens to one sentence, and asks the agent nothing; gives the test's number. The daemon ends
    /// it when whoever asked leaves the bus: a window that crashed can't.
    fn test(&self) -> Result<u32, Error>;
    /// Ends the test of this number, if it still goes on; nothing else that is being said.
    fn end_test(&self, number: u32) -> Result<(), Error>;
    /// Says a sentence in this voice; empty: the one chosen.
    fn sample(&self, voice: &str, speed: f64) -> Result<(), Error>;
}

/// The daemon's. By default over the session bus, on one connection.
#[derive(Debug, Clone, Default)]
pub struct Voice1(Arc<OnceLock<Connection>>);

impl Voice1 {
    pub fn on(bus: Connection) -> Voice1 {
        Voice1(Arc::new(bus.into()))
    }

    fn bus(&self) -> Result<Connection, Error> {
        match self.0.get() {
            Some(bus) => Ok(bus.clone()),
            None => {
                let bus = Connection::session()?;
                Ok(self.0.get_or_init(|| bus).clone())
            }
        }
    }

    fn call<R>(&self, method: &str, body: &(impl Serialize + DynamicType)) -> Result<R, Error>
    where
        R: for<'d> DynamicDeserialize<'d>,
    {
        proxy(&self.bus()?, SERVICE, PATH, INTERFACE)
            .and_then(|voice| bus::get(&voice, method, body))
            .map_err(named)
    }
}

/// An error in words: a daemon without voice is one of a version that has none.
fn named(error: zbus::Error) -> Error {
    if let zbus::Error::MethodError(name, ..) = &error
        && matches!(
            name.as_str(),
            "org.freedesktop.DBus.Error.UnknownObject"
                | "org.freedesktop.DBus.Error.UnknownInterface"
        )
    {
        return Error::Failed("This version of skyarch can't be spoken to yet.".into());
    }
    Error::of(error, NAME)
}

/// Everything the object has, in one call.
fn read(bus: &Connection) -> Result<Now, Error> {
    let all: Properties = proxy(bus, SERVICE, PATH, "org.freedesktop.DBus.Properties")
        .and_then(|voice| bus::get(&voice, "GetAll", &(INTERFACE,)))
        .map_err(named)?;
    let problem = |name: &str| {
        let (code, words) = all
            .get(name)
            .and_then(|pair| pair.try_clone().ok())
            .and_then(|pair| <(String, String)>::try_from(pair).ok())
            .unwrap_or_default();
        let words = if code.is_empty() {
            String::new()
        } else {
            sentence(&words)
        };
        Problem { code, words }
    };
    Ok(Now {
        state: value(&all, "State").unwrap_or_default(),
        microphone_open: value(&all, "MicrophoneOpen").unwrap_or_default(),
        hearing: problem("HearingProblem"),
        speaking: problem("SpeakingProblem"),
        settings: parsed(&all, "Settings")?,
        microphones: parsed(&all, "Microphones")?,
        outputs: parsed(&all, "Outputs")?,
        models: parsed(&all, "Models")?,
        voices: parsed(&all, "Voices")?,
    })
}

/// A property's JSON.
fn parsed<T: DeserializeOwned>(all: &Properties, name: &str) -> Result<T, Error> {
    let text: String = value(all, name).unwrap_or_default();
    serde_json::from_str(&text).map_err(|e| {
        Error::Failed(format!(
            "The skyarch daemon is of another version: {name}: {e}."
        ))
    })
}

/// What a signal of the object says to a window.
fn told(bus: &Connection, message: &Message) -> zbus::Result<Option<Told>> {
    let body = message.body();
    let header = message.header();
    Ok(match header.member().map(|m| m.as_str()) {
        Some("PropertiesChanged") => {
            let (_, changed, _): (String, HashMap<String, OwnedValue>, Vec<String>) =
                body.deserialize()?;
            // These change many times while something is said, and aren't shown.
            changed
                .keys()
                .any(|name| !matches!(name.as_str(), "Transcript" | "Utterance"))
                .then(|| Told::Now(read(bus).map(Box::new)))
        }
        Some("Progress") => {
            let (job, done, total) = body.deserialize()?;
            Some(Told::Progress { job, done, total })
        }
        Some("Done") => {
            let (job, ok, message) = body.deserialize()?;
            Some(Told::Done { job, ok, message })
        }
        Some("Level") => Some(Told::Level(body.deserialize()?)),
        Some("Tested") => {
            let (number, ok, text) = body.deserialize()?;
            Some(Told::Tested { number, ok, text })
        }
        _ => None,
    })
}

impl Voice for Voice1 {
    fn follow(&self) -> Result<Receiver<Told>, Error> {
        let bus = self.bus()?;
        Ok(bus::hear(&bus.clone(), SERVICE, PATH, move |message| {
            let told = match message {
                None => Some(Told::Now(read(&bus).map(Box::new))),
                // One that can't be read is of another version, and says nothing here.
                Some(message) => told(&bus, message).unwrap_or_default(),
            };
            told.into_iter().collect()
        }))
    }

    fn set(&self, setting: &str, value: &str) -> Result<(), Error> {
        self.call("Set", &(setting, value))
    }

    fn download(&self, id: &str) -> Result<u32, Error> {
        self.call("Download", &(id,))
    }

    fn cancel_download(&self, job: u32) -> Result<(), Error> {
        self.call("CancelDownload", &(job,))
    }

    fn remove(&self, id: &str) -> Result<(), Error> {
        self.call("Remove", &(id,))
    }

    fn test(&self) -> Result<u32, Error> {
        self.call("Test", &())
    }

    fn end_test(&self, number: u32) -> Result<(), Error> {
        self.call("EndTest", &(number,))
    }

    fn sample(&self, voice: &str, speed: f64) -> Result<(), Error> {
        self.call("Sample", &(voice, speed))
    }
}

/// A stand-in: downloads end at once, a test hears a made-up sentence.
#[derive(Debug, Clone, Default)]
pub struct MadeUp(Arc<Mutex<Pretended>>);

#[derive(Debug, Default)]
struct Pretended {
    now: Now,
    jobs: u32,
    told: Vec<Sender<Told>>,
}

impl MadeUp {
    pub fn new(now: Now) -> MadeUp {
        MadeUp(Arc::new(Mutex::new(Pretended {
            now,
            ..Pretended::default()
        })))
    }

    /// One with a microphone, two speech models and a voice, none of them downloaded.
    pub fn untouched() -> MadeUp {
        let device = |name: &str| Device {
            id: name.to_lowercase(),
            name: name.into(),
            default: true,
            used: true,
            ..Device::default()
        };
        let model = |id: &str, name: &str, about: &str, size| Model {
            id: id.into(),
            name: name.into(),
            about: about.into(),
            size,
            languages: vec!["en".into(), "de".into()],
            licence: "MIT".into(),
            ..Model::default()
        };
        let problem = |code: &str, words: &str| Problem {
            code: code.into(),
            words: words.into(),
        };
        MadeUp::new(Now {
            state: "unavailable".into(),
            microphone_open: false,
            hearing: problem("no-model", "There is no speech model yet."),
            speaking: problem("no-voice", "There is no voice yet."),
            settings: Settings {
                on: true,
                language: None,
                language_used: "en".into(),
                stop: "always".into(),
                interrupt: false,
                speak: "spoken".into(),
                speed: 1.0,
                talk_key: DEFAULT.into(),
                dictation_key: DICTATION.into(),
            },
            microphones: vec![device("Built-in microphone")],
            outputs: vec![device("Speakers")],
            models: vec![
                model("base", "Base", "Quick on most computers", 147_951_465),
                model("small", "Small", "More exact, but slower", 487_601_967),
            ],
            voices: vec![model("amy", "Amy", "English (UK)", 63_201_294)],
        })
    }

    fn lock(&self) -> MutexGuard<'_, Pretended> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tell(&self, told: &Told) {
        self.lock()
            .told
            .retain(|to| to.send_blocking(told.clone()).is_ok());
    }

    fn change(&self, change: impl FnOnce(&mut Now)) {
        let now = {
            let mut pretended = self.lock();
            change(&mut pretended.now);
            pretended.now.clone()
        };
        self.tell(&Told::Now(Ok(Box::new(now))));
    }
}

impl Voice for MadeUp {
    fn follow(&self) -> Result<Receiver<Told>, Error> {
        let (sender, told) = async_channel::unbounded();
        let mut pretended = self.lock();
        let _ = sender.send_blocking(Told::Now(Ok(Box::new(pretended.now.clone()))));
        pretended.told.push(sender);
        Ok(told)
    }

    fn set(&self, setting: &str, value: &str) -> Result<(), Error> {
        self.change(|now| {
            let settings = &mut now.settings;
            match setting {
                "on" => settings.on = value == "true",
                "stop" => settings.stop = value.into(),
                "interrupt" => settings.interrupt = value == "true",
                "speak" => settings.speak = value.into(),
                "speed" => settings.speed = value.parse().unwrap_or(1.0),
                "talk_key" => settings.talk_key = value.into(),
                "dictation_key" => settings.dictation_key = value.into(),
                "language" => settings.language = (!value.is_empty()).then(|| value.into()),
                "model" => choose(&mut now.models, value),
                "voice" => choose(&mut now.voices, value),
                _ => {}
            }
        });
        Ok(())
    }

    fn download(&self, id: &str) -> Result<u32, Error> {
        let job = {
            let mut pretended = self.lock();
            pretended.jobs += 1;
            pretended.jobs
        };
        self.change(|now| {
            for (list, problem) in [
                (&mut now.models, &mut now.hearing),
                (&mut now.voices, &mut now.speaking),
            ] {
                if let Some(got) = list.iter_mut().find(|m| m.id == id) {
                    got.downloaded = true;
                    choose(list, id);
                    *problem = Problem::default();
                }
            }
            if now.hearing.is_none() {
                now.state = "ready".into();
            }
        });
        self.tell(&Told::Done {
            job,
            ok: true,
            message: id.into(),
        });
        Ok(job)
    }

    fn cancel_download(&self, _job: u32) -> Result<(), Error> {
        Ok(())
    }

    fn remove(&self, id: &str) -> Result<(), Error> {
        self.change(|now| {
            for model in now.models.iter_mut().chain(&mut now.voices) {
                if model.id == id {
                    (model.downloaded, model.chosen) = (false, false);
                }
            }
        });
        Ok(())
    }

    fn test(&self) -> Result<u32, Error> {
        self.change(|now| (now.state, now.microphone_open) = ("testing".into(), true));
        self.tell(&Told::Level(0.6));
        self.change(|now| (now.state, now.microphone_open) = ("ready".into(), false));
        self.tell(&Told::Tested {
            number: 1,
            ok: true,
            text: "Open the browser, please.".into(),
        });
        Ok(1)
    }

    fn end_test(&self, _number: u32) -> Result<(), Error> {
        Ok(())
    }

    fn sample(&self, _voice: &str, _speed: f64) -> Result<(), Error> {
        Ok(())
    }
}

fn choose(list: &mut [Model], id: &str) {
    for model in list {
        model.chosen = model.id == id && model.downloaded;
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;

    use zbus::blocking::connection::Builder;
    use zbus::object_server::SignalEmitter;
    use zbus::{fdo, interface};

    use super::*;

    fn problem(code: &str) -> Problem {
        Problem {
            code: code.into(),
            words: "words".into(),
        }
    }

    #[test]
    fn what_the_computer_lacks_holds_nobody_up() {
        let hears = |code: &str| {
            let now = Now {
                hearing: problem(code),
                ..Now::default()
            };
            now.hearing_stands()
        };
        assert_eq!(hears(""), Standing::Settled);
        assert_eq!(hears("off"), Standing::Settled);
        assert_eq!(hears("no-model"), Standing::Open);
        assert_eq!(hears("muted"), Standing::Open);
        // The last is one of a later daemon.
        for code in ["no-microphone", "no-sound", "no-recognition", "newer"] {
            assert_eq!(hears(code), Standing::Unable, "{code}");
        }
        // With the shell not running, or a locked screen, by whether there is a speech model.
        for code in ["locked", "no-sign"] {
            assert_eq!(hears(code), Standing::Open, "{code}");
            let now = Now {
                hearing: problem(code),
                models: vec![Model {
                    chosen: true,
                    ..Model::default()
                }],
                ..Now::default()
            };
            assert_eq!(now.hearing_stands(), Standing::Settled, "{code}");
        }
        let speaks = |code: &str, speak: &str| {
            let mut now = Now {
                speaking: problem(code),
                ..Now::default()
            };
            now.settings.speak = speak.into();
            now.speaking_stands()
        };
        assert_eq!(speaks("no-voice", "spoken"), Standing::Open);
        assert_eq!(speaks("no-voice", "never"), Standing::Settled, "turned off");
        assert_eq!(speaks("", "always"), Standing::Settled);
        assert_eq!(speaks("not-available", "spoken"), Standing::Unable);
        assert_eq!(speaks("no-output", "spoken"), Standing::Unable);
        assert_eq!(speaks("no-synthesis", "spoken"), Standing::Unable);
        assert_eq!(speaks("language", "spoken"), Standing::Open);
        assert_eq!(speaks("locked", "spoken"), Standing::Open);
        // A voice can be tried before answers are spoken, once there is one.
        let mut now = Now {
            speaking: problem("off"),
            ..Now::default()
        };
        assert!(!now.can_sample());
        now.voices.push(Model {
            chosen: true,
            ..Model::default()
        });
        assert!(now.can_sample());
        now.speaking = problem("no-output");
        assert!(!now.can_sample());
    }

    #[test]
    fn languages_have_names_where_the_computer_knows_them() {
        let known = |id: &str, name: &str| Language {
            id: id.into(),
            name: name.into(),
        };
        let known = [
            known("de_CH.UTF-8", "Deutsch (Schweiz), Swiss High German"),
            known("nb_NO.UTF-8", "Norsk bokmål (Norge)"),
        ];
        let model = |languages: &[&str]| Model {
            languages: languages.iter().map(|&code| code.into()).collect(),
            ..Model::default()
        };
        let now = Now {
            models: vec![model(&["no", "de", "yi"]), model(&["de"])],
            ..Now::default()
        };
        let languages = now.languages(&known);
        let shown: Vec<_> = languages
            .iter()
            .map(|(code, name)| (code.as_str(), name.as_str()))
            .collect();
        assert_eq!(
            shown,
            [("de", "Deutsch"), ("no", "Norsk bokmål"), ("yi", "yi")]
        );
    }

    struct Daemon;
    #[interface(name = "ai.skyarch.Voice1")]
    impl Daemon {
        #[zbus(property)]
        fn state(&self) -> String {
            "ready".into()
        }
        #[zbus(property)]
        fn microphone_open(&self) -> bool {
            false
        }
        #[zbus(property)]
        fn hearing_problem(&self) -> (String, String) {
            Default::default()
        }
        #[zbus(property)]
        fn speaking_problem(&self) -> (String, String) {
            ("no-voice".into(), "there is no voice yet".into())
        }
        #[zbus(property)]
        fn transcript(&self) -> String {
            String::new()
        }
        #[zbus(property)]
        fn settings(&self) -> String {
            r#"{"on":true,"microphone":null,"output":null,"language":null,"model":null,
                "stop":"always","interrupt":true,"speak":"spoken","voice":null,"speed":1.5,"language_used":"en"}"#
                .into()
        }
        #[zbus(property)]
        fn microphones(&self) -> String {
            r#"[{"id":"a","name":"A","default":true,"muted":false,"chosen":false,"used":true}]"#
                .into()
        }
        #[zbus(property)]
        fn outputs(&self) -> String {
            "[]".into()
        }
        #[zbus(property)]
        fn models(&self) -> String {
            r#"[{"id":"base","name":"Base","about":"quick","size":147951465,"languages":["en"],
                 "licence":"MIT","source":"https://huggingface.co/x","downloaded":true,
                 "chosen":true,"job":null},
                {"id":"small","name":"Small","about":"","size":1,"languages":[],"licence":"MIT",
                 "source":"","downloaded":false,"chosen":false,"job":7}]"#
                .into()
        }
        #[zbus(property)]
        fn voices(&self) -> String {
            "[]".into()
        }
        fn set(&self, setting: String, _value: String) -> fdo::Result<()> {
            Err(fdo::Error::Failed(format!(
                "there is no setting {setting:?}"
            )))
        }
        async fn test(
            &self,
            #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        ) -> fdo::Result<u32> {
            // The first is only for whoever shows what is said.
            self.transcript_changed(&emitter).await?;
            emitter.level(0.5).await?;
            self.state_changed(&emitter).await?;
            emitter.tested(3, true, "Hello.").await?;
            Ok(3)
        }
        #[zbus(signal)]
        async fn level(emitter: &SignalEmitter<'_>, level: f64) -> zbus::Result<()>;
        #[zbus(signal)]
        async fn tested(
            emitter: &SignalEmitter<'_>,
            number: u32,
            ok: bool,
            text: &str,
        ) -> zbus::Result<()>;
    }

    /// The daemon, with voice or without.
    fn daemon(speaks: bool) -> (Connection, Voice1) {
        let (theirs, ours) = UnixStream::pair().unwrap();
        let serving = std::thread::spawn(move || {
            let path = if speaks { PATH } else { "/ai/skyarch/Agent1" };
            Builder::async_io_unix_stream(theirs)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .serve_at(path, Daemon)
                .unwrap()
                .build()
                .unwrap()
        });
        let bus = Builder::async_io_unix_stream(ours).p2p().build().unwrap();
        (serving.join().unwrap(), Voice1::on(bus))
    }

    #[test]
    fn the_daemon_is_read_and_heard() {
        let (_service, voice) = daemon(true);
        let told = voice.follow().unwrap();
        let Ok(Told::Now(Ok(now))) = told.recv_blocking() else {
            panic!("nothing was read");
        };
        assert!(now.hearing.is_none() && now.state == "ready" && !now.microphone_open);
        assert_eq!(now.speaking.words, "There is no voice yet.");
        assert_eq!(
            (now.settings.speed, now.settings.language.as_ref()),
            (1.5, None)
        );
        assert!(now.microphones[0].used);
        assert!(now.models[0].chosen && now.is_downloading());

        assert_eq!(voice.test(), Ok(3));
        assert_eq!(told.recv_blocking(), Ok(Told::Level(0.5)));
        assert_eq!(told.recv_blocking(), Ok(Told::Now(Ok(now))));
        assert_eq!(
            told.recv_blocking(),
            Ok(Told::Tested {
                number: 3,
                ok: true,
                text: "Hello.".into()
            })
        );
        assert_eq!(
            voice.set("tone", "high"),
            Err(Error::Failed("There is no setting \"tone\".".into()))
        );
    }

    #[test]
    fn a_daemon_without_voice_is_one_line() {
        let (_service, voice) = daemon(false);
        let told = voice.follow().unwrap().recv_blocking();
        let Ok(Told::Now(Err(Error::Failed(why)))) = told else {
            panic!("{told:?}");
        };
        assert_eq!(why, "This version of skyarch can't be spoken to yet.");
    }

    #[test]
    fn the_stand_in_goes_through_a_setup() {
        let voice = MadeUp::untouched();
        let told = voice.follow().unwrap();
        let now = |told: Told| match told {
            Told::Now(Ok(now)) => *now,
            other => panic!("{other:?}"),
        };
        let first = now(told.recv_blocking().unwrap());
        assert_eq!(first.hearing_stands(), Standing::Open);
        assert_eq!(first.speaking_stands(), Standing::Open);
        voice.download("base").unwrap();
        let after = now(told.recv_blocking().unwrap());
        assert_eq!(after.hearing_stands(), Standing::Settled);
        assert_eq!(after.speaking_stands(), Standing::Open);
        assert!(after.models[0].chosen);
        assert!(matches!(
            told.recv_blocking(),
            Ok(Told::Done { ok: true, .. })
        ));
        voice.set("speak", "never").unwrap();
        let last = now(told.recv_blocking().unwrap());
        assert_eq!(last.speaking_stands(), Standing::Settled);
    }
}
