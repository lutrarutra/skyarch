//! `ai.skyarch.Voice1` at `/ai/skyarch/Voice1`: talking with the agent, for the shell, the settings
//! and the first login.
//!
//! Properties:
//!
//! - `State`: `off`, `unavailable` (see `HearingProblem`), `ready`, `listening`, `recognising`,
//!   `testing`, `awaiting-stop` (the agent works, and "stop" is all that is listened for).
//!   `MicrophoneOpen`: whether the microphone is open, for whatever reason; it is never open while
//!   this is false.
//! - `HearingProblem`, `SpeakingProblem` → `(ss)`: why the agent can't hear or speak, as a code and in
//!   words; both empty when it can. Codes: `off`, `locked` (the lock screen is up), `no-sign` (nobody
//!   called `ShowsSign`), `no-recognition` (built without), `processor`,
//!   `no-sound` (no sound server), `no-microphone`, `muted` (the microphone or the output), `no-model`,
//!   `no-output`, `no-voice`, `no-synthesis` (built without), `language` (the voice doesn't speak the
//!   language that is set, or the latest answer's), `failed`.
//! - `Speaking`: whether something is being said. The microphone is open meanwhile only with `interrupt`.
//! - `Utterance`: the number of the latest request that was begun to be spoken, which `Heard` gives. A
//!   change of it is the moment to note the chat it is for: the person may go elsewhere until it is
//!   made out. The daemon notes the workspace and the window in front of them then.
//! - `Transcript`: what is heard, while it is said, until it is asked or for a few seconds. Those who
//!   called `ShowsSign` can read it and are told of its changes; it is empty for everybody else.
//! - `Dictating`: the name of the app that what is said now is typed into, once the dictation key was
//!   pressed and a field was found; else empty.
//! - `Settings` (JSON): `on`, `microphone`, `output`, `language`, `model`, `stop`, `interrupt`, `speak`,
//!   `voice`, `speed`, `talk_key`, `dictation_key`, as `Set` takes them (null: left to skyarch), and
//!   `language_used`.
//! - `Microphones`, `Outputs` (JSON): each with `id`, `name`, `default` (the system's), `muted`,
//!   `bluetooth`, `chosen` (in the settings) and `used` (the one that is taken now). They follow what
//!   is plugged in.
//! - `Models` (JSON): the speech models, the recommended one first: `id`, `name`, `about`, `size` in
//!   bytes, `languages`, `licence`, `source`, `downloaded`, `chosen` (the one that hears), and `job`
//!   while it is downloading, else null.
//! - `Voices` (JSON): the same for the voices.
//!
//! Methods:
//!
//! - `Set(setting, value)`: `on` (`true`, `false`: whether the microphone may ever be opened),
//!   `microphone`, `output`, `language`, `model`, `voice` (an ID, or empty to leave it to skyarch),
//!   `stop` (while which requests the microphone is open for "stop", without the key: ten minutes at
//!   most, not while they only wait for an approval, and with a Bluetooth microphone only for
//!   `always`; it stops those requests only) and `speak`
//!   (which answers are spoken), each `always`, `spoken` (for requests that were spoken) or `never`,
//!   `interrupt` (`true`, `false`: whether the microphone is open while an answer to those requests is
//!   spoken, too, and any word ends it; else it is shut then), `speed` (0.5 to 2), `talk_key` (as
//!   Hyprland's config names it: `SUPER + t`, `Caps_Lock`, `mouse:275`; empty: Super + T. The error says why
//!   one can't be it. It is kept with the keyboard's settings) and `dictation_key` (likewise; empty: Super + D).
//! - `Download(id)` → job: gets a speech model or a voice, checked against its SHA-256.
//!   `Progress(job, done, total)` tells how it goes, a few times a second at most, and
//!   `Done(job, ok, message)` ends it. `CancelDownload(job)` stops it; downloading it again goes on
//!   from there. `Remove(id)` deletes it.
//! - `ShowsSign()`: the caller shows people whenever `MicrophoneOpen` is true, over fullscreen windows
//!   too. The microphone opens only while somebody who said so is on the bus. Refused for all but the
//!   shell, the process that is `ai.skyarch.Shell` on the bus: another program could say it and show
//!   nothing.
//! - `Start()` listens for a request until it is quiet, as a tap on the talk key does (Super+T unless another was chosen, held to
//!   talk or tapped; `hl.dsp.global("ai.skyarch:talk")` in the Hyprland config). `Finish()` ends it
//!   sooner, `Cancel()` drops it, as Super+Escape does (`ai.skyarch:cancel`). `Heard(utterance, text)` is what was said, told to those
//!   who called `ShowsSign` and nobody else, and `Missed(code,
//!   words)` that nothing came of it: a code of `HearingProblem`'s, `nothing-heard`, `by-hand` (a
//!   "yes" while an approval or a question of the agent's waits), `too-long` (over a minute; what was said is in `Transcript`), or
//!   `failed`.
//! - There is no method that begins dictation: only the person's key does (`hl.dsp.global("ai.skyarch:dictate")`), held or
//!   tapped as the talk key. What is said then is typed into the field that had the keyboard, and never asked. `Missed` may say
//!   `no-field`, `password`, `moved` or `by-hand` (something is asked of the person) then. `Kept(text, why)`, told as
//!   `Heard` is, has what couldn't be typed, for the person to copy; both empty: they dropped it, or the screen is
//!   locked.
//! - `AskIn(utterance, chat, agent, model, effort, attached)` → `(number, waits)`: sends what was heard, once, as
//!   `Messages1.Send` sends what was typed: where the chat's agent works, it is a message for that; its `Started` names `voice` as the actor. The shell does this
//!   at `Heard`, and within five seconds, and nobody else can: without a shell nothing is asked. "Stop" stops what runs instead, and
//!   is not told as `Heard`; where nothing runs, `Missed` says `nothing-runs`.
//! - `ChatClosed(chat)`: the person closed that chat of the shell's; what it asked goes on, but "stop"
//!   is no longer listened for because of it.
//! - `Test()` → number: listens to one sentence and asks nothing. `Level(level)`, from 0 to 1, tells
//!   how loud it is, about 30 times a second: the caller while it runs, and those who called `ShowsSign` also of a
//!   request and of what skyarch says; `Tested(number, ok, text)` is what was heard, or why
//!   nothing was, told to the caller of `Test` alone. `EndTest(number)` ends the caller's test and no
//!   request, for when the window that shows it is closed; it ends with the program that began it, too.
//! - `Sample(voice, speed)`: says a sentence in a voice (empty: the one chosen), whether answers are
//!   spoken or not. `Quiet()` ends what is said, as the talk key does, `Start`, `Test`, `Cancel` and
//!   `Agent1.Stop`.
//! - `ChatInFront(chat)`: the shell's chat that the person looks at (empty: none). What is said about
//!   another begins with which request it is about. For the shell alone.
//!
//! What is heard and said is never written to disk, nor to a log; the settings' changes are logged.

