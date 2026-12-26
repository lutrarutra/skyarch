//! Starting a program (a harness's, the one that installs apps) with nothing of the daemon's in its hands.

// `pre_exec` and `close_range`: system calls without a safe wrapper in std.
#![allow(unsafe_code)]

use std::fs::File;
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, ExitStatus};

/// Starts `command`, which gets its standard streams and no other open file of the daemon's: one that came
/// over the bus (an inhibitor of logind's) isn't marked to be closed in a new program from its first
/// moment on, and a program that has it keeps the computer awake for as long as it runs. And it can be asked
/// to stop with SIGINT, also where the daemon ignores that, as a shell's job in the background does.
pub fn spawn(command: &mut Command) -> io::Result<Child> {
    // SAFETY: between fork and exec only two system calls are made, both of which may be there. The first
    // closes nothing yet, so the pipe that std reports a failure over still works, and an OS error doesn't
    // allocate.
    unsafe {
        command.pre_exec(|| {
            let flags = libc::CLOSE_RANGE_CLOEXEC as libc::c_int;
            if libc::close_range(3, libc::c_uint::MAX, flags) != 0
                || libc::signal(libc::SIGINT, libc::SIG_DFL) == libc::SIG_ERR
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command.spawn()
}

/// A program that was started [`apart`], through a process that holds it.
#[derive(Debug)]
pub struct Kept {
    /// The holder, which every process that comes of the program stays below, also one that starts a session of its
    /// own and whose parent has gone. It ends once the last of them has.
    pub holder: Child,
    ended: File,
}

impl Kept {
    /// How the program itself ended, if it has: what it left may still run.
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let mut status = [0; 4];
        match self.ended.read(&mut status) {
            Ok(4) => Ok(Some(ExitStatus::from_raw(i32::from_ne_bytes(status)))),
            // Somebody ended the holder.
            Ok(_) => Ok(Some(ExitStatus::from_raw(libc::SIGKILL))),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }
}

/// Starts `command` like [`spawn`], in a session of its own, so that it has no terminal and all it starts
/// can be ended with it, and never with more rights than it has now: `sudo` and the like don't work in it.
pub fn apart(command: &mut Command) -> io::Result<Kept> {
    use rustix::pipe::{PipeFlags, pipe_with};
    let (ended, tells) = pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK)?;
    let to = tells.as_raw_fd();
    // SAFETY: between fork and exec only system calls are made, whose errors don't allocate. `clone` with these
    // arguments is a fork without the C library's part of it, which isn't allowed here; the holder never gets back
    // to code that would miss that.
    unsafe {
        command.pre_exec(move || {
            rustix::process::setsid()?;
            rustix::thread::set_no_new_privs(true)?;
            if libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1) != 0 {
                return Err(io::Error::last_os_error());
            }
            match libc::syscall(libc::SYS_clone, libc::SIGCHLD, 0, 0, 0, 0) {
                -1 => Err(io::Error::last_os_error()),
                0 => Ok(()),
                program => hold(program as libc::pid_t, to),
            }
        });
    }
    let holder = spawn(command)?;
    Ok(Kept {
        holder,
        ended: ended.into(),
    })
}

/// What the holder does: tells `to` how `program` ended, and stays until nothing is left below it.
///
/// # Safety
/// Only in a process that was just forked and has one thread. It makes system calls and nothing else.
unsafe fn hold(program: libc::pid_t, to: libc::c_int) -> ! {
    // SAFETY: none of these calls takes a pointer to anything but this function's own variables. Its files are
    // closed for those at the other ends: the daemon would wait for the end of what the program prints, and for
    // the word that it has started.
    unsafe {
        libc::signal(libc::SIGTERM, libc::SIG_IGN);
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
        let to = to as libc::c_uint;
        if to > 0 {
            libc::close_range(0, to - 1, 0);
        }
        libc::close_range(to + 1, libc::c_uint::MAX, 0);
        loop {
            let mut status = 0;
            let gone = libc::waitpid(-1, &mut status, 0);
            if gone == program {
                libc::write(to as libc::c_int, (&raw const status).cast(), 4);
            } else if gone == -1 && *libc::__errno_location() == libc::ECHILD {
                libc::_exit(0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_gets_no_file_of_the_daemons() {
        // As one that came over the bus: not marked.
        let open = rustix::io::dup(io::stderr()).unwrap();
        let there = format!("/proc/self/fd/{}", open.as_raw_fd());
        let has = |start: fn(&mut Command) -> io::Result<Child>| {
            let mut test = start(Command::new("test").args(["-e", &there])).unwrap();
            test.wait().unwrap().success()
        };
        assert!(has(Command::spawn));
        assert!(!has(spawn));
        // A program that isn't there is still told.
        assert!(spawn(&mut Command::new("/nowhere")).is_err());
    }

    #[test]
    fn what_comes_of_a_program_stays_below_its_holder() {
        use std::process::Stdio;
        use std::time::{Duration, Instant};
        let mut command = Command::new("sh");
        command.args(["-c", "(setsid sleep 300 & echo $!); exit 3"]);
        let mut kept = apart(command.stdin(Stdio::null()).stdout(Stdio::piped())).unwrap();
        let mut left = [0; 16];
        let count = kept.holder.stdout.as_mut().unwrap().read(&mut left);
        let left = std::str::from_utf8(&left[..count.unwrap()]).unwrap().trim();
        let left: i32 = left.parse().unwrap();
        let since = Instant::now();
        let status = loop {
            if let Some(status) = kept.try_wait().unwrap() {
                break status;
            }
            assert!(since.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(status.code(), Some(3));
        let holder = i64::from(kept.holder.id());
        assert!(crate::processes::descends(i64::from(left), holder));
        assert!(kept.holder.try_wait().unwrap().is_none());
        let left = rustix::process::Pid::from_raw(left).unwrap();
        rustix::process::kill_process(left, rustix::process::Signal::KILL).unwrap();
        assert!(kept.holder.wait().unwrap().success());
        // One that isn't there is told as such.
        assert!(apart(&mut Command::new("/nowhere")).is_err());
    }

    #[test]
    fn a_program_can_be_interrupted_where_the_daemon_ignores_that() {
        // SIGINT's bit in the mask of ignored signals.
        let ignores = |command: &mut Command| {
            let out = command.stdout(std::process::Stdio::piped());
            let out = spawn(out).unwrap().wait_with_output().unwrap();
            let status = String::from_utf8(out.stdout).unwrap();
            let mask = status.lines().find_map(|l| l.strip_prefix("SigIgn:"));
            u64::from_str_radix(mask.unwrap().trim(), 16).unwrap() & 0b10 != 0
        };
        // SAFETY: a system call that takes no pointers. Nothing else in the tests sends SIGINT to them.
        let before = unsafe { libc::signal(libc::SIGINT, libc::SIG_IGN) };
        let ignored = ignores(Command::new("cat").arg("/proc/self/status"));
        // SAFETY: as above, with what was there.
        unsafe { libc::signal(libc::SIGINT, before) };
        assert!(!ignored);
    }
}
