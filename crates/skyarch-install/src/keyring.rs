//! The computer's clock and pacman's keyring, which have to agree before anything is installed.
//!
//! Many computers keep local time in their clock, as Windows does it, and Linux takes that for UTC. So the medium may
//! start hours ahead or behind, until the time comes from the network. pacman's own key says when it was made, and so does
//! its signature under each key it trusts: what was made with a clock that was ahead lies in the future once the clock is
//! right. Then gpg makes no signature with that key, and doesn't count the ones there are, and pacman refuses every
//! package.
//!
//! So the keyring is made here and not at the medium's start, anew for each try: once the clock is right, or, where no time
//! is to be had, once it can't be changed any more until the install ends.

use std::process::Command;
use std::time::Duration;

use crate::finish;
use crate::job::{Reporter, Stopped};

/// How long the time is waited for, in seconds.
const PATIENCE: u32 = 90;

const TIME: &str = "systemd-timesyncd.service";
/// Empties the keyring's folder in memory and makes a new one (iso/airootfs/etc/systemd/system/).
const KEYRING: &str = "pacman-init.service";
/// Renews Arch's keys in it once in a while.
const RENEWAL: &str = "archlinux-keyring-wkd-sync.service";

/// What is asked of the running system; made up in the tests.
pub trait Live {
    /// Whether the clock was set from the network.
    fn is_set(&self) -> bool;
    fn systemctl(&self, arguments: &[&str]) -> Result<(), String>;
    /// What a unit said when it ran last.
    fn said(&self, unit: &str) -> Vec<String>;
    /// What the clock says, in words.
    fn time(&self) -> String;
    /// A line for the person, under *Details*.
    fn line(&self, line: &str);
    /// Lets a second pass, unless the install is cancelled.
    fn second(&self) -> Result<(), Stopped>;
}

/// While this exists, the clock makes no jump.
#[derive(Debug)]
pub struct Steady<L: Live> {
    live: L,
    /// Nothing sets the clock until this is dropped.
    is_held: bool,
}

impl<L: Live> Drop for Steady<L> {
    fn drop(&mut self) {
        if self.is_held
            && let Err(e) = self.live.systemctl(&["start", TIME])
        {
            self.live.line(&e);
        }
    }
}

/// Waits for the right time and makes pacman's keyring. The clock stays as it is until what this gives is dropped.
pub fn ready<L: Live>(live: L) -> Result<Steady<L>, Stopped> {
    let steady = clock(live)?;
    let live = &steady.live;
    live.line("Making pacman's keyring");
    // It may be at work in there. Not being there is as good.
    let _ = live.systemctl(&["stop", RENEWAL]);
    let Err(why) = live.systemctl(&["restart", KEYRING]) else {
        return Ok(steady);
    };
    for line in live.said(KEYRING) {
        live.line(&line);
    }
    live.line(&why);
    let time = live.time();
    live.line(&format!("The computer's clock says {time}"));
    let clock = if steady.is_held {
        format!(
            " The computer's clock wasn't set from the network and says {time}: if that is wrong, set it in the \
             computer's firmware settings."
        )
    } else {
        String::new()
    };
    Err(Stopped::Failed(format!(
        "pacman's keyring couldn't be made, and without it no package can be checked. Nothing on the disk was \
         changed.{clock} What went wrong is under Details."
    )))
}

/// Waits a while for the clock to be set. Goes on without, since a network may block the time servers; but then it isn't
/// set later either, in the middle of the install.
fn clock<L: Live>(live: L) -> Result<Steady<L>, Stopped> {
    let mut steady = Steady {
        live,
        is_held: false,
    };
    let live = &steady.live;
    if live.is_set() {
        return Ok(steady);
    }
    live.line("Waiting for the clock to be set from the network");
    // At once: after some tries without a network it lets minutes pass before the next.
    if let Err(e) = live.systemctl(&["restart", TIME]) {
        live.line(&e);
    }
    for _ in 0..PATIENCE {
        live.second()?;
        if live.is_set() {
            live.line("The clock is set");
            return Ok(steady);
        }
    }
    match live.systemctl(&["stop", TIME]) {
        Ok(()) => live.line("The clock wasn't set from the network; going on with it as it is"),
        Err(e) => live.line(&e),
    }
    steady.is_held = true;
    Ok(steady)
}

/// The medium that runs.
pub struct Medium<'a> {
    reporter: &'a Reporter,
    timedated: zbus::blocking::Proxy<'static>,
}