use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};
use std::thread::{Builder, JoinHandle};

use serde_json::json;
use skyarch_models::Paths;
use zbus::blocking::Connection;
use zbus::blocking::fdo::DBusProxy;
use zbus::message::Header;
use zbus::names::BusName;
use zbus::object_server::SignalEmitter;
use zbus::{fdo, interface};

use super::messages::Messages1;
use super::pictures;
use crate::approvals::Approvals;
use crate::audit;
use crate::chats::Chats;
use crate::messages::Spoken;
use crate::server::Job;
use crate::voice::{Event, Problem, Shown, Voice};

pub const PATH: &str = "/ai/skyarch/Voice1";

type Result<T> = std::result::Result<T, fdo::Error>;

/// The object on the bus.
#[derive(Debug)]
pub struct Voice1 {
    voice: Arc<Voice>,
    /// Where changes are told, once there is a bus to tell.
    bus: Arc<OnceLock<Connection>>,
    /// Which what was heard is sent with, as what is typed.
    messages: Messages1,
}

impl Voice1 {
    pub fn new(paths: Paths, jobs: Sender<Job>, running: Arc<Chats>, waiting: Approvals) -> Voice1 {
        let bus = Arc::new(OnceLock::<Connection>::new());
        let told = bus.clone();
        let agent = Some((running.clone(), waiting));
        let voice = Voice::new(paths, agent, move |event| {
            if let Some(connection) = told.get()
                && let Err(e) = tell(connection, event)
            {
                eprintln!("skyarchd: could not tell the bus about voice: {e}");
            }
        });
        Voice1 {
            voice: Arc::new(voice),
            bus,
            messages: Messages1::new(jobs, running),
        }
    }

