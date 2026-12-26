//! One install, from the confirmation to the finished system, and how far it is.

use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use std::{fs, io, thread};

use serde::Serialize;
use zbus::blocking::Connection;

use crate::answers::{Answers, Keyboard};
use crate::disks::{self, Disk, Sources};
use crate::medium::Medium;
use crate::password::{self, Secrets};
use crate::space::{self, Place};
use crate::{
    Backend, archinstall, bus, device, finish, firmware, keys, nvidia, pretend, shown, table,
};

/// `archinstall`'s own mount point.
pub const TARGET: &str = "/mnt";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum State {
    #[default]
    Ready,
    /// Waits for the keys to be held; nothing is touched yet.
    Confirm,
    Installing,
    Done,
    Failed,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Ready => "ready",
            State::Confirm => "confirm",
            State::Installing => "installing",
            State::Done => "done",
            State::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Stage {
    #[default]
    Checking,
    Disk,
    Base,
    Desktop,
    Settings,
    Finishing,
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Stage::Checking => "checking",
            Stage::Disk => "disk",
            Stage::Base => "base",
            Stage::Desktop => "desktop",
            Stage::Settings => "settings",
            Stage::Finishing => "finishing",
        }
    }
}

/// What the keys have to be held for, to show. The account too: another program may have called `Start`, for
/// the disk the person chose but with a user and password of its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Confirm {
    pub disk: String,
    pub model: String,
    pub size: u64,
    /// Where on the disk, and how large that is.
    pub place: Place,
    pub room: u64,
    /// The login name of the account that is made.
    pub user: String,
    /// The computer's name.
    pub host: String,
    pub encrypted: bool,
    /// The connection that called `Start`, as the bus names it (`:1.42`), so that the window can tell its own
    /// call from another program's, whatever that one filled in.
    pub by: String,
    pub keys: &'static str,
    /// How many seconds to hold them.
    pub hold: u64,
    /// Within how many seconds.
    pub seconds: u64,
    /// Something to know before, in words, or nothing.
    pub warning: &'static str,
}

#[derive(Debug, Default)]
pub struct Status {
    pub state: State,
    pub stage: Stage,
    pub message: String,
    /// What is waited for in the state `confirm`.
    pub confirm: Option<Confirm>,
    /// Whether the keys are down.
    pub holding: bool,
    /// Cancel was asked for.
    cancelled: bool,
    /// The disk may be written to from now on: too late to cancel.
    committed: bool,
}

/// The status, shared by the interface and the install's thread.
#[derive(Debug, Clone, Default)]
pub struct Progress(Arc<Mutex<Status>>);

impl Progress {
    pub fn get(&self) -> MutexGuard<'_, Status> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One install at a time, and none after one that worked. It begins with the wait for the keys.
    pub fn begin(&self) -> Result<(), &'static str> {
        let mut status = self.get();
        match status.state {
            State::Confirm => Err("An install is waiting for Super+Y already"),
            State::Installing => Err("An install is running already"),
            State::Done => Err("skyarch is installed: restart the computer"),
            State::Ready | State::Failed => {
                *status = Status {
                    state: State::Confirm,
                    ..Status::default()
                };
                Ok(())
            }
        }
    }

    pub fn cancel(&self) -> Result<(), &'static str> {
        let mut status = self.get();
        if !matches!(status.state, State::Confirm | State::Installing) {
            return Err("Nothing is being installed");
        }
        if status.committed {
            return Err("The disk is being written to: it is too late to cancel");
        }
        status.cancelled = true;
        Ok(())
    }

    pub fn cancelled(&self) -> bool {
        self.get().cancelled
    }

    /// From here on there is no cancelling, unless it was asked for before. The stage says so in the
    /// same moment: `checking` always means that the disk is as it was.
    fn commit(&self) -> Result<(), Stopped> {
        let mut status = self.get();
        if status.cancelled {
            return Err(Stopped::Cancelled);
        }
        status.committed = true;
        status.stage = Stage::Disk;
        Ok(())
    }
}

/// Why an install ended early.
#[derive(Debug, PartialEq, Eq)]
pub enum Stopped {
    Cancelled,
    /// The keys weren't held.
    Unconfirmed(String),
    Failed(String),
}

impl From<String> for Stopped {
    fn from(why: String) -> Stopped {
        Stopped::Failed(why)
    }
}

/// Tells the status and the bus how far the install is.
pub struct Reporter {
    pub progress: Progress,
    pub connection: Connection,
}

