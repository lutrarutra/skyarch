//! The computer when nobody is at it: `skyarch-idle` turns the screens off, locks and suspends. The
//! daemon has three things to do with that. While a request is really at work it holds logind's
//! `idle` inhibitor, which `skyarch-idle` goes by; not while it waits for an approval or for its
//! turn, or an unattended computer would stay unlocked for good. On a locked computer that one no
//! longer counts, so what is better not cut in two (an install, a download) holds off the suspend by
//! itself, as long as it gets on ([`KeepsGoing`]). And while the screen is locked, nothing is looked at or done
//! there: keys would go to the lock screen. Nor is anything approved, which nobody could have read
//! ([`Locked::may_approve`]).

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use skyarch_hypr::Instance;
use skyarch_system::Error;
use skyarch_system::logind::Manager;
use skyarch_tools::Action;
use skyarch_wayland::Lock;

use crate::chats::Stopped;

/// How long the computer is still kept awake after the last request worked: between two states of
/// one, and for the person to see what came of it.
const LINGER: Duration = Duration::from_secs(10);
/// How long to wait before the compositor is asked again about the lock screen.
const RETRY: Duration = Duration::from_secs(5);

/// How long after the lock screen is gone nothing is approved: a card that came up behind it has to be
/// read first. As long as the shell has a new one in view before it takes an answer.
const READ: Duration = Duration::from_millis(700);

/// How long an install or a download may stand still and yet hold off the suspend: longer than anything
/// takes between two words of its progress. A connection that is gone may never say so.
const STILL: Duration = Duration::from_secs(5 * 60);

const NOT_DONE: &str = "not done: the screen is locked. Nothing on it can be seen or used until the person \
                        unlocks it";
const IN_PART: &str = "done in part: the screen was locked meanwhile. Nothing on it can be seen or used until \
                       the person unlocks it";

/// Whether the screen is locked. Clones share it.
#[derive(Debug, Clone, Default)]
pub struct Locked(Arc<Mutex<Screen>>);

#[derive(Debug, Default)]
struct Screen {
    locked: bool,
    /// When it was locked last.
    since: Option<Instant>,
    /// When it was unlocked last.
    unlocked: Option<Instant>,
    /// Who hears of each time it is locked or unlocked.
    tell: Vec<Sender<bool>>,
}