    pub fn voice(&self) -> Arc<Voice> {
        self.voice.clone()
    }

    /// What to call with the connection this is served on: it tells changes there from then on.
    pub fn starter(&self) -> impl FnOnce(&Connection) + use<> {
        let (voice, bus) = (self.voice.clone(), self.bus.clone());
        move |connection| {
            let _ = bus.set(connection.clone());
            if let Err(e) = voice.listen().and_then(|()| voice.watch()) {
                eprintln!("skyarchd: nothing can be heard: {e}");
            }
        }
    }
}

fn tell(connection: &Connection, event: Event) -> zbus::Result<()> {
    let object = connection.object_server().interface::<_, Voice1>(PATH)?;
    let emitter = object.signal_emitter();
    zbus::block_on(async {
        match event {
            Event::Changed(before) => {
                let voice = object.get();
                let now = voice.voice.shown();
                voice.tell_changed(&before, &now, emitter).await
            }
            // When somebody speaks is nobody else's business.
            Event::Level(level) => {
                let names = object.get().voice.sees_loudness();
                for name in names {
                    Voice1::level(&to(emitter, name)?, level).await?;
                }
                Ok(())
            }
            // What was said isn't for everybody on the bus: here, in `Transcript` and in `Tested`.
            Event::Heard { utterance, text } => {
                let shells = object.get().voice.signs();
                for shell in shells {
                    Voice1::heard(&to(emitter, shell)?, utterance, &text).await?;
                }
                Ok(())
            }
            Event::Kept { text, why } => {
                let shells = object.get().voice.signs();
                for shell in shells {
                    Voice1::kept(&to(emitter, shell)?, &text, &why).await?;
                }
                Ok(())
            }
            Event::Missed(Problem { code, words }) => Voice1::missed(emitter, code, &words).await,
            Event::Tested {
                number,
                by,
                ok,
                text,
            } => match by {
                Some(by) => Voice1::tested(&to(emitter, by)?, number, ok, &text).await,
                None => Ok(()),
            },
            Event::Progress { job, done, total } => {
                Voice1::progress(emitter, job, done, total).await
            }
            Event::Done { job, ok, message } => Voice1::done(emitter, job, ok, &message).await,
        }
    })
}

/// `emitter` for `name` on the bus alone.
fn to(emitter: &SignalEmitter<'_>, name: String) -> zbus::Result<SignalEmitter<'static>> {
    Ok(emitter.to_owned().set_destination(name.try_into()?))
}

impl Voice1 {
    async fn tell_changed(
        &self,
        before: &Shown,
        now: &Shown,
        emitter: &SignalEmitter<'_>,
    ) -> zbus::Result<()> {
        if before.state != now.state {
            self.state_changed(emitter).await?;
        }
        if before.microphone_open != now.microphone_open {
            self.microphone_open_changed(emitter).await?;
        }
        if before.hearing_problem != now.hearing_problem {
            self.hearing_problem_changed(emitter).await?;
        }
        if before.speaking_problem != now.speaking_problem {
            self.speaking_problem_changed(emitter).await?;
        }
        if before.speaking != now.speaking {
            self.speaking_changed(emitter).await?;
        }
        if before.utterance != now.utterance {
            self.utterance_changed(emitter).await?;
        }
        if before.transcript != now.transcript {
            for shell in self.voice.signs() {
                self.transcript_changed(&to(emitter, shell)?).await?;
            }
        }
        if before.dictating != now.dictating {
            self.dictating_changed(emitter).await?;
        }
        if before.settings != now.settings {
            self.settings_changed(emitter).await?;
        }
        if before.microphones != now.microphones {
            self.microphones_changed(emitter).await?;
        }
        if before.outputs != now.outputs {
            self.outputs_changed(emitter).await?;
        }
        if before.models != now.models {
            self.models_changed(emitter).await?;
        }
        if before.voices != now.voices {
            self.voices_changed(emitter).await?;
        }
        Ok(())
    }

    /// Runs `work` off the bus's thread.
    async fn off_thread<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Arc<Voice>) -> std::result::Result<T, String> + Send + 'static,
    ) -> Result<T> {
        let voice = self.voice.clone();
        blocking::unblock(move || work(&voice))
            .await
            .map_err(fdo::Error::Failed)
    }
}

