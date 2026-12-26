//! logind: who keeps the computer awake, that it's about to suspend, and doing so, or turning it off. And
//! UPower's word on the lid and the mains.

use std::os::fd::OwnedFd;
use std::time::Duration;

use async_channel::Receiver;
use futures_lite::StreamExt;
use zbus::blocking::Connection;
use zbus::zvariant::OwnedObjectPath;
use zbus::{MatchRule, Message, MessageStream};

use crate::Error;
use crate::bus::{self, Of, Properties, ask, get, proxy, value};

const LOGIND: &str = "org.freedesktop.login1";
const MANAGER_PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const UPOWER: &str = "org.freedesktop.UPower";
const UPOWER_PATH: &str = "/org/freedesktop/UPower";
/// The battery of all batteries.
const DISPLAY: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
const DEVICE: &str = "org.freedesktop.UPower.Device";

/// What logind tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The computer is about to suspend, or is awake again.
    Sleep(bool),
    /// Somebody asks for the lock screen: `loginctl lock-session`.
    Lock,
    /// Who holds it off changed: whom, and why.
    Held(Vec<String>),
}

/// Keeps something from happening for as long as it's kept.
#[derive(Debug)]
pub struct Inhibitor {
    _pipe: zbus::zvariant::OwnedFd,
}

impl Inhibitor {
    /// The pipe that logind watches.
    pub fn into_pipe(self) -> OwnedFd {
        self._pipe.into()
    }
}

/// What powers the computer, and its lid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Supply {
    /// Whether it has a battery of its own.
    pub battery: bool,
    pub on_battery: bool,
    /// Whether the lid is closed; none without a lid.
    pub lid: Option<bool>,
}

/// What logind does with the whole computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    Suspend,
    Reboot,
    PowerOff,
}

impl Turn {
    /// logind's word for it.
    fn method(self) -> &'static str {
        match self {
            Turn::Suspend => "Suspend",
            Turn::Reboot => "Reboot",
            Turn::PowerOff => "PowerOff",
        }
    }
}

/// Why it didn't.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotTurned {
    /// Somebody keeps it from that ([`Manager::blocks`]).
    Blocked,
    Failed(Error),
}

/// Somebody who keeps the computer from being suspended or turned off, and not only for a moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub who: String,
    pub why: String,
    pub user: u32,
}

/// Somebody signed in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedIn {
    pub user: u32,
    pub name: String,
    /// At no screen of this computer: over SSH.
    pub from_afar: bool,
}

/// `SD_LOGIND_SKIP_INHIBITORS`: past those who block it, for which polkit asks an administrator.
const PAST_BLOCKS: u64 = 1 << 4;

/// An inhibitor as logind lists it: what, who, why, the mode, the user and the process.
type Listed = (String, String, String, String, u32, u32);
/// A session: its ID, user, name, seat, process, class, terminal, whether idle and since when, and its path.
type Session = (
    String,
    u32,
    String,
    String,
    u32,
    String,
    String,
    bool,
    u64,
    OwnedObjectPath,
);

/// logind, for the session of whoever asks.
#[derive(Debug, Clone)]
pub struct Manager {
    bus: Connection,
}

impl Manager {
    pub fn new(bus: Connection) -> Manager {
        Manager { bus }
    }

    /// Over the system bus.
    pub fn system() -> Result<Manager, Error> {
        Ok(Manager::new(Connection::system()?))
    }

    /// Keeps `what` (`idle`, `sleep`, `handle-lid-switch`) from happening, or with `delay` only from
    /// happening at once.
    pub fn inhibit(&self, what: &str, why: &str, delay: bool) -> Result<Inhibitor, Error> {
        let mode = if delay { "delay" } else { "block" };
        let pipe: zbus::zvariant::OwnedFd = proxy(&self.bus, LOGIND, MANAGER_PATH, MANAGER)
            .and_then(|logind| get(&logind, "Inhibit", &(what, "skyarch", why, mode)))
            .map_err(|error| Error::of(error, "logind"))?;
        // zbus leaves it open for the programs that are started, which would hold it on.
        if let Err(e) = rustix::io::fcntl_setfd(&pipe, rustix::io::FdFlags::CLOEXEC) {
            eprintln!("skyarch: what is started from here may keep the computer awake: {e}");
        }
        Ok(Inhibitor { _pipe: pipe })
    }