impl Locked {
    fn screen(&self) -> MutexGuard<'_, Screen> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn is(&self, locked: bool, now: Instant) {
        let mut screen = self.screen();
        if screen.locked == locked {
            return;
        }
        match locked {
            true => screen.since = Some(now),
            false => screen.unlocked = Some(now),
        }
        screen.locked = locked;
        screen.tell.retain(|tell| tell.send(locked).is_ok());
    }

    /// Hears of each time the screen is locked (`true`) or unlocked from now on.
    pub fn changes(&self) -> Receiver<bool> {
        let (sender, told) = mpsc::channel();
        self.screen().tell.push(sender);
        told
    }

    /// Since when the screen is locked, if it is.
    pub fn since(&self) -> Option<Instant> {
        let screen = self.screen();
        screen.since.filter(|_| screen.locked)
    }

    /// Whether somebody can have read a card and approve it now: not on a locked screen, nor in the
    /// moment after. The error says why not.
    pub fn may_approve(&self, now: Instant) -> Result<(), &'static str> {
        let screen = self.screen();
        if screen.locked {
            return Err("the screen is locked: unlock it, and answer then");
        }
        let since = screen.unlocked.map(|at| now.saturating_duration_since(at));
        match since.is_some_and(|since| since < READ) {
            true => Err("the screen was locked until a moment ago: read it, and answer again"),
            false => Ok(()),
        }
    }

    /// Follows the lock screen of the compositor at `display`, on a thread of its own.
    pub fn follow(&self, display: String) {
        let locked = self.clone();
        let follow = move || {
            let mut said = String::new();
            loop {
                let Err(e) = locked.watch(&display);
                // Not known is as not locked: a compositor that can't say it would stop every request.
                locked.is(false, Instant::now());
                let e = e.to_string();
                if e != said {
                    eprintln!("skyarchd: not known whether the screen is locked: {e}");
                    said = e;
                }
                thread::sleep(RETRY);
            }
        };
        let started = thread::Builder::new().name("lock".into()).spawn(follow);
        if let Err(e) = started {
            eprintln!("skyarchd: not known whether the screen is locked: {e}");
        }
    }

    fn watch(&self, display: &str) -> skyarch_wayland::Result<std::convert::Infallible> {
        let (mut lock, mut now) = Lock::follow(Some(display))?;
        loop {
            self.is(now, Instant::now());
            now = lock.wait()?;
        }
    }

    /// Refuses to go on with the screen while it's locked; `begun` says that part of it was done.
    pub fn refuses(&self, begun: bool) -> Result<(), Stopped> {
        match (self.screen().locked, begun) {
            (false, _) => Ok(()),
            (true, false) => Err(NOT_DONE.into()),
            (true, true) => Err(IN_PART.into()),
        }
    }

    /// Refuses `action` before it is begun, once its request no longer `goes_on`, or while the screen is locked if
    /// it is done there.
    pub fn may_begin(&self, action: &Action, goes_on: Result<(), Stopped>) -> Result<(), Stopped> {
        goes_on?;
        match on_screen(action) {
            true => self.refuses(false),
            false => Ok(()),
        }
    }

    /// Refuses a key right before it is sent, and a picture before anyone gets it; `begun` as for
    /// [`Locked::refuses`]. Hyprland is locked from the moment that a program asks for it, and this hears of
    /// it once the lock screen is drawn, so Hyprland is asked.
    pub fn refuses_now(
        &self,
        hyprland: &Instance,
        begun: bool,
    ) -> Result<(), crate::desktop::Error> {
        self.refuses(begun)?;
        match (hyprland.locked()?, begun) {
            (false, _) => Ok(()),
            (true, false) => Err(Stopped::from(NOT_DONE).into()),
            (true, true) => Err(Stopped::from(IN_PART).into()),
        }
    }

    /// Whether it is locked, also when only Hyprland knows that yet.
    pub fn is_locked(&self, hyprland: &Instance) -> bool {
        self.screen().locked || hyprland.locked().unwrap_or(false)
    }
}

/// Whether looking up `what` tells of what is on the screen: windows are listed with their titles.
pub fn tells_of_screen(what: &str) -> bool {
    what == "windows"
}

/// Whether `action` is done on the screen; the others change a setting or run a tool.
pub fn on_screen(action: &Action) -> bool {
    !matches!(
        action,
        Action::Set { .. }
            | Action::Revert
            | Action::Tool { .. }
            | Action::SaveSkill { .. }
            | Action::Install { .. }
            | Action::InstallScript { .. }
            | Action::Remove { .. }
            | Action::Upgrade
    )
}

/// Keeps the computer from being suspended until it's dropped, locked or not, while something is changed
/// or fetched; not once that has stood still for [`STILL`]. Closing the lid still does, as logind has it.
/// Without logind it goes on all the same.
#[derive(Debug)]
pub struct KeepsGoing(Sender<()>);

impl KeepsGoing {
    /// `what` says what is done, for people.
    pub fn start(what: &'static str) -> KeepsGoing {
        let take = move || {
            let taken = Manager::system().and_then(|logind| logind.inhibit("sleep", what, false));
            let failed =
                |e| eprintln!("skyarchd: the computer may be suspended meanwhile ({what}): {e}");
            taken.map_err(failed).ok()
        };
        let (sender, told) = mpsc::channel();
        // Before it begins.
        let held = take();
        let started = thread::Builder::new()
            .name("keeps going".into())
            .spawn(move || while_it_gets_on(&told, STILL, held, take));
        if let Err(e) = started {
            eprintln!("skyarchd: the computer may be suspended meanwhile ({what}): {e}");
        }
        KeepsGoing(sender)
    }

    /// It got on.
    pub fn gets_on(&self) {
        let _ = self.0.send(());
    }
}