/// `name` shows the sign from now on, until it leaves the bus.
fn follow_sign(
    voice: &Arc<Voice>,
    connection: &Connection,
    name: &str,
) -> std::result::Result<(), String> {
    if voice.has_sign(name) {
        return Ok(());
    }
    let gone = gone(connection, name)?;
    let thread = Builder::new().name("sign".into());
    hold_sign(voice, name, thread, gone).map_err(|e| e.to_string())?;
    Ok(())
}

/// The tests of `name` end when it leaves the bus.
fn follow_tester(
    voice: &Arc<Voice>,
    connection: &Connection,
    name: &str,
) -> std::result::Result<(), String> {
    if !voice.watches_tester(name) {
        return Ok(());
    }
    let of = Arc::downgrade(voice);
    let its = name.to_owned();
    let watched = gone(connection, name).and_then(|gone| {
        let thread = Builder::new().name("tester".into());
        let watching = thread.spawn(move || {
            gone();
            if let Some(voice) = of.upgrade() {
                voice.tester_gone(&its);
            }
        });
        watching.map(|_| ()).map_err(|e| e.to_string())
    });
    // Gone already, or it can't be known when it goes.
    if watched.is_err() {
        voice.tester_gone(name);
    }
    watched
}

/// What returns when `name`, a unique one, leaves the bus; an error if it isn't there.
fn gone(
    connection: &Connection,
    name: &str,
) -> std::result::Result<impl FnOnce() + Send + use<>, String> {
    let words = |e: &dyn std::fmt::Display| e.to_string();
    let bus = DBusProxy::new(connection).map_err(|e| words(&e))?;
    // Followed before it is looked for: it can't go unseen between the two.
    let changes = bus
        .receive_name_owner_changed_with_args(&[(0, name)])
        .map_err(|e| words(&e))?;
    let there = BusName::try_from(name).map_err(|e| words(&e))?;
    if !bus.name_has_owner(there).map_err(|e| words(&e))? {
        return Err(format!("{name} is gone"));
    }
    // A unique name has one owner, ever: the first change is that it is gone. So is it if the bus is.
    Ok(move || {
        let mut changes = changes;
        let _ = changes.next();
    })
}

/// `name` shows the sign until `gone` returns, which `thread` waits for.
fn hold_sign(
    voice: &Arc<Voice>,
    name: &str,
    thread: Builder,
    gone: impl FnOnce() + Send + 'static,
) -> std::io::Result<JoinHandle<()>> {
    // Before the thread: it may be gone by now, and is to be taken off after it was put on.
    voice.shows_sign(name);
    let of = Arc::downgrade(voice);
    let its = name.to_owned();
    let watching = thread.spawn(move || {
        gone();
        if let Some(voice) = of.upgrade() {
            voice.sign_gone(&its);
        }
    });
    if watching.is_err() {
        voice.sign_gone(name);
    }
    watching
}

fn pair(problem: Problem) -> (String, String) {
    (problem.code.into(), problem.words)
}

#[interface(name = "ai.skyarch.Voice1")]
impl Voice1 {
    #[zbus(property)]
    fn state(&self) -> String {
        self.voice.shown().state.into()
    }

    #[zbus(property)]
    fn microphone_open(&self) -> bool {
        self.voice.shown().microphone_open
    }

    #[zbus(property)]
    fn hearing_problem(&self) -> (String, String) {
        pair(self.voice.shown().hearing_problem)
    }

    #[zbus(property)]
    fn speaking_problem(&self) -> (String, String) {
        pair(self.voice.shown().speaking_problem)
    }

    #[zbus(property)]
    fn speaking(&self) -> bool {
        self.voice.shown().speaking
    }

    #[zbus(property)]
    fn utterance(&self) -> u32 {
        self.voice.shown().utterance
    }

    #[zbus(property)]
    fn transcript(&self, #[zbus(header)] header: Option<Header<'_>>) -> String {
        // Without a header it is read for `transcript_changed`.
        let asks = header
            .as_ref()
            .map(|h| h.sender().map(|name| name.as_str()));
        let may = match asks {
            None => true,
            Some(name) => name.is_some_and(|name| self.voice.has_sign(name)),
        };
        if may {
            self.voice.shown().transcript
        } else {
            String::new()
        }
    }

    #[zbus(property)]
    fn dictating(&self) -> String {
        self.voice.shown().dictating
    }