impl Reporter {
    pub fn stage(&self, stage: Stage) {
        self.progress.get().stage = stage;
        bus::announce(&self.connection);
    }

    /// Before the disk is first written to: too late to cancel, and the bus is told before anything
    /// is done to it.
    pub fn commit(&self) -> Result<(), Stopped> {
        self.progress.commit()?;
        bus::announce(&self.connection);
        Ok(())
    }

    pub fn line(&self, line: &str) {
        // The journal has it too, for when the window is gone.
        eprintln!("{line}");
        let stage = self.progress.get().stage;
        bus::tell_line(&self.connection, stage, line);
    }

    /// Waits, unless the install is cancelled meanwhile.
    pub fn pause(&self, time: Duration) -> Result<(), Stopped> {
        let until = Instant::now() + time;
        while Instant::now() < until {
            if self.progress.cancelled() {
                return Err(Stopped::Cancelled);
            }
            thread::sleep(Duration::from_millis(100).min(time));
        }
        Ok(())
    }

    /// Waits for the keys to be held for this disk.
    fn confirm(
        &self,
        hands: &mut dyn keys::Hands,
        answers: &Answers,
        disk: &Disk,
        warning: &'static str,
        by: String,
    ) -> Result<(), Stopped> {
        self.progress.get().confirm = Some(Confirm {
            disk: disk.name.clone(),
            model: disk.model.clone(),
            size: disk.size,
            place: answers.place.clone(),
            room: match &answers.place {
                Place::Disk => disk.size,
                Place::Free => disk.free.size,
                place => disk.partition(place).map_or(0, |part| part.size),
            },
            user: answers.user.clone(),
            host: answers.host.clone(),
            encrypted: answers.encrypt,
            by,
            keys: "Super+Y",
            hold: keys::HOLD.as_secs(),
            seconds: keys::PATIENCE.as_secs(),
            warning,
        });
        bus::announce(&self.connection);
        if !warning.is_empty() {
            self.line(warning);
        }
        let mut times = keys::Times {
            settle: keys::SETTLE,
            hold: keys::HOLD,
            patience: keys::PATIENCE,
        };
        if cfg!(test) {
            times.settle /= 100;
            times.hold /= 100;
            times.patience /= 10;
        }
        let outcome = keys::wait(hands, &self.progress, times, |down| {
            self.progress.get().holding = down;
            bus::announce(&self.connection);
        });
        let mut status = self.progress.get();
        status.confirm = None;
        status.holding = false;
        if outcome.is_ok() {
            status.state = State::Installing;
        }
        outcome
    }

    fn end(&self, outcome: Result<(), Stopped>) {
        let (state, message) = match outcome {
            Ok(()) => (State::Done, String::new()),
            Err(Stopped::Cancelled) => (State::Ready, String::new()),
            Err(Stopped::Unconfirmed(why)) => (State::Ready, why),
            Err(Stopped::Failed(why)) => (State::Failed, why),
        };
        {
            let mut status = self.progress.get();
            status.state = state;
            status.message.clone_from(&message);
        }
        bus::announce(&self.connection);
        if state != State::Ready {
            bus::tell_finished(&self.connection, state == State::Done, &message);
        }
    }
}

/// Installs in a thread of its own. `Progress::begin` has been called.
pub fn start(
    backend: Backend,
    answers: Answers,
    disk: Disk,
    secrets: Secrets,
    warning: &'static str,
    by: String,
    reporter: Reporter,
) {
    if let Backend::Pretend { hands, .. } = &backend {
        hands.hold(false); // keys left down by the last try
    }
    thread::spawn(move || {
        let outcome = caught(|| match backend {
            Backend::Real => {
                let medium = Medium::here()?;
                reporter.confirm(
                    &mut keys::Keyboards::new(&answers.keyboard),
                    &answers,
                    &disk,
                    warning,
                    by,
                )?;
                install(medium, &answers, &disk, secrets, &reporter)
            }
            Backend::Pretend { fail, mut hands } => reporter
                .confirm(&mut hands, &answers, &disk, warning, by)
                .and_then(|()| pretend::install(&disk, fail, &reporter)),
        });
        reporter.end(outcome);
    });
}

/// Turns a panic into a failure: the state would say `installing` for good otherwise. `archinstall` ends
/// with it (`archinstall::Running`).
fn caught(work: impl FnOnce() -> Result<(), Stopped>) -> Result<(), Stopped> {
    // Nothing the work had is used after it, and `Progress` stands a poisoned lock.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or_else(|_| {
        let why = "The installer has a bug and stopped. Restart the computer to try again; its log has the \
                   details (journalctl -u skyarch-installd)";
        Err(Stopped::Failed(why.into()))
    })
}

