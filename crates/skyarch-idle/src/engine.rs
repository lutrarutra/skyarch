//! What to do, and when: no clock, no bus and no compositor here. The times count from when the
//! computer was last used, or from the end of what held them off.
//!
//! Once the computer is locked, nobody sees what a program shows, so none holds anything off
//! anymore: only a hand on the computer counts, and the person's "keep awake" for the suspend.

use std::time::{Duration, Instant};

use skyarch_system::idle::{After, Choice, Lid};
use skyarch_system::logind::Supply;

/// How long nobody touches it until the compositor says so.
pub const NOTICE: Duration = Duration::from_secs(5);
/// How long the lock screen may take to come up.
const COMING: Duration = Duration::from_secs(10);
/// When it's asked for again after it didn't, the first time; then after twice as long each time.
const AGAIN: Duration = Duration::from_secs(60);
/// After how many doublings that stays as it is: about an hour.
const DOUBLED: u32 = 6;
/// How long systemd may start a lock screen again and again that never comes up. Both ways to draw it are
/// tried several times by then. Longer than [`COMING`]: one that is merely slow still locks.
const TRIED: Duration = Duration::from_secs(30);
/// How long a locked computer may be without the lock screen's program: it ends a moment before or
/// after the compositor says that it's unlocked.
const BARE: Duration = Duration::from_secs(2);
/// How long the lock screen's program may take to end once the right password was typed. Less than
/// `RestartSec` in skyarch-lock.service: one that crashes then must not lock again.
const LEAVING: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// Turn the screens on, or off.
    Light(bool),
    Lock,
    /// End the lock screen's program that was unlocked, if it still runs or is to be started again.
    EndLock,
    /// End the lock screen's program, which is started again and again and doesn't lock.
    GiveUp,
    Suspend,
}

/// Until when the person keeps it awake; none until that is turned off.
type Awake = Option<Instant>;

/// Everything known.
#[derive(Debug)]
pub struct Engine {
    pub choice: Choice,
    pub virtual_machine: bool,
    supply: Supply,
    docked: bool,
    /// Since when nobody uses it: no hand, and no video.
    unused: Option<Instant>,
    /// Since when no hand does.
    untouched: Option<Instant>,
    /// The times count from here at the earliest.
    from: Instant,
    /// The suspend's time counts from here at the earliest: when it was last asked for, or when
    /// "keep awake" ended on a locked computer, whose screens that doesn't light.
    suspend_from: Option<Instant>,
    /// Whether a program holds it off.
    held: bool,
    awake: Option<Awake>,
    locked: bool,
    /// Whether the screens are on, as far as they were told; none when that isn't known.
    lit: Option<bool>,
    /// Since when it's awake again after a suspend that no lock screen came before, and none did
    /// since.
    woke_open: Option<Instant>,
    /// When the lock screen's program is started again if it's still locked by then: it ended.
    bare: Option<Instant>,
    /// When the program of a lock screen that was unlocked has to be gone.
    leaves: Option<Instant>,
    /// The lid was closed, and that is to lock.
    lid_locks: bool,
    /// When the lock screen was asked for, until it's there.
    asked: Option<Instant>,
    /// How often it was asked for again by itself since then, with nobody at the computer.
    tries: u32,
    /// When its program is ended, if nothing is locked by then.
    gives_up: Option<Instant>,
    /// It was asked for and didn't come up, nor has it since.
    failed: bool,
}

impl Engine {
    pub fn new(choice: Choice, virtual_machine: bool, now: Instant) -> Engine {
        Engine {
            choice,
            virtual_machine,
            supply: Supply::default(),
            docked: false,
            unused: None,
            untouched: None,
            from: now,
            suspend_from: None,
            held: false,
            awake: None,
            locked: false,
            // A service that ended before may have left them off.
            lit: None,
            woke_open: None,
            bare: None,
            leaves: None,
            lid_locks: false,
            asked: None,
            tries: 0,
            gives_up: None,
            failed: false,
        }
    }

    pub fn battery(&self) -> After {
        self.choice.battery.over(After {
            screen: 5,
            lock: 10,
            suspend: if self.virtual_machine { 0 } else { 15 },
        })
    }

    pub fn plugged(&self) -> After {
        self.choice.plugged.over(After {
            screen: 10,
            lock: 15,
            suspend: 0,
        })
    }

    pub fn lid(&self) -> Lid {
        self.choice.lid.unwrap_or_default()
    }

    pub fn supply(&self) -> Supply {
        self.supply
    }

    pub fn awake(&self) -> Option<Awake> {
        self.awake
    }

