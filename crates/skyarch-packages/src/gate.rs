//! The line between a job that can still be given up and one that can't.
//!
//! libalpm can't be stopped while it fetches: pacman itself takes its lock away and ends, wherever
//! it is. So does this, but only as long as nothing of the system has been changed. The two can
//! meet, a stop and the first change, and one of them comes first: then the other doesn't happen.

use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::job::{Event, Progress, Stage};

/// How often a job says that it gets on while its percent stays the same.
const GETS_ON: Duration = Duration::from_secs(30);

/// Tells how far the job is, and guards its first change.
pub struct Gate {
    state: Mutex<State>,
    never: Condvar,
    out: Mutex<Out>,
}

#[derive(Debug, Default)]
struct State {
    /// The lock that is this job's.
    lock: Option<PathBuf>,
    /// Whether that is pacman's, and not the one of the service's own folder.
    pacmans: bool,
    /// It can't be given up any more, though no package is changed yet.
    settled: bool,
    changing: bool,
    stopped: bool,
}

struct Out {
    to: Box<dyn Write + Send>,
    said: Option<Said>,
}

/// How far the job was when that was told last.
#[derive(Debug, PartialEq)]
struct Said {
    progress: Progress,
    bytes: u64,
    at: Instant,
}

impl Said {
    /// Whether `now` is worth telling: something new, or the same after a while in which more came in.
    /// On a slow line one percent of a large upgrade takes many minutes, and whoever keeps the
    /// computer awake for the job goes by what it tells.
    fn is_outdated_by(&self, now: &Said) -> bool {
        let gets_on = now.bytes != self.bytes && now.at.duration_since(self.at) >= GETS_ON;
        self.progress != now.progress || gets_on
    }
}

impl fmt::Debug for Gate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Gate").finish_non_exhaustive()
    }
}

impl Gate {
    pub fn new(to: Box<dyn Write + Send>) -> Gate {
        Gate {
            state: Mutex::default(),
            never: Condvar::new(),
            out: Mutex::new(Out { to, said: None }),
        }
    }

    /// Tells the service; whether it still listens doesn't matter to the job.
    pub fn tell(&self, event: &Event) {
        if let Ok(line) = serde_json::to_string(event) {
            let mut out = self.out.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = writeln!(out.to, "{line}").and_then(|()| out.to.flush());
        }
    }

    /// How far it is, told when that is something new.
    pub fn progress(&self, stage: Stage, percent: u8) {
        self.gets_on(stage, percent, 0);
    }

    /// The same while something is fetched, `bytes` of it by now: also told now and then as long as
    /// more comes in.
    pub fn gets_on(&self, stage: Stage, percent: u8, bytes: u64) {
        let progress = Progress {
            stage,
            percent: percent.min(100),
        };
        let now = Said {
            progress: progress.clone(),
            bytes,
            at: Instant::now(),
        };
        {
            let mut out = self.out.lock().unwrap_or_else(PoisonError::into_inner);
            if out
                .said
                .as_ref()
                .is_some_and(|said| !said.is_outdated_by(&now))
            {
                return;
            }
            out.said = Some(now);
        }
        self.tell(&Event::Progress(progress));
    }

    /// Takes a lock with `take`, and remembers that it is this job's. The service is told of
    /// `pacmans`: if the job is killed, that one is in everybody's way.
    pub fn locking<T, E>(
        &self,
        file: &Path,
        pacmans: bool,
        take: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let mut state = self.unless_stopped();
        let taken = take()?;
        state.lock = Some(file.to_owned());
        state.pacmans = pacmans;
        if pacmans {
            let file = Some(file.display().to_string());
            self.tell(&Event::Lock { file });
        }
        Ok(taken)
    }

    /// Gives the lock back with `give`.
    pub fn unlocking<T>(&self, give: impl FnOnce() -> T) -> T {
        let mut state = self.unless_stopped();
        let given = give();
        state.lock = None;
        if std::mem::take(&mut state.pacmans) {
            self.tell(&Event::Lock { file: None });
        }
        given
    }

    /// Goes on to give pacman the newer lists, unless the job was stopped: from here on it goes to
    /// its end. This never returns to a job that was stopped.
    pub fn settle(&self) {
        let mut state = self.unless_stopped();
        state.settled = true;
        self.tell(&Event::Lists);
    }

