//! Having `skyarch-flatpak` do a job: a process of its own for each, which ends with it.
//!
//! Flatpak's library is C, and fetches from the network for minutes. In a process of its own it
//! can be stopped whenever the person says so, and nothing it does reaches the daemon, which may
//! see the whole screen.

use std::fmt::Debug;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use crate::job::{Done, Event, Failed, Job, Progress};

/// The program's name.
const PROGRAM: &str = "skyarch-flatpak";
/// Where the package puts it: nobody starts it by hand.
const INSTALLED: &str = "/usr/lib/skyarch";
/// How often a running job looks whether it was stopped.
const LOOK: Duration = Duration::from_millis(100);
/// How long a stopped job may take to clean up.
const TO_STOP: Duration = Duration::from_secs(5);
/// The longest line it may answer: a plan's metadata is a few thousand characters.
const MAX_LINE: u64 = 4 << 20;

/// Who does the jobs: the program, or what stands for it in a test.
pub trait Flatpak: Debug + Send + Sync {
    /// Does `job`, telling `progress` how far it is, unless `stopped` says so meanwhile: then it
    /// returns `Ok(None)`, with the job given up.
    fn run(
        &self,
        job: &Job,
        progress: &mut dyn FnMut(Progress),
        stopped: &dyn Fn() -> bool,
    ) -> Result<Option<Done>, Failed>;
}

/// The program.
#[derive(Debug, Clone)]
pub struct Worker {
    program: PathBuf,
    args: Vec<String>,
    start: Start,
}

/// Starts a program: who has it started says what of its own it gets.
pub type Start = fn(&mut Command) -> io::Result<Child>;

impl Worker {
    /// The one that came with this program: beside it, or where the package puts it.
    pub fn find(start: Start) -> Option<Worker> {
        let beside = std::env::current_exe()
            .ok()
            .and_then(|exe| Some(exe.parent()?.join(PROGRAM)));
        beside
            .into_iter()
            .chain([Path::new(INSTALLED).join(PROGRAM)])
            .find(|program| program.is_file())
            .map(|program| Worker {
                program,
                args: Vec::new(),
                start,
            })
    }
}

/// Ends the process with whatever holds it.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Running {
    /// Waits for the end for up to `within`.
    fn ends(&mut self, within: Duration) {
        let until = Instant::now() + within;
        while Instant::now() < until && matches!(self.0.try_wait(), Ok(None)) {
            thread::sleep(LOOK / 4);
        }
    }
}

impl Flatpak for Worker {
    fn run(
        &self,
        job: &Job,
        progress: &mut dyn FnMut(Progress),
        stopped: &dyn Fn() -> bool,
    ) -> Result<Option<Done>, Failed> {
        let failed = |what: &str, e: &dyn std::fmt::Display| {
            Failed::new(format!("{} {what}: {e}", self.program.display()))
        };
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let child = (self.start)(&mut command).map_err(|e| failed("can't be started", &e))?;
        let mut child = Running(child);
        let mut input = child.0.stdin.take().expect("piped");
        let output = child.0.stdout.take().expect("piped");
        let mut line = serde_json::to_string(job).map_err(|e| Failed::new(e.to_string()))?;
        line.push('\n');
        input
            .write_all(line.as_bytes())
            .map_err(|e| failed("took no job", &e))?;
        let (tell, told) = mpsc::channel();
        thread::Builder::new()
            .name("flatpak".into())
            .spawn(move || {
                let mut output = BufReader::new(output);
                loop {
                    let mut line = Vec::new();
                    let read =
                        std::io::Read::take(&mut output, MAX_LINE).read_until(b'\n', &mut line);
                    if !matches!(read, Ok(1..)) || tell.send(line).is_err() {
                        return;
                    }
                }
            })
            .map_err(|e| failed("can't be read", &e))?;
        loop {
            if stopped() {
                // Its input closed is its sign to stop.
                drop(input);
                child.ends(TO_STOP);
                return Ok(None);
            }
            let line = match told.recv_timeout(LOOK) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(failed("ended without an answer", &"see the journal"));
                }
            };
            match serde_json::from_slice(&line).map_err(|e| failed("answered nonsense", &e))? {
                Event::Progress(now) => progress(now),
                Event::Done(done) => {
                    child.ends(TO_STOP);
                    return Ok(Some(done));
                }
                Event::Failed(why) => {
                    child.ends(TO_STOP);
                    return Err(why);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(script: &str) -> Worker {
        Worker {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            start: Command::spawn,
        }
    }

    #[test]
    fn a_job_is_told_how_far_it_is_and_ends() {
        let worker = shell(
            r#"read job
            case $job in *refresh*) ;; *) exit 1;; esac
            echo '{"event":"progress","percent":10}'
            echo '{"event":"progress","percent":90}'
            echo '{"event":"done","done":"nothing"}'"#,
        );
        let mut seen = Vec::new();
        let done = worker.run(&Job::Refresh, &mut |p| seen.push(p.percent), &|| false);
        assert_eq!(done, Ok(Some(Done::Nothing)));
        assert_eq!(seen, [10, 90]);
    }

    #[test]
    fn a_job_that_fails_says_why() {
        let run = |script: &str| {
            let done = shell(script).run(&Job::Refresh, &mut |_| {}, &|| false);
            done.unwrap_err()
        };
        assert_eq!(
            run(r#"read job; echo '{"event":"failed","why":"no network"}'"#),
            Failed::new("no network")
        );
        assert!(run("read job").why.contains("without an answer"));
        assert!(run("read job; echo hello").why.contains("nonsense"));
    }

    #[test]
    fn closing_its_input_stops_a_job() {
        // It cleans up once its input is closed, and would sleep on otherwise.
        let file = std::env::temp_dir().join(format!("skyarch-worker-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let script = format!(
            r#"read job; echo '{{"event":"progress","percent":1}}'; read more; echo > {}; exit"#,
            file.display()
        );
        let begun = std::cell::Cell::new(false);
        let started = Instant::now();
        let done = shell(&script).run(&Job::Refresh, &mut |_| begun.set(true), &|| begun.get());
        assert_eq!(done, Ok(None));
        assert!(started.elapsed() < TO_STOP);
        assert!(file.exists());
        std::fs::remove_file(&file).unwrap();
    }
}
