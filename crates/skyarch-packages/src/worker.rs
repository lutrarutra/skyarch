//! Having a job done, in a process of its own.
//!
//! libalpm fetches for minutes and can't be stopped from within, and a package's scripts run in
//! the environment of whoever installs it. So each job gets a process: it has nothing from the
//! service's environment, let alone the caller's, and can end wherever it is.

use std::ffi::OsString;
use std::fmt::Debug;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use crate::job::{BrokeOff, Done, Event, Failed, Job};

/// What starts this program as a worker.
pub const ARGUMENT: &str = "--worker";
/// How often it is looked whether the job was stopped.
const LOOK: Duration = Duration::from_millis(100);
/// The longest line it may answer: a plan for thousands of packages is a few hundred thousand
/// characters.
const MAX_LINE: u64 = 32 << 20;
/// What the packages' scripts and hooks see, as if root had logged in and run pacman.
const ENVIRONMENT: [(&str, &str); 5] = [
    ("PATH", "/usr/local/sbin:/usr/local/bin:/usr/bin"),
    ("HOME", "/root"),
    ("USER", "root"),
    ("SHELL", "/bin/sh"),
    ("LANG", "C.UTF-8"),
];

/// Who does the jobs: the worker, or what stands for it in a test.
pub trait Runner: Debug + Send + Sync {
    /// Does `job`, telling `news` how far it is. If `stopped` says so before the system is changed,
    /// the job is given up, and this returns `Ok(None)`.
    fn run(
        &self,
        job: &Job,
        news: &mut dyn FnMut(&Event),
        stopped: &dyn Fn() -> bool,
    ) -> Result<Option<Done>, Failed>;
}

/// The worker's program.
#[derive(Debug, Clone)]
pub struct Worker {
    program: PathBuf,
    args: Vec<OsString>,
}

impl Worker {
    /// This program itself, as it is running: also after a newer one has been installed.
    pub fn this() -> Worker {
        Worker {
            program: "/proc/self/exe".into(),
            args: vec![ARGUMENT.into()],
        }
    }

    fn start(&self) -> std::io::Result<Child> {
        Command::new(&self.program)
            .args(&self.args)
            .env_clear()
            .envs(ENVIRONMENT)
            .current_dir("/")
            // It ends itself and what fetches for it, and nobody else.
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
    }
}

/// What is left of a job that broke off.
#[derive(Debug, Default)]
struct Left {
    planned: Vec<String>,
    /// Those of the planned that are installed or upgraded, not removed.
    installs: Vec<String>,
    done: Vec<String>,
    /// The package it broke off at.
    unfinished: Option<String>,
    /// Why.
    reason: Option<String>,
    /// Whether pacman's lists began to be renewed, and whether the system began to be changed.
    lists: bool,
    changing: bool,
    /// pacman's lock, while it is the job's.
    lock: Option<String>,
}

impl Left {
    fn note(&mut self, event: &Event) {
        match event {
            Event::Lists => self.lists = true,
            Event::Changing => self.changing = true,
            Event::Lock { file } => self.lock = file.clone(),
            Event::Package { name } if !self.done.contains(name) => self.done.push(name.clone()),
            Event::Unfinished { name } => self.unfinished = Some(name.clone()),
            Event::Reason { line } => self.reason = Some(line.clone()),
            _ => {}
        }
    }

    /// pacman's lock, if the job left it.
    fn locked(&self) -> Option<String> {
        let lock = self.lock.clone();
        lock.filter(|lock| Path::new(lock).exists())
    }

    /// The failure, with how far it got.
    fn of(self, mut failed: Failed) -> Failed {
        failed.lock = self.locked();
        failed.newer_lists = self.lists;
        if self.changing {
            let (done, not_done) = self.planned.into_iter().partition(|name| {
                self.done.contains(name) && self.unfinished.as_ref() != Some(name)
            });
            failed.changed = false;
            failed.broke_off = Some(Box::new(BrokeOff {
                done,
                not_done,
                again: self.unfinished.filter(|name| self.installs.contains(name)),
                reason: self.reason,
            }));
        }
        failed
    }
}

