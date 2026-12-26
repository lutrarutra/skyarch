//! The signals that end us, as a descriptor to be waited for with the rest.
//!
//! They are caught, not blocked: what is blocked stays so in the programs that a process starts or turns into, and
//! those would never hear that they should end. What is caught is as usual there.

#![allow(unsafe_code)]

use std::io;
use std::os::fd::BorrowedFd;
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};

const ALL: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP];

/// Can be read once one of them came, and from then on: nobody reads it. Open as long as this process is.
static CAME: AtomicI32 = AtomicI32::new(-1);

/// Only what is allowed in a signal's handler, and `errno` as it was.
extern "C" fn came(_: libc::c_int) {
    let one = 1_u64;
    // SAFETY: `write` is allowed here, and gets the eight bytes that an eventfd takes. `errno` is this thread's own.
    unsafe {
        let errno = *libc::__errno_location();
        libc::write(CAME.load(Ordering::Relaxed), (&raw const one).cast(), 8);
        *libc::__errno_location() = errno;
    }
}

/// Catches them from here on. Called once.
pub fn listen() -> io::Result<BorrowedFd<'static>> {
    // SAFETY: plain calls into the C library with structures of its own making; the descriptor is new and never closed.
    unsafe {
        let fd = libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        CAME.store(fd, Ordering::Relaxed);
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = came as extern "C" fn(libc::c_int) as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART;
        for signal in ALL {
            if libc::sigaction(signal, &action, std::ptr::null_mut()) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(BorrowedFd::borrow_raw(fd))
    }
}

/// Whether one of them comes within `wait`, or came before.
pub fn told(signals: BorrowedFd, wait: Duration) -> bool {
    let begun = Instant::now();
    loop {
        let left = wait.saturating_sub(begun.elapsed());
        let left = Timespec::try_from(left).ok();
        match poll(&mut [PollFd::new(&signals, PollFlags::IN)], left.as_ref()) {
            // By the very signal, most likely.
            Err(rustix::io::Errno::INTR) => {}
            Ok(n) => return n > 0,
            Err(_) => return false,
        }
    }
}

/// Turns this process into `command`, which hears a signal that comes on the way there. One that came before ends us.
/// Returns only where it can't be done.
pub fn turn_into(command: &mut Command) -> io::Error {
    let hold = |how| {
        // SAFETY: plain calls into the C library with a set of its own making, allowed before an exec, too.
        let done = unsafe {
            let mut set = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            for signal in ALL {
                libc::sigaddset(&mut set, signal);
            }
            libc::sigprocmask(how, &set, std::ptr::null_mut())
        };
        if done == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    };
    // Held back until the handler is gone, which would only mark a descriptor that nobody looks at any more.
    let usual = move || {
        for signal in ALL {
            // SAFETY: a plain call into the C library, allowed before an exec.
            unsafe { libc::signal(signal, libc::SIG_DFL) };
        }
        hold(libc::SIG_UNBLOCK)
    };
    if let Err(e) = hold(libc::SIG_BLOCK) {
        return e;
    }
    let fd = CAME.load(Ordering::Relaxed);
    // SAFETY: it is never closed.
    if fd >= 0 && told(unsafe { BorrowedFd::borrow_raw(fd) }, Duration::ZERO) {
        std::process::exit(0);
    }
    // SAFETY: it calls only what is allowed there.
    unsafe { command.pre_exec(usual) }.exec()
}