    #[zbus(property)]
    fn settings(&self) -> String {
        self.voice.shown().settings
    }

    #[zbus(property)]
    fn microphones(&self) -> String {
        self.voice.shown().microphones
    }

    #[zbus(property)]
    fn outputs(&self) -> String {
        self.voice.shown().outputs
    }

    #[zbus(property)]
    fn models(&self) -> String {
        self.voice.shown().models
    }

    #[zbus(property)]
    fn voices(&self) -> String {
        self.voice.shown().voices
    }

    async fn set(
        &self,
        setting: String,
        value: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        let peer = super::peer(&header, connection).await.ok();
        let fields = json!({ "setting": setting, "value": value });
        self.off_thread(move |voice| voice.set(&setting, &value))
            .await?;
        audit::aside("voice", peer.as_ref(), fields);
        Ok(())
    }

    async fn download(&self, id: String) -> Result<u32> {
        self.off_thread(move |voice| voice.download(&id)).await
    }

    async fn cancel_download(&self, job: u32) -> Result<()> {
        self.off_thread(move |voice| voice.cancel_download(job))
            .await
    }

    async fn remove(&self, id: String) -> Result<()> {
        self.off_thread(move |voice| voice.remove(&id)).await
    }

    async fn start(&self) -> Result<()> {
        self.off_thread(|voice| voice.start()).await
    }

    async fn shows_sign(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        let Some(name) = header.sender().map(|name| name.to_owned()) else {
            return Err(fdo::Error::Failed("who shows it isn't on a bus".into()));
        };
        super::shell(&header, connection).await?;
        let connection = Connection::from(connection.clone());
        self.off_thread(move |voice| follow_sign(voice, &connection, name.as_str()))
            .await
    }

    async fn finish(&self) {
        self.voice.finish();
    }

    async fn cancel(&self) {
        self.voice.cancel();
    }

    async fn chat_closed(&self, chat: String) {
        self.voice.chat_closed(&chat);
    }