    pub fn locked(&self) -> bool {
        self.locked
    }

    /// Whether the service has to see to the lid, for logind not to suspend.
    pub fn has_the_lid(&self) -> bool {
        self.supply.lid.is_some() && self.lid() != Lid::Suspend
    }

    /// The compositor says that nobody uses it, or that somebody does; a video on a screen counts.
    pub fn used(&mut self, used: bool, now: Instant) {
        self.unused = since(self.unused, used, now);
    }

    /// The same of keys, the pointer and touch alone.
    pub fn touched(&mut self, touched: bool, now: Instant) {
        self.untouched = since(self.untouched, touched, now);
        if touched {
            self.suspend_from = None;
            self.tries = 0;
        }
    }

    pub fn hold(&mut self, held: bool, now: Instant) {
        if self.held && !held && !self.locked {
            self.from = now;
        }
        self.held = held;
    }

    /// The person keeps it awake for so long, or until they say otherwise.
    pub fn keep_awake(&mut self, time: Option<Duration>, now: Instant) {
        self.awake = Some(time.and_then(|time| now.checked_add(time)));
    }

    /// How long it's still kept awake by the clock on the wall, which goes on while it's suspended.
    pub fn awake_left(&mut self, left: Duration, now: Instant) {
        if let Some(Some(_)) = self.awake {
            match left.is_zero() {
                true => self.rest(now),
                false => self.keep_awake(Some(left), now),
            }
        }
    }

    pub fn rest(&mut self, now: Instant) {
        if self.awake.take().is_some() {
            match self.locked {
                true => self.suspend_from = Some(now),
                false => self.from = now,
            }
        }
    }

    pub fn lock_is(&mut self, locked: bool, now: Instant) {
        let begins = locked && !self.locked && self.begun().is_none();
        if begins || (self.locked && !locked) {
            self.from = now;
        }
        let leaves = self.locked && !locked && self.bare.is_none();
        self.leaves = leaves.then(|| now + LEAVING);
        self.locked = locked;
        // Only a lock takes it back: that nothing is locked is what's wrong.
        self.failed &= !locked;
        self.asked = None;
        self.tries = 0;
        self.gives_up = None;
        self.woke_open = None;
        self.lid_locks = false;
        self.bare = self.bare.map(|_| now + BARE);
    }

    /// The lock screen was asked for. Whether to start it anew: a program that hangs from the time
    /// before would keep a start from doing anything. Not while one is coming up; and never on a locked
    /// computer, where the desktop would show until the new one has drawn its first picture.
    pub fn lock_asked(&mut self, now: Instant) -> bool {
        let comes = self.asked.is_some_and(|asked| now < asked + COMING);
        if !self.locked {
            self.asked = Some(now);
        }
        self.lock_due() && !comes
    }

    /// The same for one that is due by itself ([`Act::Lock`]): it isn't while another comes up.
    pub fn lock_due(&mut self) -> bool {
        self.leaves = None;
        !self.locked
    }

    /// The lock screen's program starts, whoever asked for it: Super + L goes past this service. By this
    /// alone nothing is locked.
    pub fn lock_starts(&mut self, now: Instant) {
        if !self.locked {
            self.asked.get_or_insert(now);
            self.gives_up.get_or_insert(now + TRIED);
        }
    }

    /// Whether the lock screen's program runs.
    pub fn lock_runs(&mut self, runs: bool, now: Instant) {
        self.gives_up = self.gives_up.filter(|_| runs);
        self.bare = (!runs).then(|| now + BARE);
        self.leaves = self.leaves.filter(|_| runs);
    }

    /// The mains or the lid changed; `docked` says whether another display is on.
    pub fn supplied(&mut self, supply: Supply, docked: bool, now: Instant) {
        let closed = |supply: &Supply| supply.lid == Some(true);
        if closed(&supply) && !closed(&self.supply) {
            self.lid_locks = self.lid() == Lid::Lock;
        } else if !closed(&supply) {
            self.lid_locks = false;
        }
        if supply.on_battery != self.supply.on_battery {
            // Unplugged after an hour, it doesn't suspend at once.
            self.from = now;
        }
        self.supply = supply;
        self.docked = docked;
    }

    /// The computer is about to suspend: whether the lock screen has to come up first.
    pub fn locks_before_sleep(&self) -> bool {
        !self.locked && self.must_lock()
    }

    /// The computer was suspended, and is awake again.
    pub fn woke(&mut self, now: Instant) {
        self.from = now;
        self.suspend_from = None;
        // Whoever woke it wants to see something, whatever the screens' state is; but the lock
        // screen first, where one should have come before the suspend.
        self.lit = None;
        self.woke_open = self.locks_before_sleep().then_some(now);
        self.asked = self.asked.filter(|_| self.woke_open.is_none());
        self.tries = 0;
    }