/// Holds on to `held` until nothing was told for `still`, and to what `take` gives once something is
/// again.
fn while_it_gets_on<T>(
    told: &Receiver<()>,
    still: Duration,
    mut held: Option<T>,
    take: impl Fn() -> Option<T>,
) {
    loop {
        match told.recv_timeout(still) {
            Ok(()) => {}
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                drop(held.take());
                if told.recv().is_err() {
                    return;
                }
                held = take();
            }
        }
    }
}

/// Keeps the computer awake while requests work, from a thread of its own; dropped, it ends.
#[derive(Debug)]
pub struct Awake(Sender<bool>);

impl Awake {
    pub fn start() -> Awake {
        let (sender, told) = mpsc::channel();
        let started = thread::Builder::new().name("awake".into()).spawn(move || {
            let mut said = String::new();
            keep(&told, LINGER, || {
                let taken = Manager::system()
                    .and_then(|logind| logind.inhibit("idle", "The agent is working", false));
                taken.map_err(|e: Error| {
                    let e = e.to_string();
                    if e != said {
                        eprintln!("skyarchd: a request doesn't keep the computer awake: {e}");
                        said = e;
                    }
                })
            });
        });
        if let Err(e) = started {
            eprintln!("skyarchd: a request doesn't keep the computer awake: {e}");
        }
        Awake(sender)
    }

    /// Whether some request works now.
    pub fn working(&self, working: bool) {
        let _ = self.0.send(working);
    }
}