    async fn test(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<u32> {
        let by = header.sender().map(|name| name.to_string());
        let connection = Connection::from(connection.clone());
        self.off_thread(move |voice| {
            // Before it is followed: gone by then, it ends all the same.
            let number = voice.test(by.clone())?;
            if let Some(by) = by {
                follow_tester(voice, &connection, &by)?;
            }
            Ok(number)
        })
        .await
    }

    async fn end_test(&self, number: u32, #[zbus(header)] header: Header<'_>) {
        let by = header.sender().map(|name| name.as_str());
        self.voice.end_test(number, by);
    }

    #[allow(clippy::too_many_arguments)]
    async fn ask_in(
        &self,
        utterance: u32,
        chat: String,
        agent: String,
        model: String,
        effort: String,
        attached: Vec<u32>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<(u32, String)> {
        let peer = super::shell(&header, connection).await?;
        // As with what is typed: only the session's own shell reaches an agent that works.
        let steers = pictures::is_shell(peer.pid, connection).await;
        let steers = steers.unwrap_or(false);
        if !steers && !attached.is_empty() {
            return Err(fdo::Error::AccessDenied(
                "only the running shell attaches".into(),
            ));
        }
        let (request, place) = self.voice.take_heard(utterance).ok_or_else(|| {
            fdo::Error::InvalidArgs(format!("nothing is waiting to be asked as {utterance}"))
        })?;
        let (who, spoken) = (
            [agent.as_str(), &model, &effort],
            Some(Spoken {
                place: place.map(Box::new),
            }),
        );
        self.messages
            .send_as(
                peer,
                &chat,
                &request,
                who,
                &attached,
                Vec::new(),
                spoken,
                steers,
            )
            .map(|(number, waits)| (number, waits.to_owned()))
            .map_err(fdo::Error::Failed)
    }

    async fn sample(&self, voice: String, speed: f64) -> Result<()> {
        self.off_thread(move |mouth| mouth.sample(&voice, speed))
            .await
    }

    async fn quiet(&self) {
        self.voice.quiet();
    }

    async fn chat_in_front(
        &self,
        chat: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        super::shell(&header, connection).await?;
        self.voice.in_front(&chat);
        Ok(())
    }

    #[zbus(signal)]
    async fn level(emitter: &SignalEmitter<'_>, level: f64) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn heard(emitter: &SignalEmitter<'_>, utterance: u32, text: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn kept(emitter: &SignalEmitter<'_>, text: &str, why: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn missed(emitter: &SignalEmitter<'_>, code: &str, words: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn tested(
        emitter: &SignalEmitter<'_>,
        number: u32,
        ok: bool,
        text: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn progress(
        emitter: &SignalEmitter<'_>,
        job: u32,
        done: u64,
        total: u64,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn done(
        emitter: &SignalEmitter<'_>,
        job: u32,
        ok: bool,
        message: &str,
    ) -> zbus::Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::SHELL_CLASS;
    #[cfg(feature = "speech")]
    use crate::voice::{ears::Input, hearing::Message};
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixStream;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    use zbus::blocking::connection::Builder as Bus;
    use zbus::blocking::{MessageIterator, Proxy};
    use zbus::zvariant::Value;

    /// Another process that has the shell's name: this test's program again, which waits.
    fn another_shell() -> std::process::Child {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "--nocapture"])
            .arg("bus::voice::tests::has_the_name_of_the_shell")
            .env("SKYARCH_TEST_NAME", SHELL_CLASS)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        assert!(out.lines().any(|line| line.unwrap().contains("named")));
        child
    }

    #[test]
    #[ignore = "the other process of a_sign_goes_with_its_program"]
    fn has_the_name_of_the_shell() {
        if let Ok(name) = std::env::var("SKYARCH_TEST_NAME") {
            let connection = Connection::session().unwrap();
            connection.request_name(name).unwrap();
            println!("named");
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    /// `dbus-run-session -- cargo test … -- --ignored a_sign_goes_with_its_program`.
    #[test]
    #[ignore = "needs a session bus of its own"]
    fn a_sign_goes_with_its_program() {
        let folder = std::env::temp_dir().join(format!("skyarch-sign-{}", std::process::id()));
        let running = Arc::new(Chats::default());
        let waiting = Approvals::new(running.clone());
        let (jobs, _queue) = std::sync::mpsc::channel();
        let object = Voice1::new(Paths::under(&folder), jobs, running, waiting);
        let (bus, voice) = (object.bus.clone(), object.voice());
        let daemon = Bus::session().unwrap();
        let daemon = daemon.serve_at(PATH, object).unwrap().build().unwrap();
        bus.set(daemon.clone()).unwrap();
        voice.locks(Some(false));
        let code = || voice.shown().hearing_problem.code;
        assert_eq!(code(), "no-sign");

        let shell = Connection::session().unwrap();
        let name = daemon.unique_name().unwrap().as_str();
        let called = || {
            let interface = Some("ai.skyarch.Voice1");
            shell.call_method(Some(name), PATH, interface, "ShowsSign", &())
        };
        // Any program could say so: the shell alone is believed, by the process that has its name.
        // Nobody has it, then another program does.
        let refused = || {
            let refused = called().unwrap_err().to_string();
            assert!(refused.contains("only the shell"), "{refused}");
            assert_eq!(code(), "no-sign");
        };
        refused();
        let mut another = another_shell();
        refused();
        another.kill().unwrap();
        another.wait().unwrap();
        let named = Connection::session().unwrap();
        let free = Instant::now();
        while named.request_name(SHELL_CLASS).is_err() {
            assert!(free.elapsed().as_secs() < 5);
            std::thread::sleep(Duration::from_millis(5));
        }
        called().unwrap();
        called().unwrap();
        assert_ne!(code(), "no-sign");

        // What is said goes to it, and not to another that listens to all of this.
        let rule = || zbus::MatchRule::builder().path(PATH).unwrap().build();
        let other = Connection::session().unwrap();
        let mut others = MessageIterator::for_match_rule(rule(), &other, None).unwrap();
        let mut told = MessageIterator::for_match_rule(rule(), &shell, None).unwrap();
        let shows = |to: &Connection| -> String {
            let proxy = zbus::blocking::proxy::Builder::<Proxy<'_>>::new(to)
                .destination(name)
                .unwrap()
                .path(PATH)
                .unwrap()
                .interface("ai.skyarch.Voice1")
                .unwrap()
                .cache_properties(zbus::proxy::CacheProperties::No)
                .build()
                .unwrap();
            proxy.get_property("Transcript").unwrap()
        };
        voice.hears("Open Fire");
        assert_eq!(shows(&shell), "Open Fire");
        assert_eq!(shows(&other), "");
        let text = String::from("Open Firefox.");
        tell(&daemon, Event::Heard { utterance: 3, text }).unwrap();
        for (number, by) in [(5, &shell), (6, &other)] {
            let by = by.unique_name().map(|n| n.to_string());
            let text = String::from("One, two.");
            let tested = Event::Tested {
                number,
                by,
                ok: true,
                text,
            };
            tell(&daemon, tested).unwrap();
        }
        tell(&daemon, Event::Level(0.5)).unwrap();
        // For everybody, and the last.
        tell(&daemon, Event::Missed(Problem::default())).unwrap();
        let until_missed = |messages: &mut MessageIterator| -> Vec<String> {
            messages
                .map(|m| m.unwrap())
                .take_while(|m| m.header().member().is_none_or(|m| m.as_str() != "Missed"))
                .map(|m| {
                    let body = m.body();
                    let member = m.header().member().unwrap().to_string();
                    let says = match member.as_str() {
                        "Level" => body.deserialize::<f64>().unwrap().to_string(),
                        "Tested" => body.deserialize::<(u32, bool, String)>().unwrap().2,
                        "Heard" => body.deserialize::<(u32, String)>().unwrap().1,
                        _ => {
                            let (_, all, _): (String, HashMap<String, Value<'_>>, Vec<String>) =
                                body.deserialize().unwrap();
                            let text = all.get("Transcript").map(|v| v.try_to_owned().unwrap());
                            text.map(|v| String::try_from(v).unwrap())
                                .unwrap_or_default()
                        }
                    };
                    format!("{member} {says}")
                })
                .filter(|said| said != "PropertiesChanged ")
                .collect()
        };
        assert_eq!(
            until_missed(&mut told),
            [
                "PropertiesChanged Open Fire",
                "Heard Open Firefox.",
                "Tested One, two.",
                "Level 0.5"
            ]
        );
        assert_eq!(until_missed(&mut others), ["Tested One, two."]);
        drop((told, others));
        shell.close().unwrap();
        let gone = Instant::now();
        while code() != "no-sign" {
            assert!(gone.elapsed().as_secs() < 5);
            std::thread::sleep(Duration::from_millis(5));
        }
        println!("known after {:?}", gone.elapsed());
    }

    /// `dbus-run-session -- cargo test … -- --ignored a_test_goes_with_its_program`.
    #[cfg(feature = "speech")]
    #[test]
    #[ignore = "needs a session bus of its own"]
    fn a_test_goes_with_its_program() {
        let folder = std::env::temp_dir().join(format!("skyarch-tester-{}", std::process::id()));
        let running = Arc::new(Chats::default());
        let waiting = Approvals::new(running.clone());
        let (jobs, _queue) = std::sync::mpsc::channel();
        let object = Voice1::new(Paths::under(&folder), jobs, running, waiting);
        let voice = object.voice();
        let ears = voice.can_hear();
        let daemon = Bus::session().unwrap();
        let daemon = daemon.serve_at(PATH, object).unwrap().build().unwrap();
        let name = daemon.unique_name().unwrap().as_str();
        let call = |from: &Connection, method: &str, number: Option<u32>| {
            let interface = Some("ai.skyarch.Voice1");
            let reply = match number {
                Some(number) => from.call_method(Some(name), PATH, interface, method, &(number,)),
                None => from.call_method(Some(name), PATH, interface, method, &()),
            };
            reply.unwrap()
        };
        // The tests that the ears are told to end, until nothing comes for a while.
        let ended = || -> Vec<u32> {
            let wait = Duration::from_millis(300);
            std::iter::from_fn(|| ears.recv_timeout(wait).ok())
                .filter_map(|m| match m {
                    Message::Input(Input::EndTest(number)) => Some(number),
                    _ => None,
                })
                .collect()
        };
        let (window, other) = (
            Connection::session().unwrap(),
            Connection::session().unwrap(),
        );
        let test = |from: &Connection| {
            call(from, "Test", None)
                .body()
                .deserialize::<u32>()
                .unwrap()
        };
        let (first, second, its) = (test(&window), test(&window), test(&other));
        assert!(ended().is_empty());
        // Only its own.
        call(&other, "EndTest", Some(first));
        assert!(ended().is_empty());
        call(&window, "EndTest", Some(first));
        assert_eq!(ended(), [first]);
        voice.tested(first);
        window.close().unwrap();
        assert_eq!(ended(), [second]);
        voice.tested(second);
        other.close().unwrap();
        assert_eq!(ended(), [its]);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_sign_never_stays_without_its_program() {
        let folder = std::env::temp_dir().join(format!("skyarch-hold-{}", std::process::id()));
        let voice = Arc::new(Voice::new(Paths::under(&folder), None, |_| ()));
        // Gone at once, before anybody could look.
        for _ in 0..200 {
            let watching = hold_sign(&voice, ":1.7", Builder::new(), || ()).unwrap();
            watching.join().unwrap();
            assert!(!voice.has_sign(":1.7"));
        }
        // Nobody can watch it: more stack than there are addresses.
        let thread = Builder::new().stack_size(1 << 47);
        assert!(hold_sign(&voice, ":1.8", thread, || ()).is_err());
        assert!(!voice.has_sign(":1.8"));
        // There until it goes.
        let (goes, gone) = std::sync::mpsc::channel::<()>();
        let until = move || {
            let _ = gone.recv();
        };
        let watching = hold_sign(&voice, ":1.9", Builder::new(), until).unwrap();
        assert!(voice.has_sign(":1.9"));
        drop(goes);
        watching.join().unwrap();
        assert!(!voice.has_sign(":1.9"));
    }

    /// Over a connection of its own, without a session bus or a sound server.
    #[test]
    fn a_setting_shows_and_what_cant_be_done_says_why() {
        let folder = std::env::temp_dir().join(format!("skyarch-voice-bus-{}", std::process::id()));
        let running = Arc::new(Chats::default());
        let waiting = Approvals::new(running.clone());
        let (jobs, _queue) = std::sync::mpsc::channel();
        let object = Voice1::new(Paths::under(&folder), jobs, running, waiting);
        let bus = object.bus.clone();
        let (daemon, shell) = UnixStream::pair().unwrap();
        let guid = zbus::Guid::generate();
        let serving = std::thread::spawn(move || {
            Bus::async_io_unix_stream(daemon)
                .server(guid)
                .unwrap()
                .p2p()
                .serve_at(PATH, object)
                .unwrap()
                .build()
                .unwrap()
        });
        let shell = Bus::async_io_unix_stream(shell).p2p().build().unwrap();
        let daemon = serving.join().unwrap();
        bus.set(daemon.clone()).unwrap();
        let call = |method: &str, body: &(&str, &str)| {
            shell.call_method(None::<()>, PATH, Some("ai.skyarch.Voice1"), method, body)
        };

        let mut told = MessageIterator::from(&shell);
        call("Set", &("speak", "spoken")).unwrap();
        let changed = told
            .find_map(|m| {
                let m = m.unwrap();
                (m.header().member()?.as_str() == "PropertiesChanged").then_some(m)
            })
            .unwrap();
        let body = changed.body();
        let (_, properties, _): (String, HashMap<String, Value<'_>>, Vec<String>) =
            body.deserialize().unwrap();
        assert!(
            properties
                .keys()
                .all(|p| p == "SpeakingProblem" || p == "Settings")
        );

        let voice = Proxy::new(&shell, "ai.skyarch.Agent1", PATH, "ai.skyarch.Voice1").unwrap();
        let settings: String = voice.get_property("Settings").unwrap();
        let settings: serde_json::Value = serde_json::from_str(&settings).unwrap();
        assert_eq!(settings["speak"], "spoken");
        assert!(!voice.get_property::<bool>("Speaking").unwrap());
        let models: String = voice.get_property("Models").unwrap();
        let models: serde_json::Value = serde_json::from_str(&models).unwrap();
        assert_eq!(models[0]["id"], "base-en");
        assert_eq!(models[0]["downloaded"], false);
        let (code, words): (String, String) = voice.get_property("HearingProblem").unwrap();
        assert!(!code.is_empty() && !words.is_empty());

        assert!(call("Set", &("speak", "perhaps")).is_err());
        let refused = voice.call_method("Test", &()).unwrap_err();
        assert!(refused.to_string().contains(&words), "{refused}");
        let nothing = (1_u32, "chat-1", "", "", "", Vec::<u32>::new());
        assert!(voice.call_method("AskIn", &nothing).is_err());
        assert!(voice.call_method("Download", &("huge",)).is_err());
        assert!(voice.call_method("CancelDownload", &(7_u32,)).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