    /// Goes on to change the system, unless the job was stopped: then this never returns, as the
    /// process ends.
    pub fn change(&self) {
        let mut state = self.unless_stopped();
        if !state.changing {
            state.changing = true;
            self.tell(&Event::Changing);
        }
    }

    pub fn is_changing(&self) -> bool {
        self.state().changing
    }

    /// Stops the job, if it isn't too late for that: `true` when the process is to end now. It has
    /// given pacman's lock back then, as pacman does.
    pub fn stop(&self) -> bool {
        let mut state = self.state();
        if state.changing || state.settled {
            return false;
        }
        state.stopped = true;
        if let Some(lock) = state.lock.take()
            && let Err(e) = fs::remove_file(&lock)
        {
            eprintln!("skyarch-pkgd: {}: {e}", lock.display());
        }
        true
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn unless_stopped(&self) -> MutexGuard<'_, State> {
        let mut state = self.state();
        while state.stopped {
            state = self
                .never
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        state
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use super::*;
    use crate::testing::{self, Folder};

    #[test]
    fn a_job_that_is_stopped_gives_the_lock_back_and_changes_nothing() {
        let folder = Folder::new();
        let lock = folder.path().join("db.lck");
        let gate = Arc::new(Gate::new(Box::new(std::io::sink())));
        gate.locking(&lock, true, || fs::write(&lock, "")).unwrap();
        assert!(gate.stop());
        assert!(!lock.exists());
        // The job, on its own thread, gets no further than its first change.
        let (tell, told) = mpsc::channel();
        let job = gate.clone();
        thread::spawn(move || {
            job.change();
            tell.send(()).unwrap();
        });
        assert!(told.recv_timeout(Duration::from_millis(100)).is_err());
        assert!(!gate.is_changing());
    }

    #[test]
    fn a_job_that_changes_the_system_is_not_stopped_and_keeps_the_lock() {
        let folder = Folder::new();
        let lock = folder.path().join("db.lck");
        let said = testing::Said::default();
        let gate = Gate::new(Box::new(said.clone()));
        gate.locking(&lock, true, || fs::write(&lock, "")).unwrap();
        gate.change();
        gate.change();
        assert!(!gate.stop());
        assert!(lock.exists());
        gate.unlocking(|| fs::remove_file(&lock)).unwrap();
        // The service's own folder is nobody else's business.
        gate.locking(&lock, false, || fs::write(&lock, "")).unwrap();
        gate.unlocking(|| fs::remove_file(&lock)).unwrap();
        let file = Some(lock.display().to_string());
        assert_eq!(
            said.events(),
            [
                Event::Lock { file },
                Event::Changing,
                Event::Lock { file: None }
            ]
        );
    }

    #[test]
    fn a_job_that_gave_pacman_newer_lists_goes_on() {
        let said = testing::Said::default();
        let gate = Gate::new(Box::new(said.clone()));
        gate.settle();
        assert!(!gate.stop());
        assert!(!gate.is_changing());
        gate.change();
        assert_eq!(said.events(), [Event::Lists, Event::Changing]);
    }

    #[test]
    fn the_lock_of_another_program_stays() {
        let folder = Folder::new();
        let lock = folder.write("db.lck", "");
        let gate = Gate::new(Box::new(std::io::sink()));
        assert!(gate.locking(&lock, true, || Err::<(), _>("taken")).is_err());
        assert!(gate.stop());
        assert!(lock.exists());
    }

    #[test]
    fn the_same_progress_is_told_once() {
        let said = testing::Said::default();
        let gate = Gate::new(Box::new(said.clone()));
        for percent in [1, 1, 2, 250, 100] {
            gate.progress(Stage::Fetching, percent);
        }
        assert_eq!(said.events().len(), 3);
    }

    #[test]
    fn a_slow_line_says_that_it_gets_on() {
        let start = Instant::now();
        let at = |percent, bytes, seconds| Said {
            progress: Progress {
                stage: Stage::Fetching,
                percent,
            },
            bytes,
            at: start + Duration::from_secs(seconds),
        };
        let said = at(3, 1000, 0);
        assert!(!said.is_outdated_by(&at(3, 2000, 10)));
        assert!(said.is_outdated_by(&at(3, 2000, 30)));
        assert!(!said.is_outdated_by(&at(3, 1000, 600)), "nothing comes in");
        assert!(said.is_outdated_by(&at(4, 2000, 1)));
    }
}