impl Runner for Worker {
    fn run(
        &self,
        job: &Job,
        news: &mut dyn FnMut(&Event),
        stopped: &dyn Fn() -> bool,
    ) -> Result<Option<Done>, Failed> {
        let mut child = self
            .start()
            .map_err(|e| Failed::new(format!("the job can't be started: {e}")))?;
        let mut input = child.stdin.take();
        let output = child.stdout.take().expect("piped");
        let mut left = Left::default();
        if let Job::Apply { plan, .. } = job {
            left.installs = plan
                .changes
                .iter()
                .map(|c| c.package.name.clone())
                .collect();
            let removed = plan.removals.iter().map(|r| r.name.clone());
            left.planned = left.installs.iter().cloned().chain(removed).collect();
        }
        let told = listen(output)?;
        let mut line = serde_json::to_vec(job).map_err(|e| Failed::new(e.to_string()))?;
        line.push(b'\n');
        // One that can't take its job ends, and that is seen below.
        let _ = input.as_mut().expect("piped").write_all(&line);
        let ended = loop {
            if input.is_some() && stopped() {
                // Its input closed is its sign to stop. If the system is being changed by then, it
                // goes on, and so does this.
                input = None;
            }
            let line = match told.recv_timeout(LOOK) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break None,
            };
            match serde_json::from_slice(&line) {
                Ok(Event::Done(done)) => break Some(Ok(done)),
                Ok(Event::Failed(failed)) => break Some(Err(failed)),
                Ok(event) => {
                    left.note(&event);
                    news(&event);
                }
                Err(e) => eprintln!("skyarch-pkgd: the worker told nonsense: {e}"),
            }
        };
        let status = child.wait();
        let late = left.lists || left.changing || left.locked().is_some();
        let given_up = input.is_none() && !late;
        match ended {
            Some(Ok(done)) => Ok(Some(done)),
            _ if given_up => Ok(None),
            Some(Err(failed)) => Err(left.of(failed)),
            None => {
                let how = status.map_or_else(|e| e.to_string(), |status| status.to_string());
                Err(left.of(Failed::new(format!("the job ended without a word ({how})"))))
            }
        }
    }
}