fn install(
    medium: Medium,
    answers: &Answers,
    disk: &Disk,
    secrets: Secrets,
    reporter: &Reporter,
) -> Result<(), Stopped> {
    reporter.stage(Stage::Checking);
    // Each is wiped as soon as it has been used: the password here, the passphrase below, and the
    // credentials once archinstall has them.
    let Secrets {
        password,
        passphrase,
    } = secrets;
    let hash = password::hash(&password).map_err(|e| format!("The password: {e}"))?;
    drop(password);
    let keymap = keymap(&reporter.connection, &answers.keyboard)
        .map_err(|e| format!("The keyboard layout: {e}"))?;
    wait_for_clock(reporter)?;
    wait_for_keyring()?;

    // The service's own folder in /run, readable by root only.
    let run = runtime_directory()?;
    let config = run.join("archinstall.json");

    // archinstall touches every disk it can open, so it can open this one only.
    device::own_mounts().map_err(|e| format!("Keeping the other disks out of it: {e}"))?;
    device::cover_others(disk)?;

    // The waiting took a while: is it still the disk that was confirmed? From here to the end no
    // other can take its name, though archinstall only gets the name.
    let held = device::hold(disk)?;
    let mut now = disks::list(&Sources::system()).map_err(|e| format!("Reading the disks: {e}"))?;
    space::look(&mut now);
    if !now.contains(disk) {
        return Err(format!("{} changed since you chose it", disk.name).into());
    }
    let credentials = archinstall::credentials(answers, &hash, &passphrase)?;
    drop(hash);
    // Beside others the encryption is made here.
    let passphrase = (answers.encrypt && answers.place != Place::Disk).then_some(passphrase);
    // For ExecStopPost=, if the service ends before the install does.
    finish::note(&run, disk).map_err(|e| format!("{}: {e}", run.display()))?;
    reporter.commit()?;

    // Caught here too, so that the disk is released after a panic as after any failure.
    let outcome = caught(|| {
        let made = if answers.place == Place::Disk {
            archinstall::clear(medium, disk)?;
            None
        } else {
            if let Some(part) = disk.partition(&answers.place) {
                archinstall::forget_keys(medium, &part.name, &part.fs);
            }
            let made = space::make(disk, &answers.place, &run)?;
            device::cover_parts(&made.others)?;
            space::format(disk, &made, passphrase.as_ref().map(|p| p.as_str()), &run).map_err(
                |e| {
                    format!(
                        "skyarch's new partitions couldn't be made ready. Everything else on the disk is as it was. ({e})"
                    )
                },
            )?;
            Some(made)
        };
        drop(passphrase);
        let mut content = archinstall::config(answers, disk, made.as_ref(), &keymap, in_vmware());
        if nvidia::wanted(answers) {
            nvidia::add(&mut content);
        }
        fs::write(&config, content.to_string())
            .map_err(|e| format!("{}: {e}", config.display()))?;
        let folder = shown::stand_in(&run).map_err(|e| format!("{}: {e}", run.display()))?;
        // None on a whole disk: there is nothing of others there.
        let hide = made.as_ref().map(|made| (&*folder, &*made.others));
        archinstall::run(medium, &config, hide, credentials, reporter)?;
        finish::finish(answers, disk, made.as_ref(), reporter)?;
        if let Some(made) = &made {
            space::finished(disk, made, &run)?;
        }
        // Last, as the system is whole without it.
        let now = table::read(&disks::node(&disk.name), disk.sector)
            .map_err(|e| format!("The disk's partitions can't be read again: {e:?}"))?;
        let boot = match &made {
            Some(made) => Some(&made.boot),
            None => now.entries.iter().find(|entry| entry.kind == space::ESP),
        };
        let boot = boot.ok_or_else(|| "The partition to start from isn't there".to_owned())?;
        firmware::start_from(disk, boot, &now.entries)?;
        Ok(())
    });
    // Also after a failure, so that the disk can be chosen again. Not being able to is no failure of
    // the install: something may still have a file open there, and the restart unmounts it too.
    if let Err(e) = finish::release(medium, &run, disk) {
        reporter.line(&format!("The new system is still open: {e}"));
    }
    drop(held);
    outcome
}

