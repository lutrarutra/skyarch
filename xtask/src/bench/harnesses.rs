//! The harnesses in the VM (Claude Code, Codex, Pi) as a run finds them: which are signed in, when
//! that was last renewed, and what runs of them that skyarchd didn't start.
//!
//! A renewed sign-in replaces the one before, which works no more. Reverting the VM over a renewal
//! brings the used-up one back and signs the person out. skyarchd is told to leave alone what the run
//! doesn't use, but a terminal, a timer or an autostart entry may start a harness all the same, or the
//! Claude Code or Codex that the person installed for their own work ([`THEIRS`]), whose sign-in is
//! another one and would be lost the same way. So a run
//! doesn't begin while one runs ([`strangers`]), and whether the sign-ins are the same is looked at
//! after each task ([`sign_ins`]). The files are never opened, moved or written, only their times are
//! read, and nobody's process is ended.

use std::collections::BTreeMap;
use std::process::Stdio;

use serde_json::Value;

use super::BUS;
use crate::{Result, ssh_command, vm_host};

/// A harness, as `skyarch_models::agents::AGENTS` has it (a test compares them).
#[derive(Debug, PartialEq, Eq)]
pub struct Harness {
    pub id: &'static str,
    pub name: &'static str,
    /// The program it runs as.
    pub program: &'static str,
    /// The file it keeps its sign-in in, under the home folder.
    pub sign_in: &'static str,
    /// The variable that has it keep that somewhere else, and the folder it stands for, under the home
    /// folder too, when it isn't set.
    pub elsewhere: (&'static str, &'static str),
}

/// skyarch's own copies.
pub const HARNESSES: &[Harness] = &[
    Harness {
        id: "claude-code",
        name: "Claude Code",
        program: "claude",
        sign_in: ".local/share/skyarch/claude-code/config/.credentials.json",
        elsewhere: ("XDG_DATA_HOME", ".local/share"),
    },
    Harness {
        id: "codex",
        name: "Codex",
        program: "codex",
        sign_in: ".local/share/skyarch/codex/config/auth.json",
        elsewhere: ("XDG_DATA_HOME", ".local/share"),
    },
    Harness {
        id: "pi",
        name: "Pi",
        program: "pi",
        sign_in: ".local/share/skyarch/pi/agent/auth.json",
        elsewhere: ("XDG_DATA_HOME", ".local/share"),
    },
];

/// Those that the person may have installed themselves, with a sign-in of their own: skyarch never
/// starts them, and a run must not cost the person that sign-in either.
pub const THEIRS: &[Harness] = &[
    Harness {
        id: "their-claude-code",
        name: "the Claude Code you installed yourself",
        program: "claude",
        sign_in: ".claude/.credentials.json",
        elsewhere: ("CLAUDE_CONFIG_DIR", ".claude"),
    },
    Harness {
        id: "their-codex",
        name: "the Codex you installed yourself",
        program: "codex",
        sign_in: ".codex/auth.json",
        elsewhere: ("CODEX_HOME", ".codex"),
    },
];

/// All whose sign-in is watched.
fn watched() -> impl Iterator<Item = &'static Harness> {
    HARNESSES.iter().chain(THEIRS)
}

/// The harnesses that can't answer in a run, by ID and name, as it can't be seen when their sign-in is
/// renewed: they are turned off in every run. OpenCode keeps it in the database that also has its
/// sessions, which each conversation writes to. Antigravity doesn't document where it keeps it; and the
/// free account it was tried with has a weekly limit that one run would use up. skyarch runs a copy of
/// its own of each.
pub const UNWATCHED: &[(&str, &str)] = &[("opencode", "OpenCode"), ("antigravity", "Antigravity")];

/// The name of the harness that `id` is of, if it is one of those that can't answer in a run.
pub fn unwatched(id: &str) -> Option<&'static str> {
    UNWATCHED.iter().find(|(h, _)| *h == id).map(|(_, n)| *n)
}

