//! What sets a computer up as root: two programs, which check the same answers in the same way.
//!
//! `skyarch-first-startd` makes the account at the first start of a computer that came with skyarch on its disk
//! ([`first`]).
//!
//! `skyarch-installd` installs skyarch on a disk, for the *Install skyarch* window. It
//! exists only on the live medium, runs as root, and offers `ai.skyarch.Install1` on the system
//! bus (docs/onboarding.md). It checks the answers, has `archinstall` do the work, and then checks
//! that the new system is really there. `--pretend` offers the same interface on the session bus
//! with made-up disks and touches nothing, for building the window.

mod answers;
mod archinstall;
mod bus;
mod chroot;
mod container;
mod device;
mod disks;
mod fat;
mod finish;
mod firmware;
pub mod first;
mod job;
mod keyring;
mod keys;
mod medium;
mod ntfs;
mod nvidia;
mod others;
mod password;
mod pretend;
mod shown;
mod space;
mod table;

use std::process::ExitCode;

use keys::Pretended;
use medium::Medium;

const USAGE: &str = "\
Usage: skyarch-installd [--pretend [--fail] | --release]

Installs skyarch on a disk, or beside what is on it, for the installer window, over D-Bus (ai.skyarch.Install1).
systemd starts it on the live medium; it needs root.

  --pretend  on the session bus, with made-up disks: goes through an install without doing any
             of it, in about half a minute. The keys that confirm it are pressed over D-Bus:
             busctl --user call ai.skyarch.Install1 /ai/skyarch/Install1 \\
               ai.skyarch.Install1.Pretend Hold b true
  --fail     with --pretend: the install fails halfway
  --release  for ExecStopPost=: closes the disk's encryption if the service ended in the middle";

/// What does the work behind the interface.
#[derive(Debug, Clone)]
pub enum Backend {
    Real,
    Pretend { fail: bool, hands: Pretended },
}

impl Backend {
    fn pretend(fail: bool) -> Backend {
        Backend::Pretend {
            fail,
            hands: Pretended::default(),
        }
    }

    pub fn is_real(&self) -> bool {
        matches!(self, Backend::Real)
    }
}

/// `skyarch-installd`.
pub fn installd() -> ExitCode {
    // archinstall's lsblk, while others' partitions are on the drive.
    if std::env::args()
        .next()
        .is_some_and(|name| name.ends_with("/lsblk") || name == "lsblk")
    {
        return shown::lsblk();
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let backend = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => Backend::Real,
        ["--pretend"] => Backend::pretend(false),
        ["--pretend", "--fail"] => Backend::pretend(true),
        ["--release"] => {
            let released = Medium::here()
                .and_then(|medium| finish::close_after(medium, &job::runtime_directory()?));
            return match released {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("skyarch-installd: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        ["-h" | "--help"] => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        ["--version"] => {
            println!("skyarch-installd {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if backend.is_real() && !rustix::process::geteuid().is_root() {
        eprintln!("skyarch-installd: needs root (or --pretend, to try the window)");
        return ExitCode::FAILURE;
    }
    if backend.is_real()
        && let Err(e) = Medium::here()
    {
        eprintln!("skyarch-installd: {e}");
        return ExitCode::FAILURE;
    }
    match bus::serve(backend) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("skyarch-installd: {e}");
            ExitCode::FAILURE
        }
    }
}