    /// Who keeps `what` from happening: `idle`, so that the computer counts as in use although nobody
    /// touches it, or `sleep`. As `skyarch: a task runs`.
    pub fn held(&self, what: &str) -> Result<Vec<String>, Error> {
        let all = self.inhibitors()?;
        let holds = |(held, _, _, mode, ..): &Listed| {
            mode.starts_with("block") && held.split(':').any(|one| one == what)
        };
        let mut held: Vec<String> = all
            .into_iter()
            .filter(holds)
            .map(|(_, who, why, ..)| match why.is_empty() {
                true => who,
                false => format!("{who}: {why}"),
            })
            .collect();
        held.sort();
        held.dedup();
        Ok(held)
    }

    fn inhibitors(&self) -> Result<Vec<Listed>, Error> {
        proxy(&self.bus, LOGIND, MANAGER_PATH, MANAGER)
            .and_then(|logind| get(&logind, "ListInhibitors", &()))
            .map_err(|error| Error::of(error, "logind"))
    }

    /// Who keeps the computer from being suspended or turned off, for as long as they like: each works on
    /// something that this would break off. Not who only asks for a moment first.
    pub fn blocks(&self) -> Result<Vec<Block>, Error> {
        let holds = |(what, _, _, mode, ..): &Listed| {
            mode.starts_with("block")
                && what
                    .split(':')
                    .any(|one| one == "sleep" || one == "shutdown")
        };
        let mut blocks: Vec<Block> = Vec::new();
        for (_, who, why, _, user, _) in self.inhibitors()?.into_iter().filter(holds) {
            let block = Block { who, why, user };
            if !blocks.contains(&block) {
                blocks.push(block);
            }
        }
        Ok(blocks)
    }

    /// Who is signed in, once for each session. Not the login screen, nor what runs without anybody.
    pub fn signed_in(&self) -> Result<Vec<SignedIn>, Error> {
        let sessions: Vec<Session> = proxy(&self.bus, LOGIND, MANAGER_PATH, MANAGER)
            .and_then(|logind| get(&logind, "ListSessionsEx", &()))
            .map_err(|error| Error::of(error, "logind"))?;
        let people = |session: &Session| session.5 == "user" || session.5.starts_with("user-");
        let signed_in = sessions.into_iter().filter(people);
        Ok(signed_in
            .map(|(_, user, name, seat, ..)| SignedIn {
                user,
                name,
                from_afar: seat.is_empty(),
            })
            .collect())
    }

    /// Whether the computer can do it, and this user may, at least with a password.
    pub fn can(&self, turn: Turn) -> Result<bool, Error> {
        let said: String = proxy(&self.bus, LOGIND, MANAGER_PATH, MANAGER)
            .and_then(|logind| get(&logind, &format!("Can{}", turn.method()), &()))
            .map_err(|error| Error::of(error, "logind"))?;
        // "na" is a computer that can't, "no" a user who may not. Else it is "yes", or what is in the way for now.
        Ok(!matches!(said.as_str(), "na" | "no"))
    }

    /// Has logind do it. polkit may ask the person for a password. With `past_blocks` also where somebody blocks
    /// it, for which polkit always does.
    pub fn turn(&self, turn: Turn, past_blocks: bool) -> Result<(), NotTurned> {
        let flags = if past_blocks { PAST_BLOCKS } else { 0 };
        let done = proxy(&self.bus, LOGIND, MANAGER_PATH, MANAGER)
            .and_then(|logind| ask(&logind, &format!("{}WithFlags", turn.method()), &(flags,)));
        done.map_err(|error| match &error {
            zbus::Error::MethodError(name, ..) if name.ends_with(".BlockedByInhibitorLock") => {
                NotTurned::Blocked
            }
            _ => NotTurned::Failed(Error::of(error, "logind")),
        })
    }