    /// Whether it's never without a lock while it sleeps: a laptop, and wherever locking is wanted.
    fn must_lock(&self) -> bool {
        self.supply.lid.is_some() || self.supply.battery || self.after().lock > 0
    }

    fn after(&self) -> After {
        match self.supply.on_battery {
            true => self.battery(),
            false => self.plugged(),
        }
    }

    /// Whether the lock screen was asked for and didn't come up: the person may think that it's locked.
    pub fn failed(&self) -> bool {
        self.failed
    }

    /// A service before this one found that out, and nothing was locked since.
    pub fn failed_before(&mut self) {
        self.failed = !self.locked;
    }

    /// What doesn't work, as a sentence; else empty.
    pub fn problem(&self) -> &'static str {
        match self.failed {
            true => {
                "The lock screen didn't come up: this computer is not locked. While it doesn't, an idle \
                 computer isn't suspended."
            }
            false => "",
        }
    }

    /// When the times began; none while the computer is in use, or something holds them off.
    fn begun(&self) -> Option<Instant> {
        let since = match self.locked {
            true => self.untouched,
            false if self.held || self.awake.is_some() => None,
            false => self.unused,
        };
        since.map(|since| since.max(self.from))
    }

    /// What to do now, and when to ask again if nothing happens until then.
    pub fn next(&mut self, now: Instant) -> (Vec<Act>, Option<Instant>) {
        if let Some(Some(until)) = self.awake
            && until <= now
        {
            self.rest(now);
        }
        let mut acts = Vec::new();
        let after = self.after();
        let begun = self.begun();
        let due = |begun: Option<Instant>, minutes: u32| {
            let time = Duration::from_secs(u64::from(minutes) * 60);
            begun.filter(|_| minutes > 0)?.checked_add(time)
        };
        let is = |time: Option<Instant>| time.is_some_and(|time| time <= now);

        let screen = due(begun, after.screen);
        let in_the_dark = self.supply.lid == Some(true) && self.has_the_lid() && !self.docked;
        let must_lock = self.must_lock() && !self.locked;
        let woke_open = self.woke_open.filter(|_| must_lock);
        let covered = woke_open.map(|woke| woke + COMING);
        let lit = !(is(screen) || in_the_dark || covered.is_some_and(|until| now < until));
        if self.lit != Some(lit) {
            self.lit = Some(lit);
            acts.push(Act::Light(lit));
        }

        let lock = due(begun, after.lock);
        let suspend = due(
            begun
                .filter(|_| self.awake.is_none())
                .map(|begun| self.suspend_from.map_or(begun, |from| begun.max(from))),
            after.suspend,
        );
        let wanted =
            is(lock) || self.lid_locks || woke_open.is_some() || (is(suspend) && must_lock);
        let coming = self.asked.map(|asked| asked + COMING);
        self.failed |= is(coming) && !self.locked;
        let asked_again = self.asked.map(|asked| asked + AGAIN * (1 << self.tries));
        if wanted && !self.locked && (self.asked.is_none() || is(asked_again)) {
            if self.asked.is_some() {
                self.tries = DOUBLED.min(self.tries + 1);
            }
            self.asked = Some(now);
            acts.push(Act::Lock);
        }
        if is(self.gives_up) {
            // It's still there afterwards where that fails.
            self.gives_up = Some(now + COMING);
            acts.push(Act::GiveUp);
        }
        if is(self.leaves) {
            self.leaves = None;
            acts.push(Act::EndLock);
        }
        let bare = self.bare.filter(|_| self.locked);
        if is(bare) {
            self.bare = Some(now + COMING);
            acts.push(Act::Lock);
        }
        if is(suspend) && !must_lock {
            self.suspend_from = Some(now);
            acts.push(Act::Suspend);
        }

        let coming = self.asked.map(|asked| asked + COMING);
        let times = [
            screen,
            lock,
            suspend,
            coming,
            asked_again,
            self.gives_up,
            covered,
            self.bare.filter(|_| self.locked),
            self.leaves,
            self.awake.flatten(),
        ];
        let next = times.into_iter().flatten().filter(|time| *time > now).min();
        (acts, next)
    }
}

/// Since when it's not so that `is`; it was since `before`.
fn since(before: Option<Instant>, is: bool, now: Instant) -> Option<Instant> {
    match is {
        true => None,
        // The compositor says so only after a while.
        false => before.or_else(|| Some(now.checked_sub(NOTICE).unwrap_or(now))),
    }
}