/// The harness with this ID.
pub fn harness(id: &str) -> Option<&'static Harness> {
    HARNESSES.iter().find(|h| h.id == id)
}

/// The name for people of the harness `id`.
pub fn name(id: &str) -> &str {
    watched().find(|h| h.id == id).map_or(id, |h| h.name)
}

/// When each harness's sign-in in the VM was last written, in seconds since 1970; one without a file is
/// missing.
pub type SignIns = BTreeMap<String, i64>;

/// Runs a script in the VM and gives what it prints. A VM that doesn't answer any more is an error after
/// half a minute.
pub fn in_vm(script: &str) -> Result<String> {
    let out = ssh_command(&vm_host())
        .args([
            "-o",
            "ConnectTimeout=5",
            "-o",
            "ServerAliveInterval=5",
            "-o",
            "ServerAliveCountMax=6",
        ])
        .arg(script)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("could not start ssh: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).replace('\r', ""))
    } else if out.status.code() == Some(255) {
        Err("the VM doesn't answer".into())
    } else {
        Err(format!("a command in the VM failed: {}", out.status))
    }
}

/// The sign-ins in the VM as they are now, by a `shell` there.
pub fn sign_ins(shell: impl FnOnce(&str) -> Result<String>) -> Result<SignIns> {
    let looks: Vec<String> = watched()
        .map(|h| format!("stat -c '{} %Y' ~/{} 2>/dev/null", h.id, h.sign_in))
        .collect();
    // The last line says that it ran to its end: what is missing then isn't there.
    let printed = shell(&format!("{}; echo looked", looks.join("; ")))?;
    if printed.lines().last().map(str::trim) != Some("looked") {
        return Err("the VM didn't say when the sign-ins were made".into());
    }
    let line = |line: &str| {
        let (harness, at) = line.trim().split_once(' ')?;
        Some((harness.to_owned(), at.parse().ok()?))
    };
    Ok(printed.lines().filter_map(line).collect())
}

/// The harnesses that aren't the same in `now` as they were `before`: renewed, signed out of or signed
/// in to since.
pub fn changed(before: &SignIns, now: &SignIns) -> Vec<&'static str> {
    watched()
        .map(|h| h.id)
        .filter(|id| before.get(*id) != now.get(*id))
        .collect()
}

/// The harnesses that a variable in the VM's session has keep their sign-in somewhere else, by a `shell`
/// there: the time of the file here says nothing then.
pub fn elsewhere(shell: impl FnOnce(&str) -> Result<String>) -> Result<Vec<&'static str>> {
    // One set to what it stands for anyway changes nothing.
    let usual: Vec<String> = watched()
        .map(|h| format!("-e \"{}=$HOME/{}\"", h.elsewhere.0, h.elsewhere.1))
        .collect();
    // Only the names are printed.
    let names = shell(&format!(
        "{{ env; systemctl --user show-environment; }} 2>/dev/null | grep -vxF {} \
         | sed -n 's/^\\([A-Z_]*\\)=..*/\\1/p'",
        usual.join(" ")
    ))?;
    let set = |h: &&Harness| names.lines().any(|n| n.trim() == h.elsewhere.0);
    Ok(watched().filter(set).map(|h| h.id).collect())
}

/// What the daemon in the VM says of each agent, by its ID.
pub fn listed(shell: impl FnOnce(&str) -> Result<String>) -> Result<BTreeMap<String, Value>> {
    // At its start it lists skyarch's own first, and the others once they have all answered.
    let script = format!(
        r#"{BUS}
for _ in $(seq 60); do
  agents=$(busctl --user --json=short get-property ai.skyarch.Agent1 /ai/skyarch/Agents1 ai.skyarch.Agents1 Agents) || exit 1
  case "$agents" in *'\"id\":\"claude-code\"'*) break ;; esac
  sleep 1
done
printf '%s\n' "$agents""#
    );
    let printed = shell(&script).map_err(|e| {
        format!("the daemon in the VM doesn't tell its agents ({e}): is it running?")
    })?;
    read_listed(&printed)
        .ok_or_else(|| "the daemon in the VM hasn't asked its agents after a minute".to_owned())
}