    /// Whether another display is on, or the computer is in a dock.
    pub fn docked(&self) -> bool {
        proxy(&self.bus, LOGIND, MANAGER_PATH, PROPERTIES)
            .and_then(|logind| {
                get::<zbus::zvariant::OwnedValue>(&logind, "Get", &(MANAGER, "Docked"))
            })
            .ok()
            .and_then(|docked| bool::try_from(docked).ok())
            .unwrap_or(false)
    }

    /// Suspends the computer. logind says no while a program blocks it.
    pub fn suspend(&self) -> Result<(), Error> {
        proxy(&self.bus, LOGIND, MANAGER_PATH, MANAGER)
            .and_then(|logind| get(&logind, "Suspend", &(false,)))
            .map_err(|error| Error::of(error, "logind"))
    }

    /// Tells logind, and so whoever asks it, that the session is locked.
    pub fn set_locked(&self, locked: bool) -> Result<(), Error> {
        let path = self.session()?;
        proxy(&self.bus, LOGIND, path.as_str(), SESSION)
            .and_then(|session| get(&session, "SetLockedHint", &(locked,)))
            .map_err(|error| Error::of(error, "logind"))
    }

    fn session(&self) -> Result<OwnedObjectPath, Error> {
        proxy(&self.bus, LOGIND, MANAGER_PATH, MANAGER)
            .and_then(|logind| get(&logind, "GetSession", &("auto",)))
            .map_err(|error| Error::of(error, "logind"))
    }

    /// What logind tells from now on, first of all who holds it off now. It ends with the bus.
    pub fn follow(&self) -> Result<Receiver<Event>, Error> {
        let session = self.session()?;
        let rule = MatchRule::builder().msg_type(zbus::message::Type::Signal);
        // Without a bus between them, there is nobody else to hear from, and no sender's name.
        let rule = match self.bus.inner().is_bus() {
            true => rule.sender(LOGIND)?,
            false => rule,
        };
        let signals = MessageStream::for_match_rule(rule.build(), self.bus.inner(), Some(1024));
        let mut signals = async_io::block_on(signals)?;
        let (sender, receiver) = async_channel::unbounded();
        let manager = self.clone();
        let thread = std::thread::Builder::new().name("logind".into());
        // Without a thread, the receiver finds its channel closed.
        let _ = thread.spawn(move || {
            let mut held = None;
            loop {
                if held.is_none() {
                    let now = manager.held("idle").unwrap_or_default();
                    if sender.send_blocking(Event::Held(now.clone())).is_err() {
                        return;
                    }
                    held = Some(now);
                }
                let Some(Ok(signal)) = async_io::block_on(signals.next()) else {
                    return;
                };
                match heard(&signal, &session) {
                    Some(Event::Held(_)) => {
                        let now = manager.held("idle").unwrap_or_default();
                        if held.as_ref() != Some(&now) {
                            held = None;
                        }
                    }
                    Some(event) => {
                        if sender.send_blocking(event).is_err() {
                            return;
                        }
                    }
                    None => {}
                }
            }
        });
        Ok(receiver)
    }

    /// The mains and the lid, now.
    pub fn supply(&self) -> Supply {
        supply(&self.bus)
    }

    /// The mains and the lid, now and after every change.
    pub fn watch_supply(&self) -> Receiver<Supply> {
        let bus = self.bus.clone();
        bus::watch(&self.bus, &[Of::Service(UPOWER)], move || supply(&bus))
    }
}

/// What a signal of logind's says to this session. Who holds it off isn't in it.
fn heard(signal: &Message, session: &OwnedObjectPath) -> Option<Event> {
    let header = signal.header();
    let path = header.path()?.as_str();
    match header.member()?.as_str() {
        "PrepareForSleep" if path == MANAGER_PATH => {
            Some(Event::Sleep(signal.body().deserialize().ok()?))
        }
        "Lock" if path == session.as_str() => Some(Event::Lock),
        "PropertiesChanged" if path == MANAGER_PATH => {
            let body = signal.body();
            let (_, changed, _): (String, Properties, Vec<String>) = body.deserialize().ok()?;
            changed
                .contains_key("BlockInhibited")
                .then(|| Event::Held(Vec::new()))
        }
        _ => None,
    }
}