#[cfg(test)]
mod tests {
    use skyarch_system::idle::AfterChoice;

    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    fn laptop(on_battery: bool, closed: bool) -> Supply {
        Supply {
            battery: true,
            on_battery,
            lid: Some(closed),
        }
    }

    /// What happens within `minutes` from `now`, with the minute of each, when the lock screen
    /// comes up at once.
    fn run(engine: &mut Engine, now: Instant, minutes: u32) -> Vec<(u32, Act)> {
        let mut done = Vec::new();
        let mut at = now;
        loop {
            let (acts, next) = engine.next(at);
            let minute = (at - now).as_secs() / 60;
            let locks = acts.contains(&Act::Lock);
            done.extend(acts.into_iter().map(|act| (minute as u32, act)));
            if locks {
                engine.lock_is(true, at);
                continue;
            }
            match next {
                Some(next) if next <= now + MINUTE * minutes => at = next,
                _ => return done,
            }
        }
    }

    /// One that begins with turning the screens on: they may be off since before.
    fn started(choice: Choice, virtual_machine: bool, now: Instant) -> Engine {
        let mut engine = Engine::new(choice, virtual_machine, now);
        assert_eq!(engine.next(now).0, [Act::Light(true)]);
        engine
    }

    /// Nobody uses it from `now` on.
    fn unused(engine: &mut Engine, now: Instant) {
        engine.touched(false, now + NOTICE);
        engine.used(false, now + NOTICE);
    }

    /// A key is pressed.
    fn key(engine: &mut Engine, now: Instant) {
        engine.touched(true, now);
        engine.used(true, now);
    }

    #[test]
    fn the_screen_the_lock_and_the_suspend_come_in_turn() {
        let now = Instant::now();
        let mut engine = started(Choice::default(), false, now);
        engine.supplied(laptop(true, false), false, now);
        unused(&mut engine, now);
        assert_eq!(
            run(&mut engine, now, 20),
            [(5, Act::Light(false)), (10, Act::Lock), (15, Act::Suspend)]
        );
        // Awake again, it lights up and stays so for its time, without being touched.
        let later = now + MINUTE * 60;
        engine.woke(later);
        assert_eq!(
            run(&mut engine, later, 16),
            [
                (0, Act::Light(true)),
                (5, Act::Light(false)),
                (15, Act::Suspend)
            ]
        );
        // A key: the screens are on, and nothing is due.
        key(&mut engine, later + MINUTE * 17);
        let (acts, next) = engine.next(later + MINUTE * 17);
        assert_eq!((acts, next), (vec![Act::Light(true)], None));
    }

    #[test]
    fn a_virtual_machine_and_a_desktop_are_not_suspended() {
        let now = Instant::now();
        let mut desktop = started(Choice::default(), false, now);
        unused(&mut desktop, now);
        let done = [(10, Act::Light(false)), (15, Act::Lock)];
        assert_eq!(run(&mut desktop, now, 600), done);
        let mut machine = started(Choice::default(), true, now);
        machine.supplied(laptop(true, false), false, now);
        unused(&mut machine, now);
        let done = [(5, Act::Light(false)), (10, Act::Lock)];
        assert_eq!(run(&mut machine, now, 600), done);
        // Unless it's chosen.
        machine.choice.battery.suspend = Some(20);
        let more = run(&mut machine, now + MINUTE * 11, 30);
        assert_eq!(more, [(9, Act::Suspend)]);
    }

    #[test]
    fn what_holds_it_off_does_so_and_the_times_count_from_its_end() {
        let now = Instant::now();
        let mut engine = started(Choice::default(), false, now);
        engine.supplied(laptop(true, false), false, now);
        unused(&mut engine, now);
        engine.hold(true, now);
        assert_eq!(run(&mut engine, now, 600), []);
        engine.keep_awake(Some(MINUTE * 30), now);
        let over = now + MINUTE * 10;
        engine.hold(false, over);
        // Kept awake for 20 minutes more.
        let done = run(&mut engine, over, 28);
        assert_eq!(done, [(25, Act::Light(false))]);
        // Something works while the screens are off: they go on.
        engine.hold(true, over + MINUTE * 28);
        let (acts, _) = engine.next(over + MINUTE * 28);
        assert_eq!(acts, [Act::Light(true)]);
        engine.hold(false, over + MINUTE * 29);
        engine.keep_awake(None, over + MINUTE * 29);
        assert_eq!(run(&mut engine, over + MINUTE * 29, 600), []);
        engine.rest(over + MINUTE * 700);
        let done = run(&mut engine, over + MINUTE * 700, 6);
        assert_eq!(done, [(5, Act::Light(false))]);
    }

