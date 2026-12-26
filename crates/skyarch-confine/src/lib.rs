//! Confines a program with Landlock before it starts: what is listed here is refused but where it is
//! granted. Its children inherit it, and nothing takes it back.
//!
//! What is refused: reading, writing, making and deleting files, listing folders, running programs, TCP and UDP, unix sockets (the session bus, Wayland,
//! Hyprland, the daemon's own), abstract sockets, and signals to processes outside. For skills'
//! tools (`skyarch_skills::run`) and for harnesses that need it (`skyarch_models::antigravity`).
//!
//! What isn't, as Landlock has no rule for it: seeing whether a file is there, its size and dates, and
//! changing the permissions, owner, dates and attributes (chmod, chown, utime, setxattr) of any file
//! that the user may. To do: a seccomp filter for those calls.
//!
//! It is a condition of starting: a kernel that lacks any of it is an error, not less
//! confinement. See `docs/reports/landlock.md`.

use std::fmt;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

use landlock::{
    ABI, Access, AccessFs, AccessNet, BitFlags, CompatLevel, Compatible, NetPort, PathBeneath,
    PathFd, Ruleset, RulesetAttr, RulesetCreated, RulesetCreatedAttr, RulesetStatus, Scope,
};

/// The Landlock version required: the first to limit UDP as well as TCP. The one before it was the
/// first to limit unix sockets.
const NEEDED: ABI = ABI::V10;

/// What programs and their libraries read at start, whatever they do. Missing ones are skipped.
const SYSTEM_READS: [&str; 6] = [
    "/etc/ld.so.cache",
    "/etc/localtime",
    "/etc/locale.conf",
    "/dev/urandom",
    "/dev/random",
    "/etc/ssl",
];
/// What a program with a network reads too: name resolution and certificates.
const NET_READS: [&str; 5] = [
    "/etc/resolv.conf",
    "/etc/hosts",
    "/etc/nsswitch.conf",
    "/etc/gai.conf",
    "/etc/ca-certificates",
];

/// The dynamic loader, by architecture.
const LOADERS: [&str; 2] = [
    "/usr/lib64/ld-linux-x86-64.so.2",
    "/usr/lib/ld-linux-aarch64.so.1",
];

/// Why a program can't be confined, in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

fn failed(e: impl fmt::Display) -> Error {
    Error(format!("the sandbox: {e}"))
}

/// What a program may do; anything not granted is refused.
#[derive(Debug)]
pub struct Confinement {
    ruleset: RulesetCreated,
    abi: ABI,
    own_process: bool,
}

impl Confinement {
    /// Refuses everything but reading what every program needs at start: `/usr`, the loader's
    /// cache, the locale, random numbers. An error where the kernel can't refuse all of it.
    pub fn new() -> Result<Confinement> {
        Confinement::with(NEEDED)
    }

    /// The same as far as this kernel can, for tests with a stand-in on an older one.
    #[cfg(feature = "stand-in")]
    pub fn as_far_as_possible() -> Result<Confinement> {
        [ABI::V10, ABI::V9, ABI::V8, ABI::V7, ABI::V6]
            .into_iter()
            .map(Confinement::with)
            .find(Result::is_ok)
            .unwrap_or_else(Confinement::new)
    }

    fn with(abi: ABI) -> Result<Confinement> {
        let ruleset = Ruleset::default()
            .set_compatibility(CompatLevel::HardRequirement)
            .handle_access(AccessFs::from_all(abi))
            .and_then(|r| r.handle_access(AccessNet::from_all(abi)))
            .and_then(|r| r.scope(Scope::from_all(abi)))
            .and_then(|r| r.create())
            .map_err(|e| {
                Error(format!(
                    "it takes Landlock {abi:?} (Linux 7.2), which this kernel lacks: {e}"
                ))
            })?;
        let mut confinement = Confinement {
            ruleset,
            abi,
            own_process: false,
        }
        .read("/usr")?
        .grant("/dev/null", read(abi) | AccessFs::WriteFile)?;
        for path in SYSTEM_READS {
            confinement = confinement.read_if_there(path)?;
        }
        Ok(confinement)
    }

    fn grant(mut self, path: impl AsRef<Path>, access: BitFlags<AccessFs>) -> Result<Confinement> {
        let path = path.as_ref();
        // A file takes only the rights that apply to files.
        let access = if path.is_dir() {
            access
        } else {
            access & AccessFs::from_file(self.abi)
        };
        if access.is_empty() {
            return Ok(self);
        }
        let fd = PathFd::new(path).map_err(|e| Error(format!("{}: {e}", path.display())))?;
        self.ruleset = self
            .ruleset
            .add_rule(PathBeneath::new(fd, access))
            .map_err(failed)?;
        Ok(self)
    }