/// Without UPower: a computer on the mains, without a lid.
fn supply(bus: &Connection) -> Supply {
    let all = |path: &str, interface: &str| -> Properties {
        proxy(bus, UPOWER, path, PROPERTIES)
            .and_then(|object| get(&object, "GetAll", &(interface,)))
            .unwrap_or_default()
    };
    let now = all(UPOWER_PATH, UPOWER);
    let is = |name| value(&now, name).unwrap_or(false);
    Supply {
        battery: value(&all(DISPLAY, DEVICE), "IsPresent").unwrap_or(false),
        on_battery: is("OnBattery"),
        lid: is("LidIsPresent").then(|| is("LidIsClosed")),
    }
}

/// Whether the computer is a virtual machine, as systemd knows.
pub fn is_virtual(bus: &Connection) -> bool {
    proxy(bus, SYSTEMD, "/org/freedesktop/systemd1", PROPERTIES)
        .and_then(|systemd| {
            let asked = ("org.freedesktop.systemd1.Manager", "Virtualization");
            get::<zbus::zvariant::OwnedValue>(&systemd, "Get", &asked)
        })
        .ok()
        .and_then(|kind| String::try_from(kind).ok())
        .is_some_and(|kind| !kind.is_empty() && kind != "none")
}

const SYSTEMD: &str = "org.freedesktop.systemd1";
/// The unit that runs the lock screen.
const LOCK: &str = "skyarch-lock.service";
const LOCK_PATH: &str = "/org/freedesktop/systemd1/unit/skyarch_2dlock_2eservice";

/// Starts the lock screen, a unit of the person's own systemd, over the session bus.
pub fn start_lock_screen(session: &Connection) -> Result<(), Error> {
    let _job: OwnedObjectPath = systemd(session, "StartUnit", &(LOCK, "replace"))?;
    Ok(())
}

/// Starts it anew: one that runs is ended first.
pub fn restart_lock_screen(session: &Connection) -> Result<(), Error> {
    let _job: OwnedObjectPath = systemd(session, "RestartUnit", &(LOCK, "replace"))?;
    Ok(())
}

/// Ends the lock screen that `run` is, also where systemd is about to start it again. Another one,
/// started since, stays.
pub fn end_lock_screen(session: &Connection, run: &LockRun) -> Result<(), Error> {
    let state = unit(session, LOCK_PATH, "ActiveState");
    let state: String = state.map_err(|error| Error::of(error, "systemd"))?;
    if !["active", "activating"].contains(&state.as_str()) || lock_run(session)? != *run {
        return Ok(());
    }
    // `fail`: one that is being started or ended right now stays as it is.
    let _job: OwnedObjectPath = systemd(session, "StopUnit", &(LOCK, "fail"))?;
    Ok(())
}

/// Ends the lock screen, and systemd starts it no more: for one that never comes up.
pub fn stop_lock_screen(session: &Connection) -> Result<(), Error> {
    let _job: OwnedObjectPath = systemd(session, "StopUnit", &(LOCK, "replace"))?;
    Ok(())
}

/// One run of the lock screen's program, from its start until systemd starts it again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockRun(Vec<u8>);

/// The run there is now, or was last.
pub fn lock_run(session: &Connection) -> Result<LockRun, Error> {
    unit(session, LOCK_PATH, "InvocationID")
        .map(LockRun)
        .map_err(|error| Error::of(error, "systemd"))
}

/// How often systemd has started the lock screen by itself by now, since the program failed; 0 for a start
/// that somebody asked for. For the unit's own condition, as is [`lock_screen_lasted`].
pub fn lock_screen_restarts(session: &Connection) -> Result<u32, Error> {
    let asked = ("org.freedesktop.systemd1.Service", "NRestarts");
    proxy(session, SYSTEMD, LOCK_PATH, PROPERTIES)
        .and_then(|unit| get::<zbus::zvariant::OwnedValue>(&unit, "Get", &asked))
        .and_then(|restarts| Ok(u32::try_from(restarts)?))
        .map_err(|error| Error::of(error, "systemd"))
}