/// The service's own folder in /run.
pub fn runtime_directory() -> Result<PathBuf, String> {
    std::env::var_os("RUNTIME_DIRECTORY")
        .map(PathBuf::from)
        .ok_or_else(|| "RUNTIME_DIRECTORY isn't set".into())
}

/// Sets the layout with systemd-localed, and gives the console keymap it finds for it.
fn keymap(connection: &Connection, keyboard: &Keyboard) -> zbus::Result<String> {
    let localed = zbus::blocking::Proxy::new(
        connection,
        "org.freedesktop.locale1",
        "/org/freedesktop/locale1",
        "org.freedesktop.locale1",
    )?;
    // Two layouts need keys to go from one to the other.
    let options = if keyboard.layout.contains(',') {
        "grp:alt_shift_toggle"
    } else {
        ""
    };
    // Layout, model, variant, options; the console's too; without asking anybody.
    localed.call_method(
        "SetX11Keyboard",
        &(
            &keyboard.layout,
            "",
            &keyboard.variant,
            options,
            true,
            false,
        ),
    )?;
    let keymap: String = localed.get_property("VConsoleKeymap")?;
    Ok(if keymap.is_empty() {
        "us".into()
    } else {
        keymap
    })
}

/// Waits a while for the clock to be set: with a wrong one no package's signature is valid.
/// Goes on without, since a network may block the time servers and the clock be right anyway.
fn wait_for_clock(reporter: &Reporter) -> Result<(), Stopped> {
    let timedated =
        zbus::blocking::proxy::Builder::<zbus::blocking::Proxy>::new(&reporter.connection)
            .destination("org.freedesktop.timedate1")
            .and_then(|b| b.path("/org/freedesktop/timedate1"))
            .and_then(|b| b.interface("org.freedesktop.timedate1"))
            // It doesn't announce changes of this property, so it is asked every time.
            .map(|b| b.cache_properties(zbus::proxy::CacheProperties::No))
            .and_then(|b| b.build())
            .map_err(|e| format!("The clock: {e}"))?;
    for second in 0..45 {
        if timedated.get_property("NTPSynchronized").unwrap_or(false) {
            return Ok(());
        }
        if second == 0 {
            reporter.line("Waiting for the clock to be set from the network");
        }
        reporter.pause(Duration::from_secs(1))?;
    }
    reporter.line("The clock wasn't set from the network; going on");
    Ok(())
}

/// The medium makes pacman's keyring when it starts; without it no package can be checked.
/// `systemctl start` returns once it is made, at once if it was.
fn wait_for_keyring() -> Result<(), String> {
    let status = Command::new("systemctl")
        .args(["start", "pacman-init.service"])
        .status()
        .map_err(|e| format!("systemctl: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("pacman's keyring couldn't be made (pacman-init.service)".into())
    }
}

fn in_vmware() -> bool {
    fs::read_to_string("/sys/class/dmi/id/sys_vendor").is_ok_and(|v| v.trim() == "VMware, Inc.")
}

/// Whether the computer started through UEFI: `archinstall`'s systemd-boot needs it.
pub fn uefi() -> io::Result<bool> {
    fs::exists("/sys/firmware/efi")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_is_a_failure() {
        let end = caught(|| panic!("made up, for the test"));
        assert!(matches!(end, Err(Stopped::Failed(why)) if why.contains("bug")));
        assert_eq!(caught(|| Err(Stopped::Cancelled)), Err(Stopped::Cancelled));
    }

    #[test]
    fn one_install_at_a_time_and_cancelling_only_before_the_disk() {
        let progress = Progress::default();
        assert!(progress.cancel().is_err(), "nothing runs");
        progress.begin().unwrap();
        assert!(progress.begin().is_err());
        progress.cancel().unwrap();
        assert_eq!(progress.commit(), Err(Stopped::Cancelled));
        assert_eq!(progress.get().stage, Stage::Checking, "never written to");

        let progress = Progress::default();
        progress.begin().unwrap();
        assert_eq!(progress.get().state, State::Confirm);
        progress.get().state = State::Installing;
        assert_eq!(progress.get().stage, Stage::Checking);
        progress.commit().unwrap();
        // Said before anything is cleared, not only once archinstall begins with the disk.
        assert_eq!(progress.get().stage, Stage::Disk);
        assert!(progress.cancel().is_err());
        assert!(!progress.cancelled());

        progress.get().state = State::Failed;
        progress.begin().unwrap();
        assert!(progress.cancel().is_ok(), "a new try starts over");
        progress.get().state = State::Done;
        assert!(progress.begin().is_err());
    }
}