fn read_listed(printed: &str) -> Option<BTreeMap<String, Value>> {
    let shown: Value = serde_json::from_str(printed.trim()).ok()?;
    let agents: Vec<Value> = serde_json::from_str(shown["data"].as_str()?).ok()?;
    let agents: BTreeMap<String, Value> = agents
        .into_iter()
        .filter_map(|agent| Some((agent["id"].as_str()?.to_owned(), agent)))
        .collect();
    agents.contains_key(HARNESSES[0].id).then_some(agents)
}

/// Whether someone is signed in to a harness.
#[derive(Debug, PartialEq, Eq)]
pub enum SignedIn {
    No,
    /// With a key, or an account paid by use: nothing of it is renewed.
    PaidByUse,
    /// With one that is renewed. The time of its file tells when it last was.
    Yes,
    /// The same, but it isn't in the file: when it is renewed can't be seen.
    Unseen,
    /// The daemon can't tell, as the person turned the harness off, and there is no file.
    TurnedOff,
    /// It can't be told, for this reason.
    Unknown(String),
}

/// Whether someone is signed in to a harness: by the daemon's `entry` for it, the `account` whose limits
/// it has just read (null when that failed, or doesn't speak for all it is signed in to), and whether
/// there is a `file`.
pub fn signed_in(entry: &Value, account: &Value, file: bool) -> SignedIn {
    let yes = if file {
        SignedIn::Yes
    } else {
        SignedIn::Unseen
    };
    // The account was read just now; the entry may be from the daemon's start.
    match account["billing"].as_str() {
        Some("pay-per-use") => return SignedIn::PaidByUse,
        Some("subscription") => return yes,
        Some("signed-out") => return SignedIn::No,
        _ => {}
    }
    match entry["signed_in"].as_bool() {
        Some(true) => yes,
        Some(false) => SignedIn::No,
        // What is there may be used, by something else than the daemon.
        None if file => SignedIn::Yes,
        None if entry["installed"] != true => SignedIn::No,
        None if entry["off"] == true => SignedIn::TurnedOff,
        None => SignedIn::Unknown(
            entry["error"]
                .as_str()
                .unwrap_or("the daemon doesn't say")
                .to_owned(),
        ),
    }
}

/// A harness process in the VM that skyarchd didn't start.
#[derive(Debug, PartialEq, Eq)]
pub struct Stranger {
    /// The harness's ID and name.
    pub harness: (&'static str, &'static str),
    pub pid: u32,
    /// Its terminal; None: it has none.
    pub terminal: Option<String>,
}

impl std::fmt::Display for Stranger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (process {}", self.harness.1, self.pid)?;
        match &self.terminal {
            Some(terminal) => write!(f, " in the terminal {terminal})"),
            None => write!(f, ", without a terminal)"),
        }
    }
}

/// The harness processes in the VM that skyarchd didn't start, by a `shell` there.
pub fn strangers(shell: impl FnOnce(&str) -> Result<String>) -> Result<Vec<Stranger>> {
    // Two lists, as both a command's name and its words may have spaces.
    let printed = shell(
        "ps -e -ww -o pid=,ppid=,tty=,comm= && echo == && ps -e -ww -o pid=,args= && echo looked",
    )?;
    let whole = printed.trim_end().ends_with("looked");
    let Some((names, words)) = printed.split_once("\n==\n").filter(|_| whole) else {
        return Err("the VM didn't list its processes".into());
    };
    Ok(read_strangers(names, words))
}

struct Process<'a> {
    parent: u32,
    terminal: &'a str,
    name: &'a str,
    words: &'a str,
}