    /// Reading a file, or a folder and all in it.
    pub fn read(self, path: impl AsRef<Path>) -> Result<Confinement> {
        let access = read(self.abi);
        self.grant(path, access)
    }

    /// The same for one that may be missing.
    pub fn read_if_there(self, path: impl AsRef<Path>) -> Result<Confinement> {
        if path.as_ref().exists() {
            self.read(path)
        } else {
            Ok(self)
        }
    }

    /// Reading, and running as a program.
    pub fn run(self, path: impl AsRef<Path>) -> Result<Confinement> {
        let access = AccessFs::from_read(self.abi);
        self.grant(path, access)
    }

    /// Running the program at `path`, and the dynamic loader, without which no program starts. The
    /// system's other programs can't be started as such; but the loader takes a program as its
    /// argument and only reads it, so a program that sets out to can still start any that it may
    /// read, a shell too. That gives it nothing more: what it starts is confined as it is itself.
    pub fn run_program(mut self, path: impl AsRef<Path>) -> Result<Confinement> {
        for loader in LOADERS.iter().filter(|path| Path::new(path).exists()) {
            self = self.run(loader)?;
        }
        self.run(path)
    }

    /// Reading and changing a file, or a folder and all in it; not running what is there.
    pub fn write(self, path: impl AsRef<Path>) -> Result<Confinement> {
        let access = AccessFs::from_all(self.abi) & !AccessFs::Execute;
        self.grant(path, access)
    }

    /// Reading what `/proc` says of the program itself (not of its children).
    pub fn read_own_process(mut self) -> Confinement {
        self.own_process = true;
        self
    }

    /// Connecting to the unix socket at `path`.
    pub fn socket(self, path: impl AsRef<Path>) -> Result<Confinement> {
        let access = AccessFs::from_all(self.abi) & AccessFs::ResolveUnix;
        self.grant(path, access)
    }

    /// Connecting to `ports`, TCP and UDP, of any computer, and finding computers by name. There
    /// is no rule for which computer.
    pub fn connect(self, ports: &[u16]) -> Result<Confinement> {
        self.ports(ports, AccessNet::ConnectTcp | AccessNet::ConnectSendUdp)
    }

    /// The same over TCP only (names are still looked up over UDP).
    pub fn connect_tcp(self, ports: &[u16]) -> Result<Confinement> {
        self.ports(ports, AccessNet::ConnectTcp.into())
    }

    fn ports(mut self, ports: &[u16], access: BitFlags<AccessNet>) -> Result<Confinement> {
        for path in NET_READS {
            self = self.read_if_there(path)?;
        }
        let known = AccessNet::from_all(self.abi);
        let dns = AccessNet::ConnectTcp | AccessNet::ConnectSendUdp;
        // DNS: a datagram to port 53 from an ephemeral port.
        let rules = ports.iter().map(|port| (*port, access));
        for (port, access) in rules.chain([(0, AccessNet::BindUdp.into()), (53, dns)]) {
            if (access & known).is_empty() {
                continue;
            }
            self.ruleset = self
                .ruleset
                .add_rule(NetPort::new(port, access & known))
                .map_err(failed)?;
        }
        Ok(self)
    }

    /// Has `command` start confined: if that fails, it doesn't start.
    #[allow(unsafe_code)]
    pub fn on(self, command: &mut Command) -> Result<()> {
        // The same ruleset once more, for the one rule only the new process can make.
        let own = if self.own_process {
            Option::<OwnedFd>::from(self.ruleset.try_clone().map_err(failed)?)
        } else {
            None
        };
        let mut ruleset = Some(self.ruleset);
        // SAFETY: between fork and exec only async-signal-safe work happens: the ruleset was built
        // before the fork, `read_own` makes two system calls, and `restrict_self` two more (prctl
        // and landlock_restrict_self), without allocating on success. On failure the error is a
        // plain OS error, which doesn't allocate either.
        unsafe {
            command.pre_exec(move || {
                if let Some(ruleset) = &own {
                    read_own(ruleset)?;
                }
                let ruleset = ruleset
                    .take()
                    .ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
                match ruleset.restrict_self() {
                    Ok(status) if status.ruleset == RulesetStatus::FullyEnforced => Ok(()),
                    _ => Err(io::Error::from_raw_os_error(libc::EPERM)),
                }
            });
        }
        Ok(())
    }
}

/// `struct landlock_path_beneath_attr`.
#[repr(C, packed)]
struct PathRule {
    allowed_access: u64,
    parent_fd: i32,
}

