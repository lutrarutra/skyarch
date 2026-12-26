//! `skyarch-idle`: turns the screens off, locks and suspends when nobody uses the computer.
//!
//! A service of its own, not a part of the agent's daemon: the kill switch ends that one, and the
//! computer has to lock all the same. docs/architecture.md says which part of the platform does
//! what. One thread does everything ([`Service::run`]); the others wait for the compositor, logind,
//! UPower and the session bus, and send it what they hear.

mod bus;
mod engine;
mod screensaver;
mod word;

use std::process::ExitCode;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use skyarch_system::idle::{Choice, Idle, PATH, SERVICE};
use skyarch_system::logind::{self, DELAY, Event, Inhibitor, LockRun, Manager, Supply};
use skyarch_system::{Connection, Error, kept};
use skyarch_wayland::Rest;
use zbus::object_server::SignalEmitter;

use crate::bus::{Asked, Idle1};
use crate::engine::{Act, Engine, NOTICE};

/// The longest the thread sleeps: a suspended computer's clock stands still.
const LOOK: Duration = Duration::from_secs(600);
/// What `Suspend` is waited for until it's taken for undone.
const LATE: Duration = Duration::from_millis(500);

/// How `--lock-again` says no. A code of its own: a program that fails says another, and is no reason
/// not to lock.
const REFUSED: u8 = 77;

/// The least it takes to lock and to type the password.
const PASSWORD: Duration = Duration::from_secs(3);

/// How often the lock screen may start and crash without having locked, where this service doesn't run to
/// see to it: with and without the graphics, twice each.
const TRIES: u32 = 4;

/// What the threads tell.
#[derive(Debug)]
pub enum Message {
    Used(Rest),
    Locked(bool),
    /// The lock screen's program that runs now, or that it's gone.
    LockRuns(Option<LockRun>),
    Supply(Supply),
    Logind(Event),
    Asked(Asked, async_channel::Sender<Result<(), Error>>),
    /// What programs hold over `org.freedesktop.ScreenSaver` changed.
    Holds,
    /// Hyprland read its config again, and with that took its bar away.
    Reloaded,
    /// A connection it can't be without is gone.
    Gone(String),
}

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        None => {}
        Some("--version" | "-V") => {
            println!("skyarch-idle {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("--lock-again") => {
            let why = match may_lock_again() {
                Again::Yes => return ExitCode::SUCCESS,
                Again::Unlocked => "The session is unlocked",
                Again::Hopeless => {
                    if let Err(e) = word::show() {
                        eprintln!("skyarch-idle: the screen doesn't say that it isn't locked: {e}");
                    }
                    "It never locked"
                }
            };
            println!("{why}: the lock screen isn't started again.");
            return ExitCode::from(REFUSED);
        }
        Some(_) => {
            eprintln!(
                "Usage: skyarch-idle [--version | --lock-again]\n\n\
                 Turns the screens off, locks and suspends when nobody uses the computer. Started \
                 by systemd (skyarch-idle.service); the settings have a page for it.\n\
                 --lock-again is for the condition of skyarch-lock.service: it ends with 77 where a \
                 lock screen that crashed after the right password would lock once more, and where one \
                 crashes time after time before it has locked. The screen says so then."
            );
            return ExitCode::from(2);
        }
    }
    let error = match Service::start() {
        Ok(mut service) => service.run(),
        Err(error) => error.to_string(),
    };
    eprintln!("skyarch-idle: {error}");
    ExitCode::FAILURE
}

/// Whether the lock screen is started again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Again {
    Yes,
    /// The person unlocked it.
    Unlocked,
    /// It crashes each time before it has locked.
    Hopeless,
}

/// Whether the lock screen may start: systemd asks right before. It may, unless it's started again
/// after a crash on a session that is unlocked. Where it ran for long enough to be unlocked, the crash came
/// after the right password, and the person would never get in; and where it crashed too often, it never
/// locks. While the service runs, that one sees to both ([`Act::EndLock`], [`Act::GiveUp`]).
fn may_lock_again() -> Again {
    let session = Connection::session().map_err(Error::from);
    let session = session.as_ref();
    may_lock(
        || logind::lock_screen_restarts(session.map_err(Clone::clone)?),
        || logind::lock_screen_lasted(session.map_err(Clone::clone)?),
        || logind::idle_runs(session.map_err(Clone::clone)?),
        || skyarch_hypr::Instance::find()?.locked(),
    )
}