/// How long the lock screen's program ran the last time; none where systemd doesn't know.
pub fn lock_screen_lasted(session: &Connection) -> Result<Option<Duration>, Error> {
    let at = |name| -> Result<u64, Error> {
        unit(session, LOCK_PATH, name).map_err(|error| Error::of(error, "systemd"))
    };
    let (enter, exit) = (
        at("ActiveEnterTimestampMonotonic")?,
        at("ActiveExitTimestampMonotonic")?,
    );
    // 0 is never.
    let lasted = exit.checked_sub(enter).filter(|_| enter > 0);
    Ok(lasted.map(Duration::from_micros))
}

/// Whether `skyarch-idle` runs, which sees to a lock screen that crashes.
pub fn idle_runs(session: &Connection) -> Result<bool, Error> {
    let path = "/org/freedesktop/systemd1/unit/skyarch_2didle_2eservice";
    let state: String =
        unit(session, path, "ActiveState").map_err(|error| Error::of(error, "systemd"))?;
    Ok(state == "active")
}

/// A property of one of the person's own units.
fn unit<T>(session: &Connection, path: &str, name: &str) -> zbus::Result<T>
where
    T: TryFrom<zbus::zvariant::OwnedValue>,
    zbus::Error: From<T::Error>,
{
    let asked = ("org.freedesktop.systemd1.Unit", name);
    let value: zbus::zvariant::OwnedValue =
        get(&proxy(session, SYSTEMD, path, PROPERTIES)?, "Get", &asked)?;
    Ok(T::try_from(value)?)
}

/// The lock screen's program while it runs or is about to, now and after every change.
pub fn lock_screen_runs(session: &Connection) -> Result<Receiver<Option<LockRun>>, Error> {
    // Without it, systemd tells nobody of its units' changes.
    systemd::<()>(session, "Subscribe", &())?;
    let bus = session.clone();
    let runs = move || {
        let state: Option<String> = unit(&bus, LOCK_PATH, "ActiveState").ok();
        // While it waits to start it again after a crash, it's `activating`.
        let gone = matches!(state.as_deref(), Some("inactive" | "failed"));
        // One that isn't known runs all the same.
        (!gone).then(|| lock_run(&bus).unwrap_or(LockRun(Vec::new())))
    };
    let sources = &[Of::Object(SYSTEMD, LOCK_PATH)];
    Ok(bus::watch(session, sources, runs))
}

pub(crate) fn systemd<R>(
    session: &Connection,
    method: &str,
    body: &(impl zbus::export::serde::Serialize + zbus::zvariant::DynamicType),
) -> Result<R, Error>
where
    R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
{
    let (path, manager) = (
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
    );
    proxy(session, SYSTEMD, path, manager)
        .and_then(|systemd| get(&systemd, method, body))
        .map_err(|error| Error::of(error, "systemd"))
}