/// Grants this process reading its own folder in `/proc`. Before the fork `/proc/self` would be
/// the parent's, with its environment. Two system calls, no allocation.
#[allow(unsafe_code)]
fn read_own(ruleset: &OwnedFd) -> io::Result<()> {
    const LANDLOCK_RULE_PATH_BENEATH: libc::c_int = 1;
    // SAFETY: plain system calls. The path ends in a zero, the rule lives until the call returns,
    // and the new descriptor is closed when the program starts.
    unsafe {
        let folder = libc::open(
            c"/proc/self".as_ptr(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
        );
        if folder < 0 {
            return Err(io::Error::last_os_error());
        }
        let rule = PathRule {
            allowed_access: AccessFs::ReadFile as u64 | AccessFs::ReadDir as u64,
            parent_fd: folder,
        };
        let added = libc::syscall(
            libc::SYS_landlock_add_rule,
            ruleset.as_raw_fd(),
            LANDLOCK_RULE_PATH_BENEATH,
            &raw const rule,
            0 as libc::c_uint,
        );
        if added < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Reading, without running.
fn read(abi: ABI) -> BitFlags<AccessFs> {
    AccessFs::from_read(abi) & !AccessFs::Execute
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `script` confined as `grant` says, as far as this kernel can; what it printed. None
    /// where the kernel has no Landlock to speak of. Its errors are shown if the test fails.
    fn told(
        script: &str,
        grant: impl FnOnce(Confinement) -> Result<Confinement>,
    ) -> Option<String> {
        let confinement = Confinement::as_far_as_possible()
            .inspect_err(|e| eprintln!("skipped: {e}"))
            .ok()?;
        let mut command = Command::new("/usr/bin/sh");
        command.args(["-c", script]).env("SECRET_OF_THE_TEST", "x");
        grant(confinement).unwrap().on(&mut command).unwrap();
        let output = command.output().unwrap();
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
        Some(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    #[test]
    fn less_than_all_of_it_is_refused() {
        // On a kernel that has all of it there is nothing to see here.
        if Confinement::with(NEEDED).is_err() {
            let e = Confinement::new().unwrap_err();
            assert!(e.0.contains("which this kernel lacks"), "{e}");
        }
    }

    #[test]
    fn only_what_is_granted_can_be_read_written_and_run() {
        let dir = std::env::temp_dir().join(format!("skyarch-confine-{}", std::process::id()));
        for sub in ["ours", "read", "other"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
            std::fs::write(dir.join(sub).join("file"), sub).unwrap();
        }
        let script = format!(
            "cd /; for d in ours read other; do x=; read -r x 2>/dev/null < {0}/$d/file; echo \"$d:$x\"; \
             echo new 2>/dev/null > {0}/$d/new && echo \"wrote $d\"; done; \
             /usr/bin/true && echo ran; exit 0",
            dir.display()
        );
        let told = told(&script, |c| {
            // The shell and its loader, and nothing else of the system's programs.
            c.run_program("/usr/bin/sh")?
                .read(dir.join("read"))?
                .write(dir.join("ours"))
        });
        std::fs::remove_dir_all(&dir).unwrap();
        let Some(told) = told else { return };
        assert_eq!(told, "ours:ours\nwrote ours\nread:read\nother:\n");
    }

    #[test]
    fn what_the_loader_starts_is_confined_too() {
        let loader = LOADERS.iter().find(|path| Path::new(path).exists());
        let Some(loader) = loader else { return };
        let dir = std::env::temp_dir().join(format!("skyarch-confine-ld-{}", std::process::id()));
        for sub in ["ours", "read", "other"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
            std::fs::write(dir.join(sub).join("file"), format!("{sub}\n")).unwrap();
        }
        // Not with cat and touch: where coreutils is one program for all its tools (Ubuntu's, in
        // Rust), it may take the loader's name for the tool's, and does nothing.
        let script = format!(
            "cd /; /usr/bin/grep . {0}/read/file && echo ran; \
             for d in read other; do {loader} /usr/bin/grep . {0}/$d/file; done; \
             for d in ours read; do \
             {loader} /usr/bin/sed -n \"w {0}/$d/new\" {0}/read/file && echo \"wrote $d\"; done; \
             exit 0",
            dir.display()
        );
        let told = told(&script, |c| {
            c.run_program("/usr/bin/sh")?
                .read(dir.join("read"))?
                .write(dir.join("ours"))
        });
        std::fs::remove_dir_all(&dir).unwrap();
        let Some(told) = told else { return };
        // Not by itself; through the loader it starts, and reads and writes no more than the shell.
        assert_eq!(told, "read\nwrote ours\n");
    }

    #[test]
    fn its_own_process_is_its_own_not_its_parents() {
        let ours = std::process::id();
        let script = format!(
            "read -r x < /proc/self/stat && echo own; read -r x < /proc/{ours}/stat && echo parent"
        );
        let run = |c: Confinement| c.run("/usr");
        let Some(told_own) = told(&script, |c| Ok(run(c)?.read_own_process())) else {
            return;
        };
        assert_eq!(told_own, "own\n");
        assert_eq!(told(&script, run).unwrap(), "");
    }
}