/// The same by what `restarts`, `lasted`, `served` and `locked` say. What isn't known doesn't keep it
/// from locking: rather a lock too many.
fn may_lock<E, F>(
    restarts: impl FnOnce() -> Result<u32, E>,
    lasted: impl FnOnce() -> Result<Option<Duration>, E>,
    served: impl FnOnce() -> Result<bool, E>,
    locked: impl FnOnce() -> Result<bool, F>,
) -> Again {
    let restarts = restarts().unwrap_or(0);
    if restarts == 0 || served().unwrap_or(false) || locked().unwrap_or(true) {
        return Again::Yes;
    }
    // One that crashed sooner never locked.
    match lasted() {
        Ok(Some(lasted)) if lasted >= PASSWORD => Again::Unlocked,
        _ if restarts >= TRIES => Again::Hopeless,
        _ => Again::Yes,
    }
}

struct Service {
    engine: Engine,
    messages: Receiver<Message>,
    session: Connection,
    logind: Manager,
    /// What the bus is told.
    now: Arc<Mutex<Idle>>,
    held: Vec<String>,
    /// What programs hold over `org.freedesktop.ScreenSaver`.
    holds: screensaver::Shared,
    /// When the person's "keep awake" ends, by the clock on the wall.
    awake_until: Option<u64>,
    /// Lets the lock screen come up before the computer sleeps.
    before_sleep: Option<Inhibitor>,
    /// Until when that waits for it.
    waits: Option<Instant>,
    /// Keeps logind from suspending when the lid closes.
    lid: Option<Inhibitor>,
    /// The lock screen's program that runs, or ran last.
    run: Option<LockRun>,
    /// The one that was unlocked last.
    unlocked: Option<LockRun>,
    /// The one that locked last: only another one is a new try.
    locked_by: Option<LockRun>,
    /// Whether the screen says that it isn't locked, though it should be.
    said: bool,
    /// What is wrong with the file.
    unread: String,
    /// What went wrong last with the lock screen or logind.
    failed: String,
}

impl Service {
    fn start() -> Result<Service, Box<dyn std::error::Error>> {
        let (sender, messages) = mpsc::channel();
        // First of all: without the compositor there is nothing to do.
        let mut idle = skyarch_wayland::Idle::follow(None, NOTICE)?;
        let (mut lock, locked) = skyarch_wayland::Lock::follow(None)?;
        spawn("idle", &sender, move |told| {
            loop {
                let message = match idle.wait() {
                    Ok(rest) => Message::Used(rest),
                    Err(e) => Message::Gone(e.to_string()),
                };
                if told.send(message).is_err() {
                    return;
                }
            }
        })?;
        spawn("lock", &sender, move |told| {
            let mut now = Ok(locked);
            loop {
                let message = match now {
                    Ok(locked) => Message::Locked(locked),
                    Err(e) => Message::Gone(e),
                };
                if told.send(message).is_err() {
                    return;
                }
                now = lock.wait().map_err(|e| e.to_string());
            }
        })?;
        let logind = Manager::system()?;
        let events = logind.follow()?;
        spawn("logind", &sender, move |told| {
            while let Ok(event) = events.recv_blocking() {
                if told.send(Message::Logind(event)).is_err() {
                    return;
                }
            }
            let _ = told.send(Message::Gone("the system bus is gone".into()));
        })?;
        // Without it that word goes with the next change of the config, no more.
        if let Ok(mut events) = skyarch_hypr::Instance::find()
            .and_then(|hyprland| skyarch_hypr::EventStream::connect(&hyprland))
        {
            spawn("hyprland", &sender, move |told| {
                while let Some(Ok(event)) = events.next() {
                    if event == skyarch_hypr::Event::ConfigReloaded
                        && told.send(Message::Reloaded).is_err()
                    {
                        return;
                    }
                }
            })?;
        }
        let supply = logind.watch_supply();
        spawn("supply", &sender, move |told| {
            while let Ok(supply) = supply.recv_blocking() {
                if told.send(Message::Supply(supply)).is_err() {
                    return;
                }
            }
        })?;

        let (choice, unread) = load();
        let virtual_machine = logind::is_virtual(&Connection::system()?);
        let now = Arc::<Mutex<Idle>>::default();
        let session = zbus::blocking::connection::Builder::session()?
            .serve_at(
                PATH,
                Idle1 {
                    now: now.clone(),
                    messages: sender.clone(),
                },
            )?
            .name(SERVICE)?
            .build()?;
        match logind::lock_screen_runs(&session) {
            Ok(runs) => spawn("lock-unit", &sender, move |told| {
                while let Ok(runs) = runs.recv_blocking() {
                    if told.send(Message::LockRuns(runs)).is_err() {
                        return;
                    }
                }
            })?,
            Err(e) => eprintln!("skyarch-idle: whether the lock screen runs isn't known: {e}"),
        }
        let (holds, watch) = screensaver::serve(&session, &now, &sender)?;
        spawn("callers", &sender, |_| watch())?;
        let mut engine = Engine::new(choice, virtual_machine, Instant::now());
        let said = word::is_up();
        if said {
            engine.failed_before();
        }
        let mut service = Service {
            engine,
            messages,
            session,
            logind,
            now,
            held: Vec::new(),
            holds,
            awake_until: None,
            before_sleep: None,
            waits: None,
            lid: None,
            run: None,
            unlocked: None,
            locked_by: None,
            said,
            unread,
            failed: String::new(),
        };
        service.wait_before_sleep();
        Ok(service)
    }