/// How long logind waits for those who only delay a suspend, unless it's set otherwise.
pub const DELAY: Duration = Duration::from_secs(5);

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};

    use zbus::blocking::connection::Builder;
    use zbus::interface;
    use zbus::object_server::SignalEmitter;
    use zbus::zvariant::{Fd, ObjectPath};

    use super::*;

    const OURS: &str = "/org/freedesktop/login1/session/_31";

    #[derive(Clone, Default)]
    struct Logind(Arc<Mutex<Vec<String>>>);

    #[interface(name = "org.freedesktop.login1.Manager")]
    impl Logind {
        fn inhibit(&self, what: &str, who: &str, why: &str, mode: &str) -> Fd<'static> {
            let mut done = self.0.lock().unwrap();
            done.push(format!("{what} {who} {why} {mode}"));
            let (ours, _) = UnixStream::pair().unwrap();
            Fd::from(std::os::fd::OwnedFd::from(ours))
        }
        fn list_inhibitors(&self) -> Vec<(String, String, String, String, u32, u32)> {
            let one = |what: &str, who: &str, why: &str, mode: &str| {
                let words = [what, who, why, mode].map(str::to_owned);
                let [what, who, why, mode] = words;
                (what, who, why, mode, 1000, 1)
            };
            vec![
                one("sleep", "NetworkManager", "turns off", "delay"),
                one("shutdown:idle", "pacman", "", "block"),
                one("sleep:shutdown", "flatpak", "updates", "block"),
                one("idle", "bench", "a task", "block"),
                one("idle", "late", "", "delay"),
            ]
        }
        fn get_session(&self, _id: &str) -> OwnedObjectPath {
            ObjectPath::try_from(OURS).unwrap().into()
        }
        fn suspend(&self, _ask: bool) {
            self.0.lock().unwrap().push("suspend".into());
        }
        fn list_sessions_ex(&self) -> Vec<super::Session> {
            let one = |user, name: &str, seat: &str, class: &str| {
                let path = ObjectPath::try_from(OURS).unwrap().into();
                let [id, name, seat, class] = ["1", name, seat, class].map(str::to_owned);
                let terminal = String::new();
                (id, user, name, seat, 1, class, terminal, false, 0, path)
            };
            vec![
                one(1000, "me", "seat0", "user"),
                one(1000, "me", "", "manager"),
                one(1000, "me", "", "user"),
                one(1001, "anna", "seat0", "user"),
                one(960, "greeter", "seat0", "greeter"),
            ]
        }
        fn can_suspend(&self) -> &str {
            "yes"
        }
        fn can_reboot(&self) -> &str {
            "challenge-inhibitor-blocked"
        }
        fn can_power_off(&self) -> &str {
            "na"
        }
        fn suspend_with_flags(&self, flags: u64) {
            self.0.lock().unwrap().push(format!("suspend {flags}"));
        }
        fn reboot_with_flags(&self, flags: u64) -> Result<(), Blocked> {
            if flags & PAST_BLOCKS == 0 {
                return Err(Blocked::BlockedByInhibitorLock("Operation denied".into()));
            }
            self.0.lock().unwrap().push(format!("reboot {flags}"));
            Ok(())
        }
        fn power_off_with_flags(&self, _flags: u64) -> zbus::fdo::Result<()> {
            Err(zbus::fdo::Error::AccessDenied("no".into()))
        }
        #[zbus(property)]
        fn docked(&self) -> bool {
            true
        }
        #[zbus(property)]
        fn block_inhibited(&self) -> &str {
            "idle"
        }
        #[zbus(signal)]
        async fn prepare_for_sleep(emitter: &SignalEmitter<'_>, start: bool) -> zbus::Result<()>;
    }

    #[derive(Debug, zbus::DBusError)]
    #[zbus(prefix = "org.freedesktop.login1")]
    enum Blocked {
        #[zbus(error)]
        ZBus(zbus::Error),
        BlockedByInhibitorLock(String),
    }

    struct Session(Logind);
    #[interface(name = "org.freedesktop.login1.Session")]
    impl Session {
        fn set_locked_hint(&self, locked: bool) {
            self.0.0.lock().unwrap().push(format!("locked {locked}"));
        }
        #[zbus(signal)]
        async fn lock(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    }

    #[test]
    fn logind_turns_the_computer_off_unless_somebody_blocks_it() {
        let (theirs, ours) = UnixStream::pair().unwrap();
        let logind = Logind::default();
        let kept = logind.clone();
        let serving = std::thread::spawn(move || {
            Builder::async_io_unix_stream(theirs)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .serve_at(MANAGER_PATH, kept)
                .unwrap()
                .build()
                .unwrap()
        });
        let bus = Builder::async_io_unix_stream(ours).p2p().build().unwrap();
        let _service = serving.join().unwrap();
        let manager = Manager::new(bus);
        let can = [Turn::Suspend, Turn::Reboot, Turn::PowerOff].map(|turn| manager.can(turn));
        assert_eq!(can, [Ok(true), Ok(true), Ok(false)]);
        // Those who only want a moment first aren't there, nor who keeps the screen on.
        let blocks = manager.blocks().unwrap();
        let who: Vec<_> = blocks.iter().map(|b| (&*b.who, &*b.why)).collect();
        assert_eq!(who, [("pacman", ""), ("flatpak", "updates")]);
        let people = manager.signed_in().unwrap();
        let people: Vec<_> = people.iter().map(|p| (&*p.name, p.from_afar)).collect();
        assert_eq!(people, [("me", false), ("me", true), ("anna", false)]);

        assert_eq!(manager.turn(Turn::Suspend, false), Ok(()));
        assert_eq!(manager.turn(Turn::Reboot, false), Err(NotTurned::Blocked));
        assert_eq!(manager.turn(Turn::Reboot, true), Ok(()));
        let refused = NotTurned::Failed(Error::Refused);
        assert_eq!(manager.turn(Turn::PowerOff, false), Err(refused));
        assert_eq!(*logind.0.lock().unwrap(), ["suspend 0", "reboot 16"]);
    }

    #[test]
    fn what_logind_says_and_does() {
        let (theirs, ours) = UnixStream::pair().unwrap();
        let logind = Logind::default();
        let kept = logind.clone();
        let other = "/org/freedesktop/login1/session/_32";
        let serving = std::thread::spawn(move || {
            Builder::async_io_unix_stream(theirs)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .serve_at(OURS, Session(kept.clone()))
                .unwrap()
                .serve_at(other, Session(kept.clone()))
                .unwrap()
                .serve_at(MANAGER_PATH, kept)
                .unwrap()
                .build()
                .unwrap()
        });
        let bus = Builder::async_io_unix_stream(ours).p2p().build().unwrap();
        let service = serving.join().unwrap();
        let manager = Manager::new(bus);
        manager.inhibit("sleep", "to lock", true).unwrap();
        let held = manager.inhibit("idle", "a task", false).unwrap();
        let flags = rustix::io::fcntl_getfd(held.into_pipe()).unwrap();
        assert!(flags.contains(rustix::io::FdFlags::CLOEXEC));
        assert_eq!(manager.held("sleep").unwrap(), ["flatpak: updates"]);
        manager.suspend().unwrap();
        manager.set_locked(true).unwrap();
        assert!(manager.docked());
        assert_eq!(
            *logind.0.lock().unwrap(),
            [
                "sleep skyarch to lock delay",
                "idle skyarch a task block",
                "suspend",
                "locked true"
            ]
        );

        let events = manager.follow().unwrap();
        let held = vec!["bench: a task".to_owned(), "pacman".to_owned()];
        assert_eq!(events.recv_blocking(), Ok(Event::Held(held)));
        let at = |path: &'static str| SignalEmitter::new(service.inner(), path).unwrap();
        zbus::block_on(async {
            Session::lock(&at(other)).await.unwrap();
            Logind::prepare_for_sleep(&at(MANAGER_PATH), true)
                .await
                .unwrap();
            Session::lock(&at(OURS)).await.unwrap();
            // The same ones as before are no news.
            let manager = at(MANAGER_PATH);
            logind.block_inhibited_changed(&manager).await.unwrap();
            Logind::prepare_for_sleep(&manager, false).await.unwrap();
        });
        assert_eq!(events.recv_blocking(), Ok(Event::Sleep(true)));
        assert_eq!(events.recv_blocking(), Ok(Event::Lock));
        assert_eq!(events.recv_blocking(), Ok(Event::Sleep(false)));
    }

    struct Systemd(Logind);
    #[interface(name = "org.freedesktop.systemd1.Manager")]
    impl Systemd {
        fn subscribe(&self) {
            self.0.0.lock().unwrap().push("subscribe".into());
        }
        fn start_unit(&self, unit: &str, mode: &str) -> OwnedObjectPath {
            self.0.0.lock().unwrap().push(format!("{unit} {mode}"));
            ObjectPath::try_from("/job/1").unwrap().into()
        }
        fn restart_unit(&self, unit: &str, mode: &str) -> OwnedObjectPath {
            self.0.0.lock().unwrap().push(format!("anew {unit} {mode}"));
            ObjectPath::try_from("/job/2").unwrap().into()
        }
        fn stop_unit(&self, unit: &str, mode: &str) -> OwnedObjectPath {
            self.0.0.lock().unwrap().push(format!("end {unit} {mode}"));
            ObjectPath::try_from("/job/3").unwrap().into()
        }
    }

    struct Unit(&'static str, Arc<Mutex<u8>>);
    #[interface(name = "org.freedesktop.systemd1.Unit")]
    impl Unit {
        #[zbus(property)]
        fn active_state(&self) -> &str {
            self.0
        }
        #[zbus(property, name = "InvocationID")]
        fn invocation_id(&self) -> Vec<u8> {
            vec![*self.1.lock().unwrap(); 16]
        }
        #[zbus(property)]
        fn active_enter_timestamp_monotonic(&self) -> u64 {
            match self.0 {
                // It never ran.
                "inactive" => 0,
                // It runs since, for the first time.
                "failed" => 9_000_000,
                _ => 3_000_000,
            }
        }
        #[zbus(property)]
        fn active_exit_timestamp_monotonic(&self) -> u64 {
            7_000_000
        }
    }

    struct Restarts(u32);
    #[interface(name = "org.freedesktop.systemd1.Service")]
    impl Restarts {
        #[zbus(property, name = "NRestarts")]
        fn restarts(&self) -> u32 {
            self.0
        }
    }

    #[test]
    fn the_lock_screens_unit() {
        for (state, runs) in [
            ("inactive", false),
            ("failed", false),
            ("active", true),
            // About to be started again.
            ("activating", true),
            ("deactivating", true),
        ] {
            let (theirs, ours) = UnixStream::pair().unwrap();
            let done = Logind::default();
            let kept = done.clone();
            let invocation = Arc::new(Mutex::new(1));
            let unit = Unit(state, invocation.clone());
            let serving = std::thread::spawn(move || {
                Builder::async_io_unix_stream(theirs)
                    .server(zbus::Guid::generate())
                    .unwrap()
                    .p2p()
                    .serve_at("/org/freedesktop/systemd1", Systemd(kept))
                    .unwrap()
                    .serve_at(LOCK_PATH, unit)
                    .unwrap()
                    .serve_at(LOCK_PATH, Restarts(runs.into()))
                    .unwrap()
                    .build()
                    .unwrap()
            });
            let bus = Builder::async_io_unix_stream(ours).p2p().build().unwrap();
            let _service = serving.join().unwrap();
            let did = || std::mem::take(&mut *done.0.lock().unwrap());
            let heard = lock_screen_runs(&bus).unwrap();
            let run = runs.then(|| LockRun(vec![1; 16]));
            assert_eq!(heard.recv_blocking(), Ok(run), "{state}");
            start_lock_screen(&bus).unwrap();
            restart_lock_screen(&bus).unwrap();
            let lock = "skyarch-lock.service";
            assert_eq!(
                did(),
                [
                    "subscribe".to_owned(),
                    format!("{lock} replace"),
                    format!("anew {lock} replace")
                ]
            );
            assert_eq!(lock_screen_restarts(&bus), Ok(runs.into()));
            let lasted = runs.then_some(Duration::from_secs(4));
            assert_eq!(lock_screen_lasted(&bus), Ok(lasted));

            // One that was started since is left alone, as is one that is ending.
            let run = lock_run(&bus).unwrap();
            end_lock_screen(&bus, &run).unwrap();
            let ended = did();
            match state {
                "active" | "activating" => assert_eq!(ended, [format!("end {lock} fail")]),
                _ => assert!(ended.is_empty(), "{state}"),
            }
            *invocation.lock().unwrap() = 2;
            end_lock_screen(&bus, &run).unwrap();
            assert!(did().is_empty());
            stop_lock_screen(&bus).unwrap();
            assert_eq!(did(), [format!("end {lock} replace")]);
        }
    }
}