/// The lines of the worker's output, read on a thread of their own.
fn listen(output: impl Read + Send + 'static) -> Result<mpsc::Receiver<Vec<u8>>, Failed> {
    let (tell, told) = mpsc::channel();
    let started = thread::Builder::new().name("worker".into()).spawn(move || {
        let mut output = BufReader::new(output);
        loop {
            let mut line = Vec::new();
            let read = Read::take(&mut output, MAX_LINE).read_until(b'\n', &mut line);
            if !matches!(read, Ok(1..)) || tell.send(line).is_err() {
                return;
            }
        }
    });
    match started {
        Ok(_) => Ok(told),
        Err(e) => Err(Failed::new(format!("the job can't be followed: {e}"))),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs;

    use super::*;
    use crate::plan::tests::vlc;
    use crate::testing::{Folder, removal};

    fn shell(script: &str) -> Worker {
        Worker {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), format!("read job; {script}").into()],
        }
    }

    fn apply() -> Job {
        Job::Apply {
            plan: vlc(),
            by: 1000,
        }
    }

    const DONE: &str =
        r#"echo '{"event":"done","done":"applied","pacnew":[],"warnings":[],"restart":[]}'"#;

    #[test]
    fn a_job_tells_how_far_it_is_and_what_came_of_it() {
        let script = format!(
            r#"case $job in *'"by":1000'*) ;; *) exit 1;; esac
            echo '{{"event":"progress","stage":"fetching","percent":10}}'
            echo nonsense
            echo '{{"event":"package","name":"vlc"}}'
            {DONE}"#
        );
        let mut seen = 0;
        let done = shell(&script).run(&apply(), &mut |_| seen += 1, &|| false);
        assert_eq!(done, Ok(Some(Done::Applied(Default::default()))));
        assert_eq!(seen, 2);
    }

    #[test]
    fn nothing_of_the_service_s_environment_reaches_it() {
        // cargo sets a good many of its own.
        assert!(std::env::vars().any(|(name, _)| name.starts_with("CARGO")));
        let folder = Folder::new();
        let file = folder.path().join("env");
        let script = format!("/usr/bin/env > {}; pwd >> {0}; {DONE}", file.display());
        shell(&script)
            .run(&apply(), &mut |_| {}, &|| false)
            .unwrap();
        let env = fs::read_to_string(file).unwrap();
        for line in env.lines() {
            let name = line.split('=').next().unwrap();
            let own = ["PWD", "OLDPWD", "SHLVL", "_", "/"].contains(&name);
            assert!(own || ENVIRONMENT.iter().any(|(n, _)| *n == name), "{line}");
        }
        assert!(env.contains("HOME=/root\n"));
    }

    #[test]
    fn a_job_is_given_up_before_it_changes_anything() {
        let begun = Cell::new(false);
        let script =
            r#"echo '{"event":"progress","stage":"fetching","percent":1}'; read more; exit 1"#;
        let done = shell(script).run(&apply(), &mut |_| begun.set(true), &|| begun.get());
        assert_eq!(done, Ok(None));
    }

    #[test]
    fn a_job_that_changes_the_system_goes_on_to_its_end() {
        let begun = Cell::new(false);
        let script = format!(r#"echo '{{"event":"changing"}}'; read more; {DONE}"#);
        let done = shell(&script).run(&apply(), &mut |_| begun.set(true), &|| begun.get());
        assert!(matches!(done, Ok(Some(Done::Applied(_)))), "{done:?}");
    }

    #[test]
    fn one_that_broke_off_says_how_far_it_got() {
        let folder = Folder::new();
        let lock = folder.write("db.lck", "");
        let lock = lock.to_str().unwrap();
        let broken = |end: &str| {
            let script = format!(
                r#"echo '{{"event":"lock","file":"{lock}"}}'
                echo '{{"event":"changing"}}'
                echo '{{"event":"package","name":"libdvbpsi"}}'
                {end}"#
            );
            let done = shell(&script).run(&apply(), &mut |_| {}, &|| false);
            done.unwrap_err()
        };
        let killed = broken("kill -9 $$");
        assert!(killed.why.contains("signal: 9"), "{}", killed.why);
        assert_eq!(killed.lock.as_deref(), Some(lock));
        let left = killed.broke_off.unwrap();
        assert_eq!(
            (left.done, left.not_done),
            (vec!["libdvbpsi".into()], vec!["vlc".into()])
        );
        // It failed by itself, and gave the lock back.
        let failed = broken(&format!(
            r#"/usr/bin/rm {lock}; echo '{{"event":"failed","why":"a file can not be written"}}'"#
        ));
        assert_eq!(failed.why, "a file can not be written");
        assert!(failed.broke_off.is_some());
        assert_eq!(failed.lock, None);
    }

    #[test]
    fn a_package_it_broke_off_at_isn_t_done_whatever_was_told() {
        let script = r#"echo '{"event":"changing"}'
            echo '{"event":"package","name":"libdvbpsi"}'
            echo '{"event":"package","name":"vlc"}'
            echo '{"event":"reason","line":"could not extract usr/bin/vlc (Write failed)"}'
            echo '{"event":"unfinished","name":"vlc"}'
            echo '{"event":"failed","why":"transaction aborted"}'"#;
        let done = shell(script).run(&apply(), &mut |_| {}, &|| false);
        let left = done.unwrap_err().broke_off.unwrap();
        assert_eq!(left.done, ["libdvbpsi"]);
        assert_eq!(left.not_done, ["vlc"]);
        assert_eq!(left.again.as_deref(), Some("vlc"));
        let reason = "could not extract usr/bin/vlc (Write failed)";
        assert_eq!(left.reason.as_deref(), Some(reason));
        // One that was to go isn't one to install again.
        let mut plan = vlc();
        plan.removals.push(removal("vlc-old", Some("vlc")));
        let script = r#"echo '{"event":"changing"}'
            echo '{"event":"package","name":"vlc-old"}'
            echo '{"event":"unfinished","name":"vlc-old"}'; exit 1"#;
        let job = Job::Apply { plan, by: 1000 };
        let done = shell(script).run(&job, &mut |_| {}, &|| false);
        let left = done.unwrap_err().broke_off.unwrap();
        assert!(left.done.is_empty() && left.not_done.contains(&"vlc-old".into()));
        assert_eq!(left.again, None);
    }

    #[test]
    fn one_that_fails_after_pacman_got_newer_lists_says_so() {
        let begun = Cell::new(false);
        let script = r#"echo '{"event":"lists"}'; read more
            echo '{"event":"failed","why":"the disk is too small"}'"#;
        let failed = shell(script).run(&apply(), &mut |_| begun.set(true), &|| begun.get());
        let expected = Failed {
            newer_lists: true,
            ..Failed::new("the disk is too small")
        };
        assert_eq!(failed, Err(expected), "it was too late to stop it");
    }

    #[test]
    fn a_lock_that_was_left_is_told_though_nothing_was_changed() {
        let folder = Folder::new();
        let lock = folder.write("db.lck", "");
        let lock = lock.to_str().unwrap();
        let took = format!(r#"echo '{{"event":"lock","file":"{lock}"}}'"#);
        let progress = r#"echo '{"event":"progress","stage":"fetching","percent":1}'"#;
        let run = |script: &str, stop: bool| {
            let begun = Cell::new(false);
            let job = &mut |_: &Event| begun.set(true);
            shell(script).run(&apply(), job, &|| stop && begun.get())
        };
        let killed = run(&format!("{took}; {progress}; kill -9 $$"), false).unwrap_err();
        assert_eq!(killed.lock.as_deref(), Some(lock));
        assert_eq!(killed.broke_off, None);
        // As it was given up: it should have taken the lock away, and didn't.
        let stopped = run(&format!("{took}; read more; exit 1"), true).unwrap_err();
        assert_eq!(stopped.lock.as_deref(), Some(lock));
        // It gave the lock back, and another program has it now.
        let given = format!(r#"{took}; echo '{{"event":"lock","file":null}}'; exit 1"#);
        assert_eq!(run(&given, false).unwrap_err().lock, None);
    }

    #[test]
    fn one_that_fails_before_that_changed_nothing() {
        let failed = |end: &str| {
            let done = shell(end).run(&apply(), &mut |_| {}, &|| false);
            done.unwrap_err()
        };
        let why = r#"echo '{"event":"failed","why":"no network","changed":true}'"#;
        assert_eq!(failed(why), Failed::changed("no network"));
        assert!(
            failed("exit 3")
                .why
                .contains("without a word (exit status: 3)")
        );
        assert_eq!(failed("exit 3").broke_off, None);
    }
}