    /// Until something it needs is gone, and what that was.
    fn run(&mut self) -> String {
        loop {
            let next = self.act();
            self.say();
            self.tell();
            let now = Instant::now();
            let next = next.into_iter().chain(self.waits).min();
            let time = next.map_or(LOOK, |next| next.saturating_duration_since(now).min(LOOK));
            match self.messages.recv_timeout(time) {
                Ok(Message::Gone(why)) => return why,
                Ok(message) => self.hear(message),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return "nobody is left to hear from".into(),
            }
            if self.waits.is_some_and(|until| until <= Instant::now()) {
                eprintln!("skyarch-idle: the computer sleeps without a lock screen");
                self.let_sleep();
            }
        }
    }

    fn hear(&mut self, message: Message) {
        let now = Instant::now();
        match message {
            Message::Used(rest) => {
                self.engine.touched(!rest.untouched, now);
                self.engine.used(!rest.unused, now);
            }
            Message::Locked(locked) => {
                if locked {
                    // What systemd tells of it may still be on its way.
                    self.run = logind::lock_run(&self.session).ok().or(self.run.take());
                    self.locked_by = self.run.clone();
                } else if self.engine.locked() {
                    // Not asked for now: this may be heard late, and another run by then.
                    self.unlocked = self.run.clone();
                }
                self.engine.lock_is(locked, now);
                if locked {
                    self.failed.clear();
                    self.let_sleep();
                }
                if let Err(e) = self.logind.set_locked(locked) {
                    eprintln!("skyarch-idle: logind doesn't know of the lock screen: {e}");
                }
            }
            Message::LockRuns(run) => {
                if run.is_some() && run != self.locked_by {
                    self.engine.lock_starts(now);
                }
                self.engine.lock_runs(run.is_some(), now);
                self.run = run.or(self.run.take());
            }
            Message::Supply(supply) => {
                let docked = supply.lid == Some(true) && self.logind.docked();
                self.engine.supplied(supply, docked, now);
                self.see_to_the_lid();
            }
            Message::Logind(Event::Held(held)) => {
                self.held = held;
                self.see_who_holds(now);
            }
            Message::Holds => self.see_who_holds(now),
            Message::Reloaded => self.said = false,
            Message::Logind(Event::Lock) => {
                if let Err(e) = self.lock() {
                    self.fail(format!("The lock screen can't be started: {e}"));
                }
            }
            Message::Logind(Event::Sleep(true)) => {
                if !self.engine.locks_before_sleep() {
                    self.let_sleep();
                } else if let Err(e) = self.lock() {
                    self.fail(format!("The lock screen can't be started: {e}"));
                    self.let_sleep();
                } else {
                    // A little less than logind waits.
                    self.waits = Some(now + DELAY - LATE);
                }
            }
            Message::Logind(Event::Sleep(false)) => {
                if let Some(until) = self.awake_until {
                    self.engine.awake_left(left(until, SystemTime::now()), now);
                }
                self.engine.woke(now);
                self.wait_before_sleep();
            }
            Message::Asked(asked, answer) => {
                let _ = answer.send_blocking(self.asked(asked, now));
            }
            Message::Gone(_) => {}
        }
    }

