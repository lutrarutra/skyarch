//! The console after Hyprland: as the text login needs it.
//!
//! Hyprland has the console draw nothing and take no keys. When it ends, logind puts that back; where it crashed,
//! a moment later. A text login that nobody sees and that hears no keys would be none, so it is put back here, too.

#![allow(unsafe_code)]

use std::io::{self, IsTerminal, Write as _};
use std::os::fd::AsRawFd;
use std::time::Duration;

// linux/kd.h and linux/vt.h, which the libc crate doesn't have.
const KDSETMODE: libc::c_ulong = 0x4B3A;
const KD_TEXT: libc::c_ulong = 0;
const KDSKBMODE: libc::c_ulong = 0x4B45;
const K_UNICODE: libc::c_ulong = 3;
const VT_SETMODE: libc::c_ulong = 0x5602;
const VT_AUTO: libc::c_char = 0;

#[repr(C)]
struct VtMode {
    mode: libc::c_char,
    waitv: libc::c_char,
    relsig: libc::c_short,
    acqsig: libc::c_short,
    frsig: libc::c_short,
}

/// Has the console draw and take keys again, empty, and without what was typed blindly before: that may be a password.
pub fn give_back() {
    let stdin = io::stdin();
    if !stdin.is_terminal() {
        return;
    }
    let fd = stdin.as_raw_fd();
    // Twice: logind may be at it at the same time.
    for wait in [0, 150] {
        std::thread::sleep(Duration::from_millis(wait));
        let mode = VtMode {
            mode: VT_AUTO,
            waitv: 0,
            relsig: 0,
            acqsig: 0,
            frsig: 0,
        };
        // SAFETY: calls on our own terminal, with a structure as the kernel has it. On a terminal that is no console they fail,
        // and nothing is to be done then.
        unsafe {
            libc::ioctl(fd, KDSKBMODE, K_UNICODE);
            libc::ioctl(fd, VT_SETMODE, &raw const mode);
            libc::ioctl(fd, KDSETMODE, KD_TEXT);
            libc::tcflush(fd, libc::TCIFLUSH);
        }
    }
    let mut out = io::stdout();
    let _ = out.write_all(b"\x1b[0m\x1b[?25h\x1b[2J\x1b[H");
    let _ = out.flush();
}