/// Holds what `take` gives while something works, and for `linger` more.
fn keep<T>(told: &Receiver<bool>, linger: Duration, mut take: impl FnMut() -> Result<T, ()>) {
    let mut held = None;
    while let Ok(mut working) = told.recv() {
        loop {
            if working {
                if held.is_none() {
                    held = take().ok();
                }
                break;
            }
            match told.recv_timeout(linger) {
                Ok(now) => working = now,
                Err(RecvTimeoutError::Timeout) => {
                    held = None;
                    break;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chats::State;

    #[test]
    fn nothing_is_done_on_a_locked_screen() {
        let locked = Locked::default();
        assert_eq!(locked.refuses(false), Ok(()));
        locked.is(true, Instant::now());
        let refused = locked.clone().refuses(false).unwrap_err();
        assert_eq!(refused.state, State::Failed);
        assert!(refused.why.starts_with("not done: the screen is locked"));
        assert!(refused.logged.is_some());
        assert!(locked.refuses(true).unwrap_err().why.contains("in part"));
        assert!(on_screen(&Action::Key { combos: vec![] }));
        assert!(!on_screen(&Action::Revert));
        let app = String::from("org.gimp.GIMP");
        assert!(!on_screen(&Action::Install { app }));
        assert!(!on_screen(&Action::InstallScript {
            name: "Example".into(),
            address: "https://example.com/install.sh".into(),
            arguments: Vec::new(),
        }));
        assert!(!on_screen(&Action::Upgrade));
        assert!(tells_of_screen("windows") && !tells_of_screen("files"));
    }

    #[test]
    fn what_needs_no_screen_is_begun_on_a_locked_one_but_not_once_it_is_stopped() {
        let locked = Locked::default();
        let set = Action::Set {
            setting: "night-light".into(),
            value: "on".into(),
        };
        let click = Action::Click {
            at: None,
            button: skyarch_tools::MouseButton::Left,
            double: false,
        };
        assert_eq!(locked.may_begin(&click, Ok(())), Ok(()));
        locked.is(true, Instant::now());
        assert_eq!(locked.may_begin(&set, Ok(())), Ok(()));
        assert_eq!(locked.may_begin(&Action::Revert, Ok(())), Ok(()));
        assert_eq!(locked.may_begin(&click, Ok(())), Err(NOT_DONE.into()));
        // The person's stop ends either, locked or not.
        for is in [true, false] {
            locked.is(is, Instant::now());
            for action in [&set, &click] {
                let stopped = Stopped::over(true, false, false);
                assert_eq!(locked.may_begin(action, stopped), Err(Stopped::by_person()));
            }
        }
    }

    #[test]
    fn nothing_is_approved_that_nobody_can_have_read() {
        let locked = Locked::default();
        let (changes, others) = (locked.changes(), locked.changes());
        let now = Instant::now();
        assert_eq!(locked.may_approve(now), Ok(()));
        // As it always was.
        locked.is(false, now);
        assert_eq!(locked.may_approve(now), Ok(()));
        assert!(changes.try_recv().is_err());
        assert_eq!(locked.since(), None);
        locked.is(true, now);
        let later = now + READ * 10;
        locked.is(true, later);
        assert_eq!(locked.since(), Some(now));
        assert!(locked.may_approve(later).unwrap_err().contains("is locked"));
        locked.is(false, later);
        assert_eq!(locked.since(), None);
        assert!(locked.may_approve(later + READ / 2).is_err());
        assert_eq!(locked.may_approve(later + READ), Ok(()));
        assert!(changes.try_iter().eq([true, false]));
        assert!(others.try_iter().eq([true, false]));
    }

    struct Held(Sender<&'static str>);
    impl Drop for Held {
        fn drop(&mut self) {
            let _ = self.0.send("let go");
        }
    }

    #[test]
    fn what_stands_still_no_longer_holds_off_the_suspend() {
        let (sender, told) = mpsc::channel();
        let (tells, seen) = mpsc::channel();
        let still = Duration::from_millis(600);
        let held = Some(Held(tells.clone()));
        let keeping = thread::spawn(move || {
            while_it_gets_on(&told, still, held, || {
                tells.send("held").unwrap();
                Some(Held(tells.clone()))
            });
        });
        for _ in 0..4 {
            sender.send(()).unwrap();
            assert!(seen.recv_timeout(still / 3).is_err());
        }
        assert_eq!(seen.recv(), Ok("let go"));
        // It got on after all.
        sender.send(()).unwrap();
        assert_eq!(seen.recv(), Ok("held"));
        drop(sender);
        assert_eq!(seen.recv(), Ok("let go"));
        keeping.join().unwrap();
    }

    #[test]
    fn hyprland_is_asked_about_the_lock_right_before_a_key() {
        use std::io::{Read, Write};
        let dir = tempfile::tempdir().unwrap();
        let hyprland = Instance::at(dir.path().to_owned());
        let listener = std::os::unix::net::UnixListener::bind(hyprland.request_socket()).unwrap();
        let answering = thread::spawn(move || {
            for locked in [false, true, true, false, true] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 64];
                let length = stream.read(&mut request).unwrap();
                assert_eq!(&request[..length], b"j/locked");
                write!(stream, r#"{{"locked": {locked}}}"#).unwrap();
            }
        });
        // Its lock screen isn't drawn yet either time.
        let locked = Locked::default();
        let refused = |begun| {
            let refused = locked.refuses_now(&hyprland, begun);
            refused.map_err(Stopped::from).unwrap_err()
        };
        assert!(locked.refuses_now(&hyprland, true).is_ok());
        assert_eq!(refused(false), NOT_DONE.into());
        // Whoever hears "not done" would type it all again.
        assert_eq!(refused(true), IN_PART.into());
        assert!(!locked.is_locked(&hyprland) && locked.is_locked(&hyprland));
        answering.join().unwrap();
        // It doesn't say, or is known already.
        assert!(!refused(false).why.contains("locked") && !locked.is_locked(&hyprland));
        locked.is(true, Instant::now());
        assert_eq!(refused(true), IN_PART.into());
        assert!(locked.is_locked(&hyprland));
    }

    #[test]
    fn the_computer_is_kept_awake_while_something_works_and_a_moment_more() {
        let (sender, told) = mpsc::channel();
        let (tells, seen) = mpsc::channel();
        let linger = Duration::from_millis(600);
        let keeping = thread::spawn(move || {
            keep(&told, linger, || {
                tells.send("held").unwrap();
                Ok(Held(tells.clone()))
            });
        });
        sender.send(false).unwrap();
        sender.send(true).unwrap();
        sender.send(true).unwrap();
        assert_eq!(seen.recv(), Ok("held"));
        // A pause that is short isn't one.
        sender.send(false).unwrap();
        sender.send(true).unwrap();
        assert!(seen.recv_timeout(linger * 2).is_err());
        sender.send(false).unwrap();
        assert_eq!(seen.recv(), Ok("let go"));
        drop(sender);
        keeping.join().unwrap();
    }
}
