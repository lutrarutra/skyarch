//! The processes that run, as `/proc` tells them: what a terminal's shells started, and whose child a
//! window's program is.

use std::path::Path;

/// The shells, by their program's name.
pub const SHELLS: [&str; 6] = ["sh", "bash", "zsh", "fish", "dash", "nu"];

/// Whether a command, in words, is a shell that takes commands from the terminal.
pub fn is_bare_shell(words: &[&str]) -> bool {
    words.split_first().is_some_and(|(name, arguments)| {
        SHELLS.contains(&name.trim_start_matches('-'))
            && arguments.iter().all(|a| a.starts_with('-') && *a != "-c")
    })
}

/// A process that runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: u64,
    pub parent: u64,
    pub name: String,
    /// It is a shell that takes commands, not one that runs a script.
    pub shell: bool,
}

impl Process {
    fn read(process: &Path) -> Option<Process> {
        let stat = std::fs::read(process.join("stat")).ok()?;
        let mut read = Process::parse(&String::from_utf8_lossy(&stat))?;
        if SHELLS.contains(&read.name.as_str()) {
            let line = std::fs::read(process.join("cmdline")).unwrap_or_default();
            let line = String::from_utf8_lossy(&line);
            let mut words: Vec<&str> = line.trim_end_matches('\0').split('\0').collect();
            words[0] = words[0].rsplit('/').next().unwrap_or_default();
            read.shell = is_bare_shell(&words);
        }
        Some(read)
    }

    /// From `/proc/<pid>/stat`; `None` for one that has ended and is only still listed.
    fn parse(stat: &str) -> Option<Process> {
        // The name may have spaces and brackets in it.
        let (start, rest) = stat.rsplit_once(')')?;
        let (pid, name) = start.split_once('(')?;
        let mut rest = rest.split_whitespace();
        let state = rest.next()?;
        let shown = name.chars().filter(|c| !c.is_control()).collect();
        (!matches!(state, "Z" | "X")).then_some(Process {
            pid: pid.trim().parse().ok()?,
            parent: rest.next()?.parse().ok()?,
            name: shown,
            shell: false,
        })
    }
}

/// All that run now, as far as they can be read.
pub fn all() -> Vec<Process> {
    let entries = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    entries
        .filter(|e| e.file_name().as_encoded_bytes()[0].is_ascii_digit())
        .filter_map(|e| Process::read(&e.path()))
        .collect()
}

/// When the process `pid` started, in the kernel's ticks: with its number, which another process may have later,
/// that tells which one it is.
pub fn started(pid: u64) -> Option<u64> {
    let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    let stat = String::from_utf8_lossy(&stat);
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(19)?.parse().ok()
}

/// Whether the process `pid` belongs to a terminal, also while another program has that to itself.
pub fn has_terminal(pid: u64) -> bool {
    let stat = std::fs::read(format!("/proc/{pid}/stat")).unwrap_or_default();
    terminal_in(&String::from_utf8_lossy(&stat))
}

fn terminal_in(stat: &str) -> bool {
    let terminal = stat.rsplit_once(')').and_then(|(_, rest)| {
        let number = rest.split_whitespace().nth(4)?;
        number.parse::<i64>().ok()
    });
    terminal.is_some_and(|number| number != 0)
}

/// The nearest program that started the process `pid`, or started one that did, for which `is` says yes.
pub fn nearest(pid: u64, is: impl Fn(&Process) -> bool) -> Option<Process> {
    /// More are never between two programs.
    const DEEPEST: usize = 64;
    let read = |pid: u64| Process::read(&Path::new("/proc").join(pid.to_string()));
    std::iter::successors(read(pid), |process| read(process.parent))
        .take(DEEPEST)
        .skip(1)
        .find(is)
}

/// Whether `ancestor` started the process `pid`, or one that did, as far as the processes between them
/// still run: one that was let go of belongs to nobody.
pub fn descends(pid: i64, ancestor: i64) -> bool {
    descends_by(pid, ancestor, |pid| {
        let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
        let read = Process::parse(&String::from_utf8_lossy(&stat))?;
        i64::try_from(read.parent).ok()
    })
}

fn descends_by(pid: i64, ancestor: i64, parent: impl Fn(i64) -> Option<i64>) -> bool {
    /// More are never between two programs; a process ID used again could make a ring.
    const DEEPEST: usize = 64;
    // The first process started everything.
    ancestor > 1
        && std::iter::successors(parent(pid), |pid| parent(*pid))
            .take(DEEPEST)
            .take_while(|pid| *pid > 1)
            .any(|pid| pid == ancestor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_is_read_whatever_the_name() {
        assert!(terminal_in("7 (a) b) S 1 7 7 34816 7 4194304"));
        assert!(!terminal_in("7 (claude) S 1 7 7 0 -1 4194304"));
        assert!(!terminal_in(""));
    }

    #[test]
    fn processes_are_read_whatever_their_name() {
        let of = |stat: &str| Process::parse(stat).map(|p| (p.pid, p.parent, p.name));
        assert_eq!(
            of("812 (tmux: (a) b) S 1 812 812 0 -1"),
            Some((812, 1, "tmux: (a) b".into()))
        );
        assert_eq!(of("9 (vim) Z 1 9 9 0 -1"), None);
        assert_eq!(of("nonsense"), None);
        let own = u64::from(std::process::id());
        assert!(all().iter().any(|p| p.pid == own));
    }

    #[test]
    fn a_program_is_known_by_who_started_it() {
        // A file manager (10), what it opened (12, through 11), and one that let go of its own (13).
        let parent = |pid| match pid {
            10 | 13 => Some(1),
            11 => Some(10),
            12 => Some(11),
            1 => Some(0),
            _ => None,
        };
        let from = |pid, ancestor| descends_by(pid, ancestor, parent);
        assert!(from(11, 10) && from(12, 10));
        assert!(!from(13, 10) && !from(10, 10) && !from(10, 12) && !from(99, 10));
        // Everything comes from the first one.
        assert!(!from(12, 1));
        // A ring ends.
        assert!(!descends_by(20, 10, |pid| Some(if pid == 20 {
            21
        } else {
            20
        })));
        let own = i64::from(std::process::id());
        let started_by = i64::from(std::os::unix::process::parent_id());
        assert!(started_by <= 1 || descends(own, started_by));
    }
}