impl Process<'_> {
    /// The harness it is: skyarch's own copies by where they are, those of the person's by their name, or
    /// by the program that runs or that an interpreter runs.
    fn harness(&self) -> Option<(&'static str, &'static str)> {
        let file = |word: &str| word.rsplit('/').next().unwrap_or_default().to_owned();
        let mut words = self.words.split_whitespace();
        let started = words.next().unwrap_or_default();
        let program = file(started);
        // A stand-in for one is a script.
        let run = ["node", "bun", "deno", "sh", "python3"]
            .contains(&program.as_str())
            .then(|| words.find(|w| !w.starts_with('-')))
            .flatten();
        // Which `Places::program` of skyarch_models says.
        let own = |id: &str| {
            let place = format!("/skyarch/{id}/program/");
            started.contains(&place) || run.is_some_and(|script| script.contains(&place))
        };
        if let Some(unwatched) = UNWATCHED.iter().find(|(id, _)| own(id)) {
            return Some(*unwatched);
        }
        let run = run.map(file);
        let theirs = |h: &&Harness| {
            h.program == self.name || h.program == program || run.as_deref() == Some(h.program)
        };
        let ours = HARNESSES.iter().find(|h| own(h.id));
        ours.or_else(|| THEIRS.iter().find(theirs))
            .map(|h| (h.id, h.name))
    }
}