    fn asked(&mut self, asked: Asked, now: Instant) -> Result<(), Error> {
        match asked {
            Asked::Choose(change) => {
                let path = kept::file("idle.json")
                    .ok_or_else(|| Error::Failed("There is no home directory.".into()))?;
                let aside = kept::change(&path, understood, |c| c.take(change))
                    .map_err(|e| Error::Failed(format!("It can't be kept: {e}.")))?;
                self.unread = aside.map_or_else(String::new, |aside| {
                    format!(
                        "What was chosen before can't be read. It is in {} now.",
                        aside.display()
                    )
                });
                self.engine.choice.take(change);
                self.see_to_the_lid();
            }
            Asked::KeepAwake(minutes) => {
                let time = Duration::from_secs(u64::from(minutes) * 60);
                let time = Some(time).filter(|time| !time.is_zero());
                self.engine.keep_awake(time, now);
                let until = time.and_then(|time| {
                    let until = SystemTime::now().checked_add(time)?;
                    until.duration_since(SystemTime::UNIX_EPOCH).ok()
                });
                self.awake_until = Some(until.map_or(0, |until| until.as_secs()));
            }
            Asked::Rest => self.engine.rest(now),
            Asked::End(id) => {
                self.holds.lock().end(id);
                self.see_who_holds(now);
            }
            Asked::Lock => self.lock()?,
        }
        Ok(())
    }

    fn see_who_holds(&mut self, now: Instant) {
        let held = !self.held.is_empty() || !self.holds.lock().holders().is_empty();
        self.engine.hold(held, now);
    }

    /// Does what is due, and gives when to look again.
    fn act(&mut self) -> Option<Instant> {
        let (acts, next) = self.engine.next(Instant::now());
        for act in acts {
            match act {
                Act::Light(on) => {
                    if let Err(e) = light(on) {
                        eprintln!("skyarch-idle: the screens' power stays as it is: {e}");
                    }
                }
                Act::Lock => {
                    let anew = self.engine.lock_due();
                    if let Err(e) = self.start_lock(anew) {
                        self.fail(format!("The lock screen can't be started: {e}"));
                    }
                }
                Act::EndLock => {
                    let ended = self
                        .unlocked
                        .take()
                        .map_or(Ok(()), |run| logind::end_lock_screen(&self.session, &run));
                    if let Err(e) = ended {
                        eprintln!("skyarch-idle: the lock screen may come again: {e}");
                    }
                }
                Act::GiveUp => {
                    // Hyprland knows of a lock sooner than it tells: one that comes up right now stays.
                    let locked = skyarch_hypr::Instance::find().and_then(|it| it.locked());
                    let ended = match locked {
                        Ok(true) => Ok(()),
                        _ => logind::stop_lock_screen(&self.session),
                    };
                    match ended {
                        Ok(()) => eprintln!("skyarch-idle: the lock screen never came up: ended"),
                        Err(e) => eprintln!("skyarch-idle: the lock screen can't be ended: {e}"),
                    }
                }
                // It's asked for again after the same time.
                Act::Suspend => match self.logind.held("sleep") {
                    Ok(held) if !held.is_empty() => {
                        eprintln!("skyarch-idle: not suspended: {}", held.join(", "));
                    }
                    _ => {
                        if let Err(e) = self.logind.suspend() {
                            self.fail(format!("The computer can't be suspended: {e}"));
                        }
                    }
                },
            }
        }
        next
    }

    /// Starts the lock screen; the compositor says when it's there.
    fn lock(&mut self) -> Result<(), Error> {
        let anew = self.engine.lock_asked(Instant::now());
        self.start_lock(anew)
    }

    fn start_lock(&self, anew: bool) -> Result<(), Error> {
        match anew {
            true => logind::restart_lock_screen(&self.session),
            false => logind::start_lock_screen(&self.session),
        }
    }

    fn let_sleep(&mut self) {
        self.waits = None;
        self.before_sleep = None;
    }

    fn wait_before_sleep(&mut self) {
        self.waits = None;
        match self.logind.inhibit("sleep", "Locks the screen first", true) {
            Ok(inhibitor) => self.before_sleep = Some(inhibitor),
            Err(e) => self.fail(format!("The screen may not lock before a suspend: {e}")),
        }
    }