    /// What happens from minute to minute after the lock: the usual, as if nothing held it off.
    const LOCKED: [(u32, Act); 2] = [(5, Act::Light(false)), (15, Act::Suspend)];

    #[test]
    fn on_a_locked_computer_no_program_holds_anything_off() {
        let now = Instant::now();
        let mut engine = started(Choice::default(), false, now);
        engine.supplied(laptop(true, false), false, now);
        // A film in a window, and a program that asked: nothing for two hours.
        engine.touched(false, now + NOTICE);
        engine.hold(true, now);
        let lock = now + MINUTE * 120;
        assert_eq!(run(&mut engine, now, 120), []);
        // Locked from elsewhere, nobody touches it: the times count from the lock.
        engine.lock_is(true, lock);
        assert_eq!(run(&mut engine, lock, 16), LOCKED);
        // The program ends on the way, or another begins: the screens stay off.
        let later = lock + MINUTE * 17;
        engine.hold(false, later);
        engine.used(false, later);
        assert_eq!(engine.next(later).0, []);
        engine.hold(true, later);
        engine.used(true, later);
        assert_eq!(engine.next(later).0, []);

        // A key lights the lock screen, and the times begin anew.
        key(&mut engine, later);
        assert_eq!(engine.next(later).0, [Act::Light(true)]);
        engine.touched(false, later + NOTICE);
        assert_eq!(run(&mut engine, later, 16), LOCKED);

        // Unlocked, what still holds it off does so again, until its end.
        let back = later + MINUTE * 20;
        key(&mut engine, back);
        engine.lock_is(false, back);
        engine.lock_runs(false, back);
        engine.touched(false, back + NOTICE);
        engine.used(false, back + NOTICE);
        assert_eq!(run(&mut engine, back, 300), [(0, Act::Light(true))]);
        let end = back + MINUTE * 300;
        engine.hold(false, end);
        assert_eq!(run(&mut engine, end, 6), [(5, Act::Light(false))]);
    }

    #[test]
    fn a_computer_that_locks_itself_goes_on_counting() {
        let now = Instant::now();
        let mut engine = started(Choice::default(), false, now);
        engine.supplied(laptop(true, false), false, now);
        unused(&mut engine, now);
        // Its screens, off since the fifth minute, don't come on for the lock.
        let usual = [(5, Act::Light(false)), (10, Act::Lock), (15, Act::Suspend)];
        assert_eq!(run(&mut engine, now, 15), usual);
        // It wasn't suspended, since an update runs: asked for again after the same time.
        let later = now + MINUTE * 16;
        assert_eq!(run(&mut engine, later, 15), [(14, Act::Suspend)]);
    }

    #[test]
    fn keep_awake_holds_off_the_suspend_of_a_locked_computer_but_not_the_dark() {
        let now = Instant::now();
        let mut engine = started(Choice::default(), false, now);
        engine.supplied(laptop(true, false), false, now);
        unused(&mut engine, now);
        engine.keep_awake(Some(MINUTE * 60), now);
        engine.lock_is(true, now + NOTICE);
        // Its end doesn't light the screens, and the suspend counts from there.
        let done = [(5, Act::Light(false)), (75, Act::Suspend)];
        assert_eq!(run(&mut engine, now, 80), done);
        engine.keep_awake(None, now + MINUTE * 81);
        assert_eq!(run(&mut engine, now + MINUTE * 81, 600), []);
        engine.rest(now + MINUTE * 700);
        let done = run(&mut engine, now + MINUTE * 700, 15);
        assert_eq!(done, [(15, Act::Suspend)]);
    }

    #[test]
    fn without_a_lock_screen_a_laptop_is_not_suspended() {
        let now = Instant::now();
        let never = AfterChoice {
            screen: Some(0),
            lock: Some(0),
            suspend: Some(10),
        };
        let choice = Choice {
            battery: never,
            plugged: never,
            lid: None,
        };
        let mut engine = started(choice, false, now);
        engine.supplied(laptop(true, false), false, now);
        unused(&mut engine, now);
        assert_eq!(engine.next(now), (vec![], Some(now + MINUTE * 10)));
        let due = now + MINUTE * 10;
        assert_eq!(engine.next(due).0, [Act::Lock]);
        assert_eq!(engine.problem(), "");
        // It doesn't come up.
        assert_eq!(engine.next(due + COMING).0, []);
        assert_ne!(engine.problem(), "");
        assert_eq!(engine.next(due + AGAIN).0, [Act::Lock]);
        engine.lock_is(true, due + AGAIN);
        assert_eq!(engine.next(due + AGAIN).0, [Act::Suspend]);
        assert_eq!(engine.problem(), "");
        // A desktop that never locks is suspended as it is.
        let mut desktop = started(choice, false, now);
        unused(&mut desktop, now);
        assert!(!desktop.locks_before_sleep());
        assert_eq!(run(&mut desktop, now, 11), [(10, Act::Suspend)]);
    }