fn read_strangers(names: &str, words: &str) -> Vec<Stranger> {
    // The number at the start of a line, and the rest.
    let number = |line: &str| -> Option<(u32, usize)> {
        let start = line.len() - line.trim_start().len();
        let digits = line[start..].find(' ').map_or(line.len(), |n| start + n);
        Some((line[start..digits].parse().ok()?, digits))
    };
    let words: BTreeMap<u32, &str> = words
        .lines()
        .filter_map(|line| number(line).map(|(pid, end)| (pid, line[end..].trim())))
        .collect();
    let processes: BTreeMap<u32, Process<'_>> = names
        .lines()
        .filter_map(|line| {
            let (pid, end) = number(line)?;
            let line = &line[end..];
            let (parent, end) = number(line)?;
            let (terminal, name) = line[end..].trim().split_once(' ')?;
            let process = Process {
                parent,
                terminal,
                name: name.trim(),
                words: words.get(&pid).copied().unwrap_or_default(),
            };
            Some((pid, process))
        })
        .collect();
    let mut strangers = Vec::new();
    for (pid, process) in &processes {
        let Some(harness) = process.harness() else {
            continue;
        };
        match processes.get(&process.parent) {
            Some(parent) if parent.name == "skyarchd" => {}
            // Part of one that is looked at itself: Codex's launcher starts the Codex proper.
            Some(parent) if parent.harness() == Some(harness) => {}
            _ => strangers.push(Stranger {
                harness,
                pid: *pid,
                terminal: Some(process.terminal.to_owned()).filter(|t| t != "?"),
            }),
        }
    }
    strangers
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command};

    /// A home folder with stand-ins for the harnesses. Running `claude` there renews its sign-in as the
    /// real one might: it writes the time to the file.
    pub struct Home(pub PathBuf);

    impl Home {
        pub fn new(name: &str) -> Home {
            let dir =
                std::env::temp_dir().join(format!("xtask-home-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            for harness in watched() {
                let file = dir.join(harness.sign_in);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
            }
            fs::create_dir_all(dir.join("bin")).unwrap();
            Home(dir)
        }

        /// Puts a program there. Written by another process: one that is open for writing here can't
        /// be run while a test beside this one starts something.
        pub fn program(&self, name: &str, script: &str) -> PathBuf {
            let path = self.0.join("bin").join(name);
            let mut write = Command::new("sh");
            write.args([
                "-c",
                "printf '#!/bin/sh\n%s\n' \"$1\" > \"$2\"",
                "sh",
                script,
            ]);
            assert!(write.arg(&path).status().unwrap().success());
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            path
        }

        /// The shell of a VM whose home this is.
        pub fn shell(&self) -> impl Fn(&str) -> Result<String> + '_ {
            |script| {
                let out = Command::new("sh")
                    .args(["-c", script])
                    .env("HOME", &self.0)
                    .output()
                    .map_err(|e| e.to_string())?;
                Ok(String::from_utf8_lossy(&out.stdout).into_owned())
            }
        }

        /// Signs in to skyarch's Claude Code, at the time `at`.
        pub fn sign_in(&self, at: &str) {
            self.sign_in_to(&HARNESSES[0], at);
        }

        fn sign_in_to(&self, harness: &Harness, at: &str) {
            let file = self.0.join(harness.sign_in);
            let touched = Command::new("touch").args(["-d", at]).arg(&file).status();
            assert!(touched.unwrap().success());
        }

        /// Has the stand-in for Claude Code run once.
        pub fn run_claude(&self) {
            let renews = format!("date > ~/{}", HARNESSES[0].sign_in);
            let claude = self.program("claude", &renews);
            let ran = Command::new(claude).env("HOME", &self.0).status();
            assert!(ran.unwrap().success());
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn every_harness_skyarch_knows_is_known_here() {
        let known = skyarch_models::agents::AGENTS;
        let mut known: Vec<_> = known.iter().filter(|a| a.is_harness()).collect();
        known.retain(|a| {
            let here = HARNESSES.iter().find(|h| h.id == a.id);
            let same = here.is_some_and(|h| (h.name, h.program) == (a.name, a.program));
            !same && unwatched(a.id) != Some(a.name)
        });
        assert!(
            known.is_empty(),
            "HARNESSES in xtask/src/bench/harnesses.rs must have {known:?} of skyarch_models, with the \
             file its sign-in is in, or UNWATCHED if that file doesn't tell when it is renewed: one that \
             is missing would neither be turned off in a benchmark nor its sign-in be watched"
        );
        assert!(HARNESSES.iter().all(|h| unwatched(h.id).is_none()));
    }

    /// Where skyarch's own copies and Pi's sign-in are is said here again: the paths are the VM's.
    #[test]
    fn skyarchs_own_copies_are_where_they_are_looked_for() {
        use skyarch_models::{antigravity, claude_code, codex, opencode, pi};
        let data = Path::new("/home/u/.local/share/skyarch");
        let its = claude_code::Places::under(data.join("claude-code"));
        assert!(its.program().starts_with(data.join("claude-code/program")));
        let its = codex::Places::under(data.join("codex"));
        assert!(its.program().starts_with(data.join("codex/program")));
        let its = pi::Places::under(data.join("pi"));
        assert!(its.program().starts_with(data.join("pi/program")));
        let theirs = opencode::Places::under(data.join("opencode"));
        assert!(theirs.program().starts_with(data.join("opencode/program")));
        let googles = antigravity::Places::under(data.join("antigravity"));
        assert!(
            googles
                .program()
                .starts_with(data.join("antigravity/program"))
        );
        for (id, name) in [
            ("pi", "pi"),
            ("opencode", "opencode"),
            ("antigravity", "agy"),
        ] {
            let program = data.join(format!("{id}/program/1/{name}"));
            let words = format!("  9 {} auth login", program.display());
            let found = read_strangers(&format!("  9     1 pts/0    {name}"), &words);
            assert_eq!(found[0].harness.0, id);
            // One the person installed has another sign-in.
            let words = format!("  9 /usr/bin/{name}");
            assert!(read_strangers(&format!("  9     1 pts/0    {name}"), &words).is_empty());
        }
    }

    #[test]
    fn a_renewed_sign_in_is_seen() {
        let home = Home::new("renewed");
        let look = || sign_ins(home.shell()).unwrap();
        assert!(look().is_empty());
        home.sign_in("2 hours ago");
        let before = look();
        assert_eq!(before.len(), 1);
        assert_eq!(changed(&before, &look()), Vec::<&str>::new());
        home.run_claude();
        assert_eq!(changed(&before, &look()), ["claude-code"]);
        // Signed out of.
        fs::remove_file(home.0.join(HARNESSES[0].sign_in)).unwrap();
        assert_eq!(changed(&before, &look()), ["claude-code"]);
        // The person's own is watched beside it, and isn't taken for it.
        home.sign_in("2 hours ago");
        home.sign_in_to(&THEIRS[0], "3 hours ago");
        let before = look();
        assert_eq!(before.len(), 2);
        home.sign_in_to(&THEIRS[0], "1 hour ago");
        assert_eq!(changed(&before, &look()), ["their-claude-code"]);
        assert!(name("their-claude-code").contains("installed yourself"));
        // Nothing that was cut off passes for that.
        assert!(sign_ins(|_| Ok("claude-code 5\n".into())).is_err());
        assert!(sign_ins(|_| Ok(String::new())).is_err());
    }

    #[test]
    fn a_sign_in_kept_elsewhere_is_noticed() {
        let with = |names: &str| elsewhere(|_| Ok(names.to_owned())).unwrap();
        assert_eq!(with("HOME\nCODEX_HOME\n"), ["their-codex"]);
        let moved = ["claude-code", "codex", "pi"];
        assert_eq!(with("HOME\nXDG_DATA_HOME\n"), moved);
        assert_eq!(with("HOME\nMY_CODEX_HOME\n"), Vec::<&str>::new());
        // The script itself, with a value that isn't printed, and not asking this session's systemd.
        let home = Home::new("elsewhere");
        let printed = |script: &str| {
            let set = "systemctl() { echo LANG=C; }\nexport CODEX_HOME=/secret";
            let printed = home.shell()(&format!("{set}\n{script}"))?;
            assert!(!printed.contains("secret"));
            Ok(printed)
        };
        assert!(elsewhere(printed).unwrap().contains(&"their-codex"));
        // Set to what it is without being set.
        let pi = |data: &str| {
            let set = format!("systemctl() {{ :; }}\nexport XDG_DATA_HOME={data}");
            let printed = |script: &str| home.shell()(&format!("{set}\n{script}"));
            elsewhere(printed).unwrap().contains(&"pi")
        };
        assert!(!pi("$HOME/.local/share"));
        assert!(!pi(""));
        assert!(pi("$HOME/data"));
    }

    /// Ends a process when the test does, however it does.
    struct Ends(Child);

    impl Drop for Ends {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn a_harness_that_runs_beside_skyarchd_is_found() {
        let home = Home::new("strangers");
        let claude = home.program("claude", "read _");
        let run = |program: &Path, argument: &Path| {
            let mut command = Command::new(program);
            command.arg(argument).stdin(Stdio::piped());
            Ends(command.stdout(Stdio::piped()).spawn().unwrap())
        };
        let alone = run(&claude, Path::new("x"));
        // One started by a program called skyarchd, which says its number.
        let daemon = home.program("skyarchd", "exec 3<&0; \"$1\" <&3 & echo $!; wait");
        let mut daemon = run(&daemon, &claude);
        let mut said = [0; 32];
        let read = std::io::Read::read(daemon.0.stdout.as_mut().unwrap(), &mut said).unwrap();
        let its: u32 = String::from_utf8_lossy(&said[..read])
            .trim()
            .parse()
            .unwrap();
        // Both have become the stand-in by the time they are seen as such.
        let mut found = Vec::new();
        for _ in 0..100 {
            // Others may run here, too.
            found = strangers(home.shell()).unwrap();
            if found.iter().any(|s| s.pid == alone.0.id()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let ours = found.iter().find(|s| s.pid == alone.0.id()).unwrap();
        assert_eq!(ours.harness.0, "their-claude-code");
        assert!(ours.to_string().contains("yourself (process "));
        assert!(!found.iter().any(|s| s.pid == its), "{found:?}");
    }

    #[test]
    fn a_harness_process_is_known_by_what_it_is() {
        let names = "    1     0 ?        systemd\n  700     1 ?        skyarchd\n\
            \x20 701   700 ?        node\n  702   701 ?        codex\n  800     1 pts/0    zsh\n\
            \x20 801   800 pts/0    claude\n  802   801 pts/0    codex\n  803   800 pts/0    vim\n\
            \x20 804   800 pts/0    node\n  805   804 pts/0    codex\n  806   800 pts/0    tmux: server\n\
            \x20 807     1 ?        2.1.300\n  808     1 pts/1    claude\n  809     1 ?        python3";
        let words = "    1 /sbin/init\n  700 /usr/bin/skyarchd\n\
            \x20 701 node /home/u/.npm-global/bin/codex app-server\n  702 /x/codex app-server\n\
            \x20 800 -zsh\n  801 claude --resume\n  802 codex mcp\n  803 vim claude\n\
            \x20 804 node --no-warnings /usr/bin/codex\n  805 /x/codex\n  806 tmux new claude\n\
            \x20 807 /home/u/.local/bin/claude -p\n\
            \x20 808 /home/u/.local/share/skyarch/claude-code/program/1/claude auth login\n\
            \x20 809 python3 /home/u/.local/share/skyarch/codex/program/1/bin/codex app-server";
        let found: Vec<(u32, &str)> = read_strangers(names, words)
            .iter()
            .map(|s| (s.pid, s.harness.0))
            .collect();
        assert_eq!(
            found,
            [
                (801, "their-claude-code"),
                (802, "their-codex"),
                (804, "their-codex"),
                (807, "their-claude-code"),
                (808, "claude-code"),
                (809, "codex")
            ]
        );
        let shown = read_strangers(names, words)[0].to_string();
        let whose = "the Claude Code you installed yourself";
        assert_eq!(
            shown,
            format!("{whose} (process 801 in the terminal pts/0)")
        );
        assert!(strangers(|_| Ok("cut off".into())).is_err());
    }

    #[test]
    fn who_is_signed_in_is_asked_of_the_daemon() {
        let entry = |signed_in: Value| json!({ "installed": true, "signed_in": signed_in });
        let bill = |billing: &str| json!({ "billing": billing });
        let (yes, no, unsaid) = (json!(true), json!(false), Value::Null);
        // Not in its file: the keyring, or a folder of the person's choice.
        assert_eq!(
            signed_in(&entry(yes.clone()), &unsaid, false),
            SignedIn::Unseen
        );
        assert_eq!(signed_in(&entry(yes.clone()), &unsaid, true), SignedIn::Yes);
        assert_eq!(signed_in(&entry(no.clone()), &unsaid, false), SignedIn::No);
        // What was read just now goes before what the daemon found at its start.
        let now = |billing, said: &Value| signed_in(&entry(said.clone()), &bill(billing), false);
        assert_eq!(now("subscription", &no), SignedIn::Unseen);
        assert_eq!(now("signed-out", &yes), SignedIn::No);
        assert_eq!(now("pay-per-use", &yes), SignedIn::PaidByUse);
        // The daemon didn't ask: it is turned off, or not installed where the daemon looks.
        let off = json!({ "installed": true, "off": true, "error": "turned off" });
        assert_eq!(signed_in(&off, &unsaid, true), SignedIn::Yes);
        assert_eq!(signed_in(&off, &unsaid, false), SignedIn::TurnedOff);
        let missing = json!({ "installed": false });
        assert_eq!(signed_in(&missing, &unsaid, true), SignedIn::Yes);
        assert_eq!(signed_in(&missing, &unsaid, false), SignedIn::No);
        let failed = json!({ "installed": true, "error": "it didn't answer" });
        let why = SignedIn::Unknown("it didn't answer".into());
        assert_eq!(signed_in(&failed, &unsaid, false), why);
    }

    #[test]
    fn the_daemons_agents_are_read_once_it_has_asked_them() {
        let shown = |agents: Value| json!({ "type": "s", "data": agents.to_string() }).to_string();
        let all = shown(json!([{ "id": "skyarch" }, { "id": "claude-code", "signed_in": true }]));
        let listed = read_listed(&all).unwrap();
        assert_eq!(listed["claude-code"]["signed_in"], true);
        assert!(read_listed(&shown(json!([{ "id": "skyarch" }]))).is_none());
        assert!(read_listed("").is_none());
    }
}