    fn see_to_the_lid(&mut self) {
        if !self.engine.has_the_lid() {
            self.lid = None;
        } else if self.lid.is_none() {
            let why = "The settings say what closing the lid does";
            match self.logind.inhibit("handle-lid-switch", why, false) {
                Ok(inhibitor) => self.lid = Some(inhibitor),
                Err(e) => self.fail(format!("Closing the lid still suspends: {e}")),
            }
        }
    }

    fn fail(&mut self, problem: String) {
        if self.failed != problem {
            eprintln!("skyarch-idle: {problem}");
            self.failed = problem;
        }
    }

    /// Says on the screen that it isn't locked though it was asked for, and takes that back once it is.
    fn say(&mut self) {
        let failed = self.engine.failed();
        if self.said == failed {
            return;
        }
        let done = if failed { word::show() } else { word::hide() };
        match done {
            Ok(()) => self.said = failed,
            Err(e) => eprintln!("skyarch-idle: the screen says nothing new of the lock: {e}"),
        }
    }

    /// Tells the bus, if something changed.
    fn tell(&mut self) {
        let engine = &self.engine;
        let supply = engine.supply();
        let said = [self.failed.as_str(), engine.problem(), &self.unread];
        let problem = said.into_iter().find(|problem| !problem.is_empty());
        let now = Idle {
            battery: engine.battery(),
            plugged: engine.plugged(),
            lid: engine.lid(),
            has_battery: supply.battery,
            has_lid: supply.lid.is_some(),
            awake: engine.awake().and(self.awake_until),
            held: self.held.clone(),
            holders: self.holds.lock().holders(),
            locked: engine.locked(),
            problem: problem.unwrap_or_default().to_owned(),
        };
        let locked = now.locked;
        let before = {
            let mut told = self.now.lock().unwrap_or_else(PoisonError::into_inner);
            if *told == now {
                return;
            }
            std::mem::replace(&mut *told, now)
        };
        if before.locked != locked
            && let Err(e) = screensaver::tell_locked(&self.session, locked)
        {
            eprintln!("skyarch-idle: could not tell programs of the lock: {e}");
        }
        let outcome = SignalEmitter::new(self.session.inner(), PATH)
            .and_then(|emitter| zbus::block_on(Idle1::changed(&emitter)));
        if let Err(e) = outcome {
            eprintln!("skyarch-idle: could not tell the bus: {e}");
        }
    }
}

/// Turns every screen on or off. By Hyprland's own dispatcher, not `wlr-output-power-management`:
/// only after this one does a key or the mouse turn them on again (`misc.key_press_enables_dpms`),
/// also when this service is gone by then.
fn light(on: bool) -> skyarch_hypr::Result<()> {
    let action = if on { "on" } else { "off" };
    skyarch_hypr::Instance::find()?.dispatch(&format!("hl.dsp.dpms({{ action = \"{action}\" }})"))
}

/// How long it is until `until`, in seconds of the clock on the wall.
fn left(until: u64, now: SystemTime) -> Duration {
    let until = SystemTime::UNIX_EPOCH + Duration::from_secs(until);
    until.duration_since(now).unwrap_or_default()
}

fn spawn(
    name: &str,
    sender: &Sender<Message>,
    work: impl FnOnce(Sender<Message>) + Send + 'static,
) -> std::io::Result<()> {
    let sender = sender.clone();
    thread::Builder::new()
        .name(name.into())
        .spawn(move || work(sender))
        .map(drop)
}

/// What the person chose, and what is wrong with the file.
fn load() -> (Choice, String) {
    let Some(path) = kept::file("idle.json") else {
        return (Choice::default(), String::new());
    };
    let why = match kept::read(&path) {
        Ok(kept::Has::Fields(fields)) => return (understood(&fields), String::new()),
        Ok(kept::Has::Nonsense(why)) => why,
        Err(e) => e.to_string(),
    };
    let problem = format!("{} can't be read: {why}.", path.display());
    eprintln!("skyarch-idle: {problem}");
    (Choice::default(), problem)
}