    /// Super + L goes to systemd, which starts a program that crashes again and again.
    #[test]
    fn a_lock_screen_that_never_comes_up_is_told_of_and_ended() {
        let now = Instant::now();
        let mut engine = started(Choice::default(), false, now);
        engine.lock_starts(now);
        engine.lock_runs(true, now);
        assert_eq!(engine.next(now), (vec![], Some(now + COMING)));
        assert!(!engine.failed() && !engine.locked());
        // It crashed, and is started again: that doesn't begin anew.
        engine.lock_starts(now + NOTICE);
        engine.lock_runs(true, now + NOTICE);
        assert_eq!(engine.next(now + COMING).0, []);
        assert!(engine.failed() && !engine.locked());
        assert_eq!(engine.next(now + TRIED).0, [Act::GiveUp]);
        // systemd didn't listen, then it does.
        assert_eq!(engine.next(now + TRIED + COMING).0, [Act::GiveUp]);
        engine.lock_runs(false, now + TRIED + COMING);
        assert_eq!(engine.next(now + MINUTE * 5).0, []);
        // Somebody uses it, or asks for the lock once more: it still isn't locked, and says so.
        key(&mut engine, now + MINUTE * 5);
        let more = now + MINUTE * 6;
        engine.lock_asked(more);
        engine.lock_starts(more);
        engine.lock_runs(true, more);
        assert_eq!(engine.next(more).0, []);
        assert!(engine.failed());
        // That it isn't locked is no news.
        engine.lock_is(false, more);
        assert!(engine.failed());
        engine.lock_starts(more);
        engine.lock_is(true, more + COMING);
        assert!(!engine.failed());
        assert_eq!(engine.next(more + TRIED).0, []);
        // Unlocked again, nothing is wrong.
        engine.lock_is(false, more + MINUTE);
        assert!(!engine.failed());
        engine.next(more + MINUTE * 2);
        assert_eq!(engine.problem(), "");
    }

    #[test]
    fn a_lock_screen_that_is_slow_is_told_of_but_not_ended() {
        let now = Instant::now();
        let mut engine = started(Choice::default(), false, now);
        engine.lock_starts(now);
        engine.lock_runs(true, now);
        let late = now + COMING + NOTICE;
        assert_eq!(engine.next(late), (vec![], Some(now + TRIED)));
        assert!(engine.failed());
        engine.lock_is(true, late);
        assert_eq!(engine.next(now + TRIED).0, []);
        assert!(!engine.failed() && engine.locked());
    }

    /// Nobody is there to read it, and each try leaves a crash behind.
    #[test]
    fn an_idle_computer_that_cannot_lock_asks_less_and_less_often() {
        let now = Instant::now();
        let mut engine = started(Choice::default(), false, now);
        unused(&mut engine, now);
        let mut at = now;
        let mut asked = Vec::new();
        while at < now + MINUTE * 60 * 8 {
            let (acts, next) = engine.next(at);
            if acts.contains(&Act::Lock) {
                asked.push((at - now).as_secs() / 60);
            }
            let Some(next) = next else { break };
            at = next;
        }
        assert_eq!(
            asked,
            [15, 16, 18, 22, 30, 46, 78, 142, 206, 270, 334, 398, 462]
        );
        assert!(engine.failed());
        // Somebody was there: as at first, not after an hour.
        key(&mut engine, at);
        unused(&mut engine, at);
        assert!(engine.next(at + MINUTE * 15).0.contains(&Act::Lock));
        assert_eq!(engine.next(at + MINUTE * 17).0, [Act::Lock]);
    }

    /// The word on the screen outlives the service that put it there.
    #[test]
    fn a_new_service_goes_on_saying_so_until_it_is_locked() {
        let now = Instant::now();
        let mut engine = started(Choice::default(), false, now);
        engine.failed_before();
        engine.lock_is(false, now);
        assert_eq!(engine.next(now).0, []);
        assert!(engine.failed());
        engine.lock_is(true, now);
        assert!(!engine.failed());
        engine.failed_before();
        assert!(!engine.failed());
    }