impl<'a> Medium<'a> {
    pub fn new(reporter: &'a Reporter) -> Result<Medium<'a>, String> {
        let timedated =
            zbus::blocking::proxy::Builder::<zbus::blocking::Proxy>::new(&reporter.connection)
                .destination("org.freedesktop.timedate1")
                .and_then(|b| b.path("/org/freedesktop/timedate1"))
                .and_then(|b| b.interface("org.freedesktop.timedate1"))
                // It doesn't announce changes of this property, so it is asked every time.
                .map(|b| b.cache_properties(zbus::proxy::CacheProperties::No))
                .and_then(|b| b.build())
                .map_err(|e| format!("The clock: {e}"))?;
        Ok(Medium {
            reporter,
            timedated,
        })
    }
}

impl Live for Medium<'_> {
    fn is_set(&self) -> bool {
        // The kernel's own word: it is no any more once the clock was set by hand, or stood still.
        self.timedated
            .get_property("NTPSynchronized")
            .unwrap_or(false)
    }

    fn systemctl(&self, arguments: &[&str]) -> Result<(), String> {
        finish::run(Command::new("systemctl").args(arguments))
    }

    fn said(&self, unit: &str) -> Vec<String> {
        // By the number of the run, not by the time, which may have jumped.
        let run = output(Command::new("systemctl").args([
            "show",
            "--property=InvocationID",
            "--value",
            unit,
        ]));
        let mut journal = Command::new("journalctl");
        journal.args(["--boot", "--no-pager", "--output=cat", "--lines=40"]);
        output(journal.arg(format!("_SYSTEMD_INVOCATION_ID={}", run.trim())))
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn time(&self) -> String {
        let time = output(Command::new("date").args(["--utc", "+%F %H:%M UTC"]));
        time.trim().to_owned()
    }

    fn line(&self, line: &str) {
        self.reporter.line(line);
    }

    fn second(&self) -> Result<(), Stopped> {
        self.reporter.pause(Duration::from_secs(1))
    }
}

fn output(command: &mut Command) -> String {
    command
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    const HOUR: i64 = 3600;

    /// A computer whose clock is `off` by so many seconds until the time comes from the network.
    #[derive(Default)]
    struct Computer {
        off: Cell<i64>,
        now: Cell<i64>,
        /// How long the time service needs from its start, once there is a network at `online`. None: it is blocked.
        takes: Option<i64>,
        online: i64,
        /// When the service began its last try. None while it doesn't run.
        service: Cell<Option<i64>>,
        is_set: Cell<bool>,
        /// What the clock said when the keyring was made.
        keyring: Cell<Option<i64>>,
        is_broken: Cell<bool>,
        cancelled_at: Option<i64>,
        asked: RefCell<Vec<String>>,
        lines: RefCell<Vec<String>>,
    }

    impl Computer {
        /// As it is after its start, which was a while ago.
        fn new(off: i64, online: i64, takes: Option<i64>) -> Computer {
            let computer = Computer {
                takes,
                online,
                ..Computer::default()
            };
            computer.off.set(off);
            computer.service.set(Some(0));
            computer
        }

        fn clock(&self) -> i64 {
            self.now.get() + self.off.get()
        }

        fn pass(&self, seconds: i64) {
            for _ in 0..seconds {
                self.now.set(self.now.get() + 1);
                let (now, began) = (self.now.get(), self.service.get());
                if let (Some(began), Some(takes)) = (began, self.takes)
                    && began >= self.online
                    && now >= began + takes
                {
                    self.off.set(0);
                    self.is_set.set(true);
                }
            }
        }

        /// Whether pacman takes packages: nothing of the keyring is from the future.
        fn installs(&self) -> bool {
            self.keyring.get().is_some_and(|made| made <= self.clock())
        }

        fn lines(&self) -> String {
            self.lines.borrow().join("\n")
        }
    }

    impl Live for &Computer {
        fn is_set(&self) -> bool {
            self.is_set.get()
        }

        fn systemctl(&self, arguments: &[&str]) -> Result<(), String> {
            self.asked.borrow_mut().push(arguments.join(" "));
            match arguments {
                ["start" | "restart", TIME] => self.service.set(Some(self.now.get())),
                ["stop", TIME] => self.service.set(None),
                ["restart", KEYRING] if self.is_broken.get() => {
                    return Err("systemctl: Job for pacman-init.service failed".into());
                }
                // Its first half needs a while, and then the second has to agree with it.
                ["restart", KEYRING] => {
                    let made = self.clock();
                    self.pass(5);
                    if made > self.clock() {
                        return Err("the clock jumped".into());
                    }
                    self.keyring.set(Some(made));
                }
                ["stop", RENEWAL] => return Err("not loaded".into()),
                other => panic!("{other:?}"),
            }
            Ok(())
        }

        fn said(&self, unit: &str) -> Vec<String> {
            assert_eq!(unit, KEYRING);
            vec!["gpg: what went wrong".into()]
        }

        fn time(&self) -> String {
            "2020-01-01 00:00 UTC".into()
        }

        fn line(&self, line: &str) {
            self.lines.borrow_mut().push(line.into());
        }

        fn second(&self) -> Result<(), Stopped> {
            if self.cancelled_at.is_some_and(|at| at <= self.now.get()) {
                return Err(Stopped::Cancelled);
            }
            self.pass(1);
            Ok(())
        }
    }

    /// Ahead and behind, with the network there from the start, joined in the window long after it, slow, or without time.
    #[test]
    fn packages_are_taken_whatever_the_clock_said_at_the_start() {
        for off in [
            0,
            HOUR,
            14 * HOUR,
            -5 * HOUR,
            -12 * HOUR,
            -5 * 365 * 24 * HOUR,
        ] {
            for (what, online, takes) in [
                ("at once", 0, Some(5)),
                ("later", 600, Some(5)),
                ("slow", 600, Some(80)),
                ("too slow", 600, Some(120)),
                ("blocked", 600, None),
            ] {
                let computer = Computer::new(off, online, takes);
                // One that was made at the start says nothing.
                computer.keyring.set(Some(off));
                computer.pass(620);
                let steady = ready(&computer).unwrap();
                assert!(computer.installs(), "{off} {what}");
                // The install takes long, and the time could come in the middle of it.
                computer.pass(3000);
                assert!(computer.installs(), "{off} {what}: later");
                let is_right = !["too slow", "blocked"].contains(&what);
                assert_eq!(computer.is_set.get(), is_right, "{off} {what}");
                assert_eq!(steady.is_held, !is_right);
                drop(steady);
                assert!(computer.service.get().is_some(), "it may be set again");
            }
        }
    }

    #[test]
    fn the_time_is_asked_for_only_where_it_is_missing() {
        let computer = Computer::new(HOUR, 0, Some(5));
        computer.pass(10);
        drop(ready(&computer).unwrap());
        assert_eq!(
            *computer.asked.borrow(),
            [
                "stop archlinux-keyring-wkd-sync.service",
                "restart pacman-init.service"
            ]
        );
    }

    #[test]
    fn a_failure_says_what_went_wrong_and_the_next_try_begins_anew() {
        let computer = Computer::new(0, 0, None);
        computer.is_broken.set(true);
        let Err(Stopped::Failed(why)) = ready(&computer) else {
            panic!("it is broken");
        };
        assert!(why.contains("Nothing on the disk was changed"), "{why}");
        assert!(why.contains("says 2020-01-01"), "{why}");
        for part in [
            "gpg: what went wrong",
            "Job for pacman-init.service",
            "2020",
        ] {
            assert!(computer.lines().contains(part), "{part}");
        }
        assert!(computer.service.get().is_some(), "the clock is let go");

        computer.is_broken.set(false);
        assert!(ready(&computer).is_ok() && computer.installs());
        let restarts = |unit: &str| {
            let asked = computer.asked.borrow();
            let of = format!("restart {unit}");
            asked.iter().filter(|asked| **asked == of).count()
        };
        assert_eq!((restarts(TIME), restarts(KEYRING)), (2, 2));

        // With the right time the clock isn't blamed.
        let computer = Computer::new(0, 0, Some(1));
        computer.is_broken.set(true);
        let Err(Stopped::Failed(why)) = ready(&computer) else {
            panic!("it is broken");
        };
        assert!(!why.contains("clock"), "{why}");
    }

    #[test]
    fn cancel_ends_the_wait() {
        let mut computer = Computer::new(HOUR, 0, None);
        computer.cancelled_at = Some(3);
        assert_eq!(ready(&computer).err(), Some(Stopped::Cancelled));
        assert!(computer.keyring.get().is_none() && computer.service.get().is_some());
    }

    /// The unit makes a new keyring each time, in memory only, and not before it is asked to.
    #[test]
    fn the_mediums_unit_does_what_is_asked_here() {
        let units = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../iso/airootfs/etc/systemd/system/"
        );
        let unit = std::fs::read_to_string(format!("{units}{KEYRING}")).unwrap();
        let steps: Vec<&str> = (unit.lines())
            .filter_map(|line| line.strip_prefix("ExecStart=/usr/bin/"))
            .collect();
        assert_eq!(
            steps,
            [
                "find /etc/pacman.d/gnupg -xdev -mindepth 1 -delete",
                "pacman-key --init",
                "pacman-key --populate"
            ]
        );
        assert!(unit.contains("BindsTo=etc-pacman.d-gnupg.mount\n"));
        assert!(!unit.contains("[Install]"));
        let wanted = std::fs::read_dir(format!("{units}multi-user.target.wants"));
        assert!(!wanted.is_ok_and(|mut wanted| {
            wanted.any(|unit| unit.is_ok_and(|unit| unit.file_name() == KEYRING))
        }));
    }
}
