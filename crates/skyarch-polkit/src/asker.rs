//! The program that asks, from `/proc`.

use std::fs;
use std::path::{Path, PathBuf};

use crate::request::plain;

/// How far up a program's parents are looked at.
const DEPTH: usize = 16;
/// skyarch's agent, and the service it runs in.
const DAEMON: &str = "skyarchd";
const UNIT: &str = "skyarchd.service";
/// What starts every program of a session, from the system's own files: that says nothing about the
/// one that asks.
const SESSION: [&str; 5] = ["systemd", "init", "Hyprland", "start-hyprland", "uwsm"];

/// Which program asks. Its name is that of its file where that can be read. A program can see to it
/// that it can't, and then there is only what it calls itself, which may be anything.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Asker {
    pub name: String,
    /// Its file, when that can be read. It can't for another user's, as a service of the system.
    pub path: Option<String>,
    /// The nearest other program that started it: the terminal of a shell's command.
    pub from: Option<Starter>,
    /// skyarch's agent started it itself, or is it: a hint, not proof. What it had a terminal or an
    /// app start isn't told from what the person did there, nor what it had systemd start.
    pub agent: bool,
    /// It runs as the system's administrator already.
    pub system: bool,
}

/// A program that started another.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Starter {
    pub name: String,
    /// The name is its file's; else it is only what it calls itself.
    pub known: bool,
}

impl Asker {
    /// The program that runs as process `pid`, if it still does.
    pub fn of(pid: u32) -> Option<Asker> {
        Asker::read(Path::new("/proc"), pid)
    }

    fn read(proc: &Path, pid: u32) -> Option<Asker> {
        let asks = Process::read(proc, pid)?;
        let mut asker = Asker {
            name: asks.name(),
            path: asks.exe.as_ref().map(|exe| plain(&exe.to_string_lossy())),
            from: None,
            // A process stays in the service it was started in, though what started it has ended and
            // systemd is its parent.
            agent: asks.name() == DAEMON || in_service(proc, pid),
            system: asks.root,
        };
        let mut next = asks.parent;
        let mut session = false;
        for _ in 0..DEPTH {
            let Some(parent) = Process::read(proc, next) else {
                break;
            };
            let name = parent.name();
            asker.agent |= name == DAEMON;
            session |= next == 1 || parent.is_session();
            let known = parent.exe.is_some();
            // One that hides its file is told, whatever it calls itself.
            if asker.from.is_none() && !session && (!known || name != asker.name) {
                asker.from = Some(Starter { name, known });
            }
            next = parent.parent;
        }
        Some(asker)
    }
}

/// Whether process `pid` is in the service of skyarch's agent, by its control group.
fn in_service(proc: &Path, pid: u32) -> bool {
    fs::read_to_string(proc.join(pid.to_string()).join("cgroup")).is_ok_and(|groups| {
        groups
            .lines()
            .any(|g| g.split('/').any(|part| part == UNIT))
    })
}

struct Process {
    exe: Option<PathBuf>,
    /// What it calls itself.
    comm: String,
    parent: u32,
    /// It has root's rights. (Its folder's owner doesn't tell: that is root for each that hides its
    /// file, too.)
    root: bool,
}

impl Process {
    fn read(proc: &Path, pid: u32) -> Option<Process> {
        if pid == 0 {
            return None;
        }
        let dir = proc.join(pid.to_string());
        let stat = fs::read_to_string(dir.join("stat")).ok()?;
        // The name in brackets may hold anything, brackets too.
        let (open, close) = (stat.find('(')?, stat.rfind(')')?);
        let status = fs::read_to_string(dir.join("status")).ok()?;
        let users = status.lines().find_map(|l| l.strip_prefix("Uid:"))?;
        Some(Process {
            exe: fs::read_link(dir.join("exe")).ok(),
            comm: stat.get(open + 1..close)?.to_owned(),
            parent: stat[close + 1..].split_whitespace().nth(1)?.parse().ok()?,
            // The real one, then the one in effect.
            root: users.split_whitespace().nth(1)? == "0",
        })
    }

    /// Whether it is what a session consists of: by its name, and a place only the administrator
    /// writes to.
    fn is_session(&self) -> bool {
        let system = self.exe.as_ref().is_some_and(|e| e.starts_with("/usr"));
        system && SESSION.contains(&self.name().as_str())
    }