    #[test]
    fn the_lid_does_what_was_chosen_whatever_runs() {
        let now = Instant::now();
        let mut engine = started(Choice::default(), false, now);
        engine.supplied(laptop(false, false), false, now);
        assert!(!engine.has_the_lid());
        // logind suspends it: nothing to do here but to lock first.
        engine.supplied(laptop(false, true), false, now);
        assert_eq!(engine.next(now).0, []);
        assert!(engine.locks_before_sleep());

        engine.supplied(laptop(false, false), false, now);
        engine.choice.lid = Some(Lid::Lock);
        engine.hold(true, now);
        assert!(engine.has_the_lid());
        engine.supplied(laptop(false, true), false, now);
        assert_eq!(engine.next(now).0, [Act::Light(false), Act::Lock]);
        engine.lock_is(true, now);
        engine.supplied(laptop(false, false), false, now);
        assert_eq!(engine.next(now).0, [Act::Light(true)]);
        engine.lock_is(false, now);

        // With another display it stays on, and unlocked again it isn't locked once more.
        engine.supplied(laptop(false, true), true, now);
        assert_eq!(engine.next(now).0, [Act::Lock]);
        engine.lock_is(true, now);
        engine.lock_is(false, now);
        assert_eq!(engine.next(now).0, []);

        engine.supplied(laptop(false, false), false, now);
        engine.choice.lid = Some(Lid::Nothing);
        engine.supplied(laptop(false, true), false, now);
        assert_eq!(engine.next(now).0, [Act::Light(false)]);
    }

    #[test]
    fn unplugged_the_times_begin_anew() {
        let now = Instant::now();
        let mut engine = started(Choice::default(), false, now);
        engine.supplied(laptop(false, false), false, now);
        unused(&mut engine, now);
        run(&mut engine, now, 60);
        let later = now + MINUTE * 60;
        engine.supplied(laptop(true, false), false, later);
        let done = run(&mut engine, later, 16);
        assert_eq!(
            done,
            [
                (0, Act::Light(true)),
                (5, Act::Light(false)),
                (15, Act::Suspend)
            ]
        );
    }

    #[test]
    fn awake_again_without_a_lock_it_locks_before_it_lights() {
        let now = Instant::now();
        let mut engine = started(Choice::default(), false, now);
        engine.supplied(laptop(true, false), false, now);
        // It was asked for right before the suspend, and didn't come.
        assert!(engine.locks_before_sleep());
        engine.lock_asked(now);
        let woken = now + NOTICE;
        engine.woke(woken);
        let (acts, next) = engine.next(woken);
        assert_eq!(acts, [Act::Light(false), Act::Lock]);
        assert_eq!(next, Some(woken + COMING));
        // Whoever uses it doesn't change that.
        key(&mut engine, woken);
        assert_eq!(engine.next(woken).0, []);
        engine.lock_is(true, woken + NOTICE);
        assert_eq!(engine.next(woken + NOTICE).0, [Act::Light(true)]);

        // Where it never comes, the screens go on all the same, and it's asked for until it does.
        engine.lock_is(false, woken + MINUTE);
        engine.lock_runs(false, woken + MINUTE);
        engine.woke(woken + MINUTE);
        assert_eq!(
            engine.next(woken + MINUTE).0,
            [Act::Light(false), Act::Lock]
        );
        let late = woken + MINUTE + COMING;
        assert_eq!(engine.next(late).0, [Act::Light(true)]);
        assert_ne!(engine.problem(), "");
        assert_eq!(engine.next(woken + MINUTE + AGAIN).0, [Act::Lock]);

        // One that never locks is lit at once.
        let mut desktop = started(Choice::default(), false, now);
        desktop.choice.plugged.lock = Some(0);
        desktop.woke(now);
        assert_eq!(desktop.next(now).0, [Act::Light(true)]);
    }

    #[test]
    fn a_locked_computer_whose_lock_screen_ended_gets_it_again() {
        let now = Instant::now();
        let mut engine = started(Choice::default(), false, now);
        // It doesn't run, which is right while nothing is locked.
        engine.lock_runs(false, now);
        assert_eq!(engine.next(now + MINUTE).0, []);
        engine.lock_is(true, now + MINUTE);
        assert_eq!(
            engine.next(now + MINUTE),
            (vec![], Some(now + MINUTE + BARE))
        );
        engine.lock_runs(true, now + MINUTE);
        assert_eq!(engine.next(now + MINUTE + BARE).0, []);
        // It ends: with the password, the compositor says so in a moment.
        let end = now + MINUTE * 2;
        engine.lock_runs(false, end);
        assert_eq!(engine.next(end).0, []);
        engine.lock_is(false, end);
        assert_eq!(engine.next(end + BARE).0, []);
        // Without it, it's started, and again where that doesn't help. It's locked all the time, so
        // nothing is said of a lock screen that didn't come.
        engine.lock_is(true, end);
        assert_eq!(engine.next(end + BARE).0, [Act::Lock]);
        engine.lock_asked(end + BARE);
        assert_eq!(engine.next(end + BARE), (vec![], Some(end + BARE + COMING)));
        assert_eq!(engine.next(end + BARE + COMING).0, [Act::Lock]);
        assert_eq!(engine.problem(), "");
        engine.lock_runs(true, end + MINUTE);
        assert_eq!(engine.next(end + MINUTE * 2).0, []);
    }