fn understood(fields: &serde_json::Map<String, serde_json::Value>) -> Choice {
    let part = |name: &str| fields.get(name).map(kept::understood).unwrap_or_default();
    let lid = fields.get("lid").cloned();
    Choice {
        battery: part("battery"),
        plugged: part("plugged"),
        lid: lid.and_then(|lid| serde_json::from_value(lid).ok()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use skyarch_system::idle::Lid;

    use super::*;

    #[test]
    fn a_lock_screen_that_crashed_after_the_password_does_not_lock_again() {
        let may = |restarts, lasted: Result<Option<u64>, ()>, served, locked| {
            let lasted = lasted.map(|lasted| lasted.map(Duration::from_millis));
            may_lock(|| restarts, || lasted, || served, || locked)
        };
        let long = Ok(Some(3000));
        let short = Ok(Some(2900));
        // `sh -c 'hyprlock; exit 1'`, and nobody is there to end it.
        assert_eq!(may(Ok(1), long, Ok(false), Ok(false)), Again::Unlocked);
        // Without the password, it's still locked.
        assert_eq!(may(Ok(1), long, Ok(false), Ok(true)), Again::Yes);
        // It crashed before it locked: nobody types a password that fast.
        assert_eq!(may(Ok(1), short, Ok(false), Ok(false)), Again::Yes);
        // The service ends it, or knows that it never locked.
        assert_eq!(may(Ok(1), long, Ok(true), Ok(false)), Again::Yes);
        // Somebody asked for it.
        assert_eq!(may(Ok(0), long, Ok(false), Ok(false)), Again::Yes);
        // Not known: it locks, unless the rest says enough.
        assert_eq!(may(Err(()), long, Ok(false), Ok(false)), Again::Yes);
        assert_eq!(may(Ok(1), Err(()), Ok(false), Ok(false)), Again::Yes);
        assert_eq!(may(Ok(1), Ok(None), Ok(false), Ok(false)), Again::Yes);
        assert_eq!(may(Ok(1), long, Ok(false), Err(())), Again::Yes);
        assert_eq!(may(Ok(1), long, Err(()), Ok(false)), Again::Unlocked);

        // One that never locks may a few times, as long as nothing is locked, and here only without
        // the service.
        assert_eq!(may(Ok(TRIES - 1), short, Ok(false), Ok(false)), Again::Yes);
        for lasted in [short, Ok(None), Err(())] {
            let more = may(Ok(TRIES), lasted, Ok(false), Ok(false));
            assert_eq!(more, Again::Hopeless);
            for locked in [Ok(true), Err(())] {
                let locked = may(Ok(TRIES * 9), lasted, Ok(false), locked);
                assert_eq!(locked, Again::Yes);
            }
            let served = may(Ok(TRIES * 9), lasted, Ok(true), Ok(false));
            assert_eq!(served, Again::Yes);
        }
    }

    /// The shell command in the unit's first `key`, as systemd gives it to the shell.
    fn script(key: &str) -> String {
        scripts(key).remove(0)
    }

    fn scripts(key: &str) -> Vec<String> {
        let unit = include_str!("../../../config/systemd/skyarch-lock.service");
        let lines = unit.lines().filter_map(|line| line.strip_prefix(key));
        lines
            .map(|line| {
                let script = line.strip_prefix("/bin/sh -c '").unwrap();
                let (script, _) = script.rsplit_once('\'').unwrap();
                // systemd makes one of two dollars.
                script.replace("$$", "$")
            })
            .collect()
    }

    /// The graphics may be why it crashed, so it is drawn without them, then with them again.
    #[test]
    fn after_a_crash_the_lock_screen_is_drawn_in_another_way() {
        let script = script("ExecStopPost=");
        let file = std::env::temp_dir().join(format!("skyarch-lock-{}.env", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let after = |result: &str| {
            let status = std::process::Command::new("/bin/sh")
                .args(["-c", &script, "sh"])
                .arg(&file)
                .env("SERVICE_RESULT", result)
                .status()
                .unwrap();
            assert!(status.success(), "{result}");
            std::fs::read_to_string(&file).ok()
        };
        let without = Some("LIBGL_ALWAYS_SOFTWARE=1\n".to_owned());
        // The password, a start that was skipped, one that hung at the end.
        for well in ["success", "exec-condition", "timeout"] {
            assert_eq!(after(well), None, "{well}");
        }
        assert_eq!(after("core-dump"), without);
        for well in ["success", "exec-condition", "timeout"] {
            assert_eq!(after(well), without, "{well}");
        }
        assert_eq!(after("signal"), None);
        assert_eq!(after("exit-code"), without);
        assert_eq!(after("exit-code"), None);
    }

    /// The pictures may be why it crashed or hung, so the next one is without them.
    #[test]
    fn after_a_crash_the_lock_screen_has_no_pictures() {
        let script = scripts("ExecStopPost=").remove(1);
        let folder = std::env::temp_dir().join(format!("skyarch-lock-look-{}", std::process::id()));
        let after = |result: &str| {
            let status = std::process::Command::new("/bin/sh")
                .args(["-c", &script, "sh"])
                .arg(&folder)
                .env("SERVICE_RESULT", result)
                .status()
                .unwrap();
            assert!(status.success(), "{result}");
            let there = |name: &str| folder.join(name).exists();
            (there("look.conf"), there("crashed.conf"))
        };
        assert_eq!(after("signal"), (false, false));
        std::fs::create_dir_all(&folder).unwrap();
        for bad in ["core-dump", "signal", "exit-code", "timeout"] {
            let _ = std::fs::remove_file(folder.join("crashed.conf"));
            std::fs::write(folder.join("look.conf"), "").unwrap();
            assert_eq!(after("success"), (true, false));
            assert_eq!(after("exec-condition"), (true, false));
            assert_eq!(after(bad), (false, true), "{bad}");
            assert_eq!(after(bad), (false, true), "{bad}");
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// For either, hyprlock copies the screen before it locks, and crashes where the graphics can't.
    #[test]
    fn the_lock_screen_takes_no_picture_of_the_screen() {
        let config: String = include_str!("../../../config/hypr/hyprlock.conf")
            .lines()
            .filter(|line| !line.trim_start().starts_with('#'))
            .flat_map(str::split_whitespace)
            .collect();
        assert!(config.contains("animations{enabled=false}"));
        assert!(!config.contains("path="));
        // Nor does it wait for the pictures of skyarch-shell's (lock_look.rs).
        assert!(config.contains("immediate_render=true"));
    }

    /// The unit's own line, with stand-ins for this program.
    #[test]
    fn only_an_explicit_no_keeps_the_unit_from_locking() {
        let script = script("ExecCondition=");
        let ours = "/usr/bin/skyarch-idle --lock-again";
        assert_eq!(script.matches(ours).count(), 1);
        let locks = |program: &str| {
            let begun = Instant::now();
            let status = std::process::Command::new("/bin/sh")
                .args(["-c", &script.replace(ours, program)])
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(begun.elapsed() < Duration::from_secs(4), "{program}");
            // Anything else than a skip would be a failure of the unit.
            assert!(matches!(status.code(), Some(0 | 1)), "{program}: {status}");
            status.success()
        };
        assert!(!locks(&format!("sh -c 'exit {REFUSED}'")));
        for program in [
            "true",
            "/nowhere/skyarch-idle --lock-again",
            // Not a program.
            "/etc/passwd",
            "sh -c 'exit 1'",
            // An option it doesn't know.
            "sh -c 'exit 2'",
            // A library is gone.
            "sh -c 'exit 127'",
            "sh -c 'kill -9 $$'",
            "sh -c 'kill -SEGV $$'",
            // One that hangs, and one that also doesn't listen.
            "sleep 30",
            "sh -c 'trap \"\" TERM; while :; do sleep 0.1; done'",
        ] {
            assert!(locks(program), "{program}");
        }
    }

    #[test]
    fn a_time_on_the_wall_is_left_until_it_is_over() {
        let at = |seconds| SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
        assert_eq!(left(1000, at(400)), Duration::from_secs(600));
        assert_eq!(left(1000, at(1000)), Duration::ZERO);
        assert_eq!(left(1000, at(5000)), Duration::ZERO);
    }

    #[test]
    fn a_field_that_is_not_understood_leaves_the_others() {
        let file = json!({
            "battery": { "screen": 3, "lock": "soon", "dim": 2 },
            "plugged": 7,
            "lid": "lock",
        });
        let choice = understood(file.as_object().unwrap());
        assert_eq!(choice.battery.screen, Some(3));
        assert_eq!(choice.battery.lock, None);
        assert_eq!(choice.plugged, Default::default());
        assert_eq!(choice.lid, Some(Lid::Lock));
    }
}
