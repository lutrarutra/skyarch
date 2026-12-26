//! The harness processes the daemon has running, whatever for: a conversation, a question about models or
//! limits, a sign-in. One that is turned off (`skyarch agent off`) ends then, not when it is done, and so
//! does one whose processes would undo a sign-out ([`signing_out`]).

use std::io;
use std::process::{Child, ExitStatus};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process, kill_process_group};
use skyarch_models::agents::Agent;

/// How long a process may take to end when asked, before it is killed.
const GRACE: Duration = Duration::from_secs(2);

struct Process {
    pid: u32,
    harness: &'static Agent,
    ended: Arc<OnceLock<End>>,
}

impl Process {
    /// Ends it at once, with all of its group where it has one of its own. Only for one in the list:
    /// that wasn't waited for yet, so the number is still its own.
    fn kill(&self, why: End) {
        let _ = self.ended.set(why);
        kill(self.pid);
    }
}

fn kill(process: u32) {
    if let Some(pid) = i32::try_from(process).ok().and_then(Pid::from_raw) {
        // Not there when it is in the daemon's own group.
        let _ = kill_process_group(pid, Signal::KILL);
        let _ = kill_process(pid, Signal::KILL);
    }
}

/// Why a process was ended before it was done.
#[derive(Debug, Clone, Copy)]
enum End {
    Off,
    SignedOut,
}

/// What a chat says when its process was ended for a sign-out, which may fail after that.
fn signed_out(harness: &Agent) -> String {
    format!("it was ended to sign out of {}", harness.name)
}

struct Processes {
    running: Vec<Process>,
    /// The harnesses that are being signed out of, once for each time: none of theirs may start.
    signing_out: Vec<&'static str>,
}

static PROCESSES: Mutex<Processes> = Mutex::new(Processes {
    running: Vec::new(),
    signing_out: Vec::new(),
});

fn processes() -> MutexGuard<'static, Processes> {
    PROCESSES.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the person turned `harness` off. Not being able to tell ends nothing that runs, but nothing
/// starts then either ([`super::program`]).
pub fn is_off(harness: &Agent) -> bool {
    skyarch_models::Paths::user()
        .and_then(|paths| skyarch_models::agents::is_off(&paths, harness))
        .unwrap_or(false)
}

/// A harness process that is known to run, until dropped.
#[derive(Debug)]
pub struct Running {
    pid: u32,
    harness: &'static Agent,
    ended: Arc<OnceLock<End>>,
}

impl Running {
    /// Notes `child`, a process of `harness` just started. If that was turned off meanwhile, or is
    /// being signed out of, the child is ended, and why is the error.
    pub fn of(harness: &'static Agent, child: &mut Child) -> Result<Running, String> {
        let mut processes = processes();
        // Looked at with the list held: [`end_turned_off`] comes after, and finds it there, or came
        // before, and then this sees what it saw.
        let refused = if is_off(harness) {
            Some(harness.off())
        } else if processes.signing_out.contains(&harness.id) {
            Some(format!("{} is being signed out", harness.name))
        } else {
            None
        };
        if let Some(why) = refused {
            kill(child.id());
            let _ = child.wait();
            return Err(why);
        }
        let running = Running {
            pid: child.id(),
            harness,
            ended: Arc::default(),
        };
        processes.running.push(Process {
            pid: running.pid,
            harness,
            ended: running.ended.clone(),
        });
        Ok(running)
    }

    /// Why it was ended, if it was: its harness was turned off, or signed out of.
    pub fn why_ended(&self) -> Option<String> {
        self.ended.get().map(|why| match why {
            End::Off => self.harness.off(),
            End::SignedOut => signed_out(self.harness),
        })
    }

    /// How `child`, the process it is of, ended, if it has: with that, its number is free for another.
    pub fn try_wait(&self, child: &mut Child) -> io::Result<Option<ExitStatus>> {
        let mut processes = processes();
        let status = child.try_wait()?;
        if status.is_some() {
            processes.running.retain(|p| p.pid != self.pid);
        }
        Ok(status)
    }

    /// To be called before the process is waited for: its number may be another's afterwards.
    pub fn forget(&self) {
        processes().running.retain(|p| p.pid != self.pid);
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.forget();
    }
}

/// Those that run now, by their process and the ID of their harness.
pub fn all() -> Vec<(u32, &'static str)> {
    let processes = processes();
    let running = processes.running.iter();
    running.map(|p| (p.pid, p.harness.id)).collect()
}

/// Ends the processes of the harnesses that are turned off, and returns when they are gone.
pub fn end_turned_off() {
    super::processes().stop(|session| is_off(session.harness));
    let off = |p: &Process| is_off(p.harness);
    // Those in the list weren't waited for yet, so the numbers are still theirs. Asked first, not
    // killed: Codex's launcher passes that on to the Codex it started.
    let signal = |signal: Signal| {
        let processes = processes();
        let mut left = false;
        for process in processes.running.iter().filter(|p| off(p)) {
            let _ = process.ended.set(End::Off);
            left = true;
            if let Some(pid) = i32::try_from(process.pid).ok().and_then(Pid::from_raw) {
                let _ = kill_process(pid, signal);
            }
        }
        left
    };
    if !signal(Signal::TERM) {
        return;
    }
    let until = Instant::now() + GRACE;
    while Instant::now() < until {
        thread::sleep(Duration::from_millis(20));
        if !processes().running.iter().any(off) {
            return;
        }
    }
    signal(Signal::KILL);
}

/// While this is there, no process of the harness starts.
#[derive(Debug)]
pub struct SigningOut(&'static str);

impl Drop for SigningOut {
    fn drop(&mut self) {
        let mut processes = processes();
        if let Some(at) = processes.signing_out.iter().position(|id| *id == self.0) {
            processes.signing_out.remove(at);
        }
    }
}

/// Ends all of `harness`'s processes, those that carry out a request too, before it is signed out of:
/// one that still ran could renew the sign-in and so bring it back. None starts until what this gives is
/// dropped. An error when one doesn't end.
pub fn signing_out(harness: &'static Agent) -> Result<SigningOut, String> {
    processes().signing_out.push(harness.id);
    let signing_out = SigningOut(harness.id);
    super::processes().stop(|session| session.harness.id == harness.id);
    let its = |p: &&Process| p.harness.id == harness.id;
    for process in processes().running.iter().filter(its) {
        process.kill(End::SignedOut);
    }
    let until = Instant::now() + GRACE;
    // Whoever started one waits for it; that it has ended is enough.
    while !(processes().running.iter().filter(its)).all(|p| super::process_has_ended(p.pid)) {
        if Instant::now() > until {
            return Err(format!(
                "{} didn't stop, so you are still signed in to it",
                harness.name
            ));
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(signing_out)
}