    /// hyprlock unlocks first and tidies up then: it may crash or hang there.
    #[test]
    fn an_unlocked_computer_is_not_locked_again_by_a_program_that_crashes_late() {
        let now = Instant::now();
        let mut engine = started(Choice::default(), false, now);
        engine.lock_runs(true, now);
        engine.lock_is(true, now);
        // The right password, and it fails: systemd waits to start it again, so it counts as running.
        let unlocked = now + MINUTE;
        engine.lock_is(false, unlocked);
        engine.lock_runs(true, unlocked);
        let gone = unlocked + LEAVING;
        assert_eq!(engine.next(unlocked), (vec![], Some(gone)));
        assert_eq!(engine.next(gone), (vec![Act::EndLock], None));
        engine.lock_runs(false, gone);
        assert_eq!(engine.next(gone + BARE).0, []);

        // One asked for in that moment is a new one, and isn't ended.
        engine.lock_runs(true, now + MINUTE * 2);
        engine.lock_is(true, now + MINUTE * 2);
        engine.lock_is(false, now + MINUTE * 3);
        assert!(engine.lock_asked(now + MINUTE * 3));
        assert_eq!(engine.next(now + MINUTE * 3 + LEAVING).0, []);
        // Once more while that one comes up: it isn't ended. When it doesn't come, it is.
        assert!(!engine.lock_asked(now + MINUTE * 3 + NOTICE));
        assert!(engine.lock_asked(now + MINUTE * 4));
        // Nor is one that is locked by then, whoever started it.
        engine.lock_is(true, now + MINUTE * 4);
        engine.lock_is(false, now + MINUTE * 5);
        engine.lock_is(true, now + MINUTE * 5);
        assert_eq!(engine.next(now + MINUTE * 5 + LEAVING).0, []);
        // That it isn't locked when this service starts is no unlocking.
        let mut fresh = started(Choice::default(), false, now);
        fresh.lock_is(false, now);
        assert_eq!(fresh.next(now + LEAVING).0, []);
    }

    /// Whatever may be left of the one before; and nobody makes the desktop show.
    #[test]
    fn it_is_started_anew_unless_the_computer_is_locked() {
        let now = Instant::now();
        let mut engine = started(Choice::default(), false, now);
        assert!(engine.lock_asked(now));
        engine.lock_is(true, now);
        assert!(!engine.lock_asked(now + MINUTE));
        assert!(!engine.lock_due());
        engine.lock_is(false, now + MINUTE * 2);
        assert!(engine.lock_due());
        // That was its start, so nothing is left to end.
        assert_eq!(engine.next(now + MINUTE * 2 + LEAVING).0, []);
    }

    #[test]
    fn systemd_waits_for_longer_than_that_before_it_starts_it_again() {
        let unit = include_str!("../../../config/systemd/skyarch-lock.service");
        let wait = unit
            .lines()
            .find_map(|line| line.strip_prefix("RestartSec="));
        let wait: u64 = wait.unwrap().parse().unwrap();
        assert!(Duration::from_secs(wait) >= LEAVING * 3);
    }

    #[test]
    fn keep_awake_ends_by_the_clock_on_the_wall() {
        let now = Instant::now();
        let mut engine = started(Choice::default(), false, now);
        engine.keep_awake(Some(MINUTE * 60), now);
        // Suspended for 50 minutes, which this clock doesn't count.
        engine.awake_left(MINUTE * 10, now);
        assert_eq!(engine.awake(), Some(Some(now + MINUTE * 10)));
        engine.awake_left(Duration::ZERO, now);
        assert_eq!(engine.awake(), None);
        // Until it's turned off, no clock ends it.
        engine.keep_awake(None, now);
        engine.awake_left(Duration::ZERO, now);
        assert_eq!(engine.awake(), Some(None));
        engine.rest(now);
        engine.awake_left(MINUTE, now);
        assert_eq!(engine.awake(), None);
    }
}