    fn name(&self) -> String {
        let file = self.exe.as_ref().and_then(|exe| exe.file_name());
        match file {
            // The kernel says so of a file replaced since, as by an upgrade.
            Some(file) => plain(file.to_string_lossy().trim_end_matches(" (deleted)")),
            None => plain(&self.comm),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::testing::Folder;

    fn known(name: &str) -> Option<Starter> {
        Some(Starter {
            name: name.into(),
            known: true,
        })
    }

    /// Processes as (pid, parent, what it calls itself, its file).
    fn proc(processes: &[(u32, u32, &str, Option<&str>)]) -> Folder {
        let folder = Folder::new();
        for (pid, parent, comm, exe) in processes {
            let dir = folder.0.join(pid.to_string());
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("stat"), format!("{pid} ({comm}) S {parent} 1 1 0")).unwrap();
            let user = if *pid == 1 { 0 } else { 1000 };
            let status = format!("Name:\t{comm}\nUid:\t1000\t{user}\t0\t0\n");
            fs::write(dir.join("status"), status).unwrap();
            let group = "0::/user.slice/user@1000.service/app.slice/x.scope\n";
            fs::write(dir.join("cgroup"), group).unwrap();
            if let Some(exe) = exe {
                symlink(exe, dir.join("exe")).unwrap();
            }
        }
        folder
    }

    #[test]
    fn a_program_goes_by_its_file_not_by_what_it_calls_itself() {
        let proc = proc(&[
            (1, 0, "systemd", None),
            (20, 1, "Hyprland", Some("/usr/bin/Hyprland")),
            (30, 20, "kitty", Some("/usr/bin/kitty")),
            (40, 30, "System) S 1 (Update", Some("/home/sky/.cache/x")),
        ]);
        let asker = Asker::read(&proc.0, 40).unwrap();
        assert_eq!(asker.name, "x");
        assert_eq!(asker.path.as_deref(), Some("/home/sky/.cache/x"));
        assert_eq!(asker.from, known("kitty"));
        assert!(!asker.agent && !asker.system);
        assert!(Asker::read(&proc.0, 1).unwrap().system);
        // Started by the session itself.
        let kitty = Asker::read(&proc.0, 30).unwrap();
        assert_eq!((kitty.name.as_str(), kitty.from), ("kitty", None));
        assert_eq!(Asker::read(&proc.0, 41), None);
    }

    #[test]
    fn what_the_agent_started_is_told() {
        let proc = proc(&[
            (10, 1, "skyarchd", Some("/usr/bin/skyarchd (deleted)")),
            (11, 10, "claude", Some("/usr/bin/claude")),
            (12, 11, "bash", Some("/usr/bin/bash")),
        ]);
        let asker = Asker::read(&proc.0, 12).unwrap();
        assert!(asker.agent);
        assert_eq!(asker.from, known("claude"));
        assert!(Asker::read(&proc.0, 10).unwrap().agent);
    }

    #[test]
    fn what_the_agent_started_is_told_when_its_parent_is_gone() {
        // As `setsid -f` leaves it.
        let proc = proc(&[
            (9, 1, "systemd", Some("/usr/lib/systemd/systemd")),
            (12, 9, "pkexec", None),
        ]);
        assert!(!Asker::read(&proc.0, 12).unwrap().agent);
        let group = |unit: &str| {
            let group = format!("0::/user.slice/user@1000.service/app.slice/{unit}\n");
            fs::write(proc.0.join("12/cgroup"), group).unwrap();
            Asker::read(&proc.0, 12).unwrap()
        };
        assert!(group("skyarchd.service").agent);
        assert!(group("skyarchd.service/tools").agent);
        assert!(!group("not-skyarchd.service").agent);
        assert_eq!(group("skyarchd.service").from, None);
    }

    #[test]
    fn a_parent_that_hides_its_file_is_named_too() {
        let proc = proc(&[
            (20, 1, "Hyprland", Some("/usr/bin/Hyprland")),
            (30, 20, "kitty", Some("/usr/bin/kitty")),
            (40, 30, "systemd", None),
            (41, 40, "pacman", Some("/usr/bin/pacman")),
            (50, 30, "x", Some("/home/sky/Hyprland")),
            (51, 50, "pacman", Some("/usr/bin/pacman")),
        ]);
        assert_eq!(
            Asker::read(&proc.0, 41).unwrap().from,
            Some(Starter {
                name: "systemd".into(),
                known: false
            })
        );
        // Named as one of the session's, but not from the system's files.
        assert_eq!(Asker::read(&proc.0, 51).unwrap().from, known("Hyprland"));
    }

    #[test]
    fn a_file_name_cant_hide_what_it_says() {
        let proc = proc(&[(5, 1, "x", Some("/tmp/a\u{202e}b\nc"))]);
        let asker = Asker::read(&proc.0, 5).unwrap();
        assert_eq!(asker.name, "a⟨U+202E⟩b⟨U+000A⟩c");
    }

    #[test]
    fn this_process_is_found() {
        let me = Asker::of(std::process::id()).unwrap();
        assert!(me.path.is_some() && !me.name.is_empty());
    }
}
