//! What would be broken off or lost when the session ends, as far as it can be known.
//!
//! logind knows the programs that keep the computer from being turned off, and who else is signed in. The
//! daemon says which agents work. What runs in terminals, and an update by pacman or Flatpak's own program,
//! which tell nobody, is read from `/proc`: a terminal of skyarch's closes without asking. A browser that is
//! ended as a whole ([`super::ending`]) keeps its tabs, but doesn't ask about a page that something was typed on.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;

use skyarch_system::logind::{Block, Manager, SignedIn};

use super::act::Act;
use crate::watch::Agent;

/// Lines of one kind that are named, before the rest is counted.
const NAMED: usize = 3;
/// The programs that keep the computer on that are named: what they do may be worth knowing of each.
const MOST: usize = 6;
/// The longest that is said of one, in characters.
const LONGEST: usize = 90;
/// Terminals whose foreground is one of these wait for a command.
const SHELLS: [&str; 10] = [
    "bash", "zsh", "fish", "sh", "dash", "ksh", "tcsh", "nu", "elvish", "xonsh",
];
/// These only show something.
const PAGERS: [&str; 3] = ["less", "more", "man"];
/// What runs in these goes on without the terminal's window.
const STAY: [&str; 2] = ["tmux: client", "screen"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The computer may not start again.
    Danger,
    Agent,
    Work,
    Terminal,
    Person,
    Page,
}

impl Kind {
    pub fn icon(self) -> &'static str {
        match self {
            Kind::Danger => "lucide-triangle-alert-symbolic",
            Kind::Agent => "lucide-bot-symbolic",
            Kind::Work => "lucide-package-symbolic",
            Kind::Terminal => "lucide-terminal-symbolic",
            Kind::Person => "lucide-user-symbolic",
            Kind::Page => "lucide-globe-symbolic",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loss {
    pub kind: Kind,
    pub words: String,
}

/// All of it at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Losses {
    pub all: Vec<Loss>,
    /// logind says no unless it is told to go past those who block it.
    pub blocked: bool,
}

impl Losses {
    /// Whether something here wasn't in `shown`. Fewer are no news.
    pub fn beyond(&self, shown: &Losses) -> bool {
        self.all.iter().any(|loss| !shown.all.contains(loss))
    }

    fn add(&mut self, kind: Kind, words: String) {
        let words = clipped(&words);
        let loss = Loss { kind, words };
        if !self.all.contains(&loss) {
            self.all.push(loss);
        }
    }

    /// Each by itself, but of many only the first.
    fn add_some(&mut self, kind: Kind, each: Vec<String>, more: impl Fn(usize) -> String) {
        let rest = each.len().saturating_sub(NAMED);
        // "And one more" takes the line that it would have.
        let named = if rest == 1 { NAMED + 1 } else { NAMED };
        for words in each.into_iter().take(named) {
            self.add(kind, words);
        }
        if rest > 1 {
            self.add(kind, more(rest));
        }
    }
}

/// On one line, and not longer than fits.
fn clipped(words: &str) -> String {
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    if words.chars().count() <= LONGEST {
        return words;
    }
    let kept: String = words.chars().take(LONGEST - 1).collect();
    kept.trim_end().to_owned() + "…"
}

/// What the agents work on, in the person's words.
pub fn at_work(agent: &Agent) -> Vec<String> {
    let runs = |state: &str| matches!(state, "waiting" | "thinking" | "acting" | "asking");
    let works = agent.works.values().filter(|work| runs(&work.state));
    let mut goals: Vec<String> = works.map(|work| work.goal.trim().to_owned()).collect();
    if goals.is_empty() && agent.is_at_work() {
        goals.push(agent.goal.trim().to_owned());
    }
    goals
}

/// What `act` breaks off. `goals` are what the agents work on, `browsers` those that don't ask. Waits for logind.
pub fn find(logind: &Manager, act: Act, goals: &[String], browsers: &[String]) -> Losses {
    let me = user();
    let processes = Processes::read(Path::new("/proc"));
    let changes = processes.changes(Path::new("/var/lib/pacman/db.lck"));
    let running = processes.in_terminals(me, act == Act::LogOut);
    let blocks = logind.blocks().map_err(|e| e.to_string());
    let people = logind.signed_in().map_err(|e| e.to_string());
    put(act, me, goals, browsers, &changes, &running, blocks, people)
}

/// The program that runs in a terminal of the process `pid` or of one it started: closing its window would break it off.
pub fn runs_in(pid: i64) -> Option<String> {
    let processes = Processes::read(Path::new("/proc"));
    let of = i32::try_from(pid).ok()?;
    let mut running = processes.in_front(|leader| processes.is_of(leader, of));
    running.retain(|(_, name)| !STAY.contains(&name.as_str()));
    running.into_iter().next().map(|(_, name)| name)
}

/// Whether the process `pid` belongs to the application whose window is of the process `of`. What speaks for a
/// Flatpak isn't in its sandbox, but beside it in the same scope.
pub fn is_part_of(pid: i64, of: i64) -> bool {
    let (Ok(pid), Ok(of)) = (i32::try_from(pid), i32::try_from(of)) else {
        return false;
    };
    let scope = |pid: i32| {
        let scope = fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
        scope.contains("/app-flatpak-").then_some(scope)
    };
    Processes::read(Path::new("/proc")).is_of(pid, of)
        || scope(pid).is_some_and(|scope_of| scope(of) == Some(scope_of))
}

/// Whose session this is.
fn user() -> u32 {
    use std::os::unix::fs::MetadataExt;

    fs::metadata("/proc/self").map_or(u32::MAX, |me| me.uid())
}

#[allow(clippy::too_many_arguments, reason = "each is one source")]
fn put(
    act: Act,
    me: u32,
    goals: &[String],
    browsers: &[String],
    changes: &[&str],
    running: &[String],
    blocks: Result<Vec<Block>, String>,
    people: Result<Vec<SignedIn>, String>,
) -> Losses {
    let mut losses = Losses::default();
    let whole = act != Act::LogOut;
    for program in changes {
        let words = match *program {
            "pacman" => "pacman changes the system: broken off, the computer may not start again",
            _ => "Flatpak installs, updates or removes something",
        };
        let danger = *program == "pacman";
        let kind = if danger { Kind::Danger } else { Kind::Work };
        losses.add(kind, words.into());
    }
    match blocks {
        Ok(blocks) => {
            // Those of the system, and of other people, go on after a log out.
            let blocks: Vec<&Block> = (blocks.iter())
                .filter(|block| whole || block.user == me)
                .collect();
            losses.blocked = whole && !blocks.is_empty();
            for block in blocks.iter().take(MOST) {
                let words = match block.why.trim() {
                    "" => format!("{} is at work", block.who),
                    why => format!("{}: {why}", block.who),
                };
                // skyarch's own changes to the system are root's (skyarch-pkgd).
                let system = block.user == 0 && block.who == "skyarch";
                let kind = if system { Kind::Danger } else { Kind::Work };
                losses.add(kind, words);
            }
            if let Some(more) = blocks.len().checked_sub(MOST).filter(|more| *more > 0) {
                losses.add(Kind::Work, format!("{more} more keep the computer on"));
            }
        }
        Err(why) => losses.add(Kind::Work, format!("What else runs isn't known: {why}")),
    }
    let goals = goals.iter().map(|goal| match goal.is_empty() {
        true => "An agent works".to_owned(),
        false => format!("An agent works: {goal}"),
    });
    losses.add_some(Kind::Agent, goals.collect(), |n| {
        format!("{n} more agents work")
    });
    if !running.is_empty() {
        let mut names: Vec<String> = Vec::new();
        for name in running {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
        losses.add(Kind::Terminal, format!("In a terminal: {}", listed(&names)));
    }
    if whole {
        let mut others: BTreeMap<&str, ()> = BTreeMap::new();
        let mut from_afar = false;
        let people = people.unwrap_or_default();
        for one in &people {
            match one.user == me {
                true => from_afar |= one.from_afar,
                false => drop(others.insert(&one.name, ())),
            }
        }
        let others = others
            .into_keys()
            .map(|name| format!("{name} is signed in too"));
        losses.add_some(Kind::Person, others.collect(), |n| {
            format!("{n} more people are signed in")
        });
        if from_afar {
            losses.add(
                Kind::Person,
                "You are signed in from another computer too".into(),
            );
        }
    }
    for browser in browsers {
        let words =
            format!("{browser} keeps its tabs, but not what is typed on a page and not sent");
        losses.add(Kind::Page, words);
    }
    losses
}

/// `a, b and c`; of many, how many more there are.
pub fn listed(names: &[String]) -> String {
    const MOST: usize = 5;

    let more = names.len().saturating_sub(MOST);
    if more > 0 {
        return format!("{} and {more} more", names[..MOST].join(", "));
    }
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// The processes there are, as `/proc` has them.
#[derive(Debug, Default)]
struct Processes(HashMap<i32, Process>);

#[derive(Debug, PartialEq, Eq)]
struct Process {
    name: String,
    arguments: Vec<String>,
    user: u32,
    parent: i32,
    group: i32,
    session: i32,
    /// The terminal, and the group in its foreground.
    terminal: i32,
    foreground: i32,
}

impl Processes {
    fn read(proc: &Path) -> Processes {
        let listed = fs::read_dir(proc).into_iter().flatten().flatten();
        let read = listed.filter_map(|entry| {
            let pid: i32 = entry.file_name().to_str()?.parse().ok()?;
            Some((pid, Process::read(&entry.path())?))
        });
        Processes(read.collect())
    }

    /// Which package managers change something now, of those that don't tell logind.
    fn changes(&self, lock: &Path) -> Vec<&'static str> {
        const FLATPAK: [&str; 5] = ["install", "update", "upgrade", "uninstall", "repair"];
        let mut changes = Vec::new();
        // Without the lock it only looks something up.
        if lock.exists() && self.0.values().any(|p| p.name == "pacman") {
            changes.push("pacman");
        }
        let flatpak = |p: &Process| {
            p.name == "flatpak"
                && (p.arguments.iter().skip(1))
                    .find(|word| !word.starts_with('-'))
                    .is_some_and(|word| FLATPAK.contains(&word.as_str()))
        };
        if self.0.values().any(flatpak) {
            changes.push("flatpak");
        }
        changes
    }

    /// The programs that run in the terminals of `user`, each terminal's one in the foreground. Not a shell that
    /// waits for a command. `here` leaves out those of a session over SSH.
    fn in_terminals(&self, user: u32, here: bool) -> Vec<String> {
        let theirs = |pid| self.0[&pid].user == user && !(here && self.is_from_afar(pid));
        self.in_front(theirs)
            .into_iter()
            .map(|(_, name)| name)
            .collect()
    }

    /// The same of the terminals that `which` takes, by the process that leads there; with that.
    fn in_front(&self, which: impl Fn(i32) -> bool) -> Vec<(i32, String)> {
        let mut found: Vec<(i32, String)> = Vec::new();
        for (&pid, leader) in &self.0 {
            // A pseudo-terminal: the console is where the session itself was started.
            let window = (136..=143).contains(&((leader.terminal >> 8) & 0xfff));
            if leader.session != pid || !window || !which(pid) {
                continue;
            }
            let front = match self.0.get(&leader.foreground) {
                Some(front) => Some(front),
                None => (self.0.values()).find(|p| p.group == leader.foreground),
            };
            let Some(front) = front else { continue };
            let waits = SHELLS.contains(&front.name.as_str())
                && !front
                    .arguments
                    .iter()
                    .skip(1)
                    .any(|word| !word.starts_with('-') || word == "-c");
            if !waits && !PAGERS.contains(&front.name.as_str()) {
                found.push((pid, front.name.clone()));
            }
        }
        found.sort();
        found
    }

    fn is_from_afar(&self, pid: i32) -> bool {
        self.line(pid).any(|(_, p)| p.name.starts_with("sshd"))
    }

    /// Whether `pid` is the process `of`, or it was started from there.
    fn is_of(&self, pid: i32, of: i32) -> bool {
        self.line(pid).any(|(one, _)| one == of)
    }

    /// The process, what started it, and so on.
    fn line(&self, pid: i32) -> impl Iterator<Item = (i32, &Process)> {
        let entry = |pid: i32| Some((pid, self.0.get(&pid)?));
        let parent = move |(_, process): &(i32, &Process)| entry(process.parent);
        // A process is never its own ancestor, but these were read one after the other.
        std::iter::successors(entry(pid), parent).take(64)
    }
}

impl Process {
    fn read(folder: &Path) -> Option<Process> {
        use std::os::unix::fs::MetadataExt;

        let stat = fs::read_to_string(folder.join("stat")).ok()?;
        let user = fs::metadata(folder).ok()?.uid();
        let arguments = fs::read(folder.join("cmdline")).unwrap_or_default();
        let arguments = arguments.split(|byte| *byte == 0);
        let arguments = arguments
            .filter(|word| !word.is_empty())
            .map(|word| String::from_utf8_lossy(word).into_owned());
        Process::parse(&stat, arguments.collect(), user)
    }

    /// The name, in brackets, may hold anything.
    fn parse(stat: &str, arguments: Vec<String>, user: u32) -> Option<Process> {
        let (start, end) = (stat.find('(')?, stat.rfind(')')?);
        let name = stat.get(start + 1..end)?.to_owned();
        let mut numbers = stat[end + 1..].split_whitespace().skip(1);
        let mut next = || numbers.next()?.parse::<i32>().ok();
        Some(Process {
            name,
            arguments,
            user,
            parent: next()?,
            group: next()?,
            session: next()?,
            terminal: next()?,
            foreground: next()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::runs::Run;
    use crate::watch::Worked;

    const PTS: i32 = 136 << 8;

    fn process(name: &str, words: &str, [parent, group, session, foreground]: [i32; 4]) -> Process {
        Process {
            name: name.into(),
            arguments: words.split(' ').map(str::to_owned).collect(),
            user: 1000,
            parent,
            group,
            session,
            terminal: PTS,
            foreground,
        }
    }

    #[test]
    fn what_runs_in_a_terminal_is_named_but_no_shell_that_waits() {
        let mut all = Processes::default();
        let mut add = |pid, process| drop(all.0.insert(pid, process));
        // Waiting, and one with vim; a kitty that runs its program itself; a script; a pager.
        add(10, process("zsh", "-zsh", [1, 10, 10, 10]));
        add(20, process("zsh", "zsh", [1, 20, 20, 21]));
        add(21, process("vim", "vim a.txt", [20, 21, 20, 21]));
        add(30, process("htop", "htop", [1, 30, 30, 30]));
        add(40, process("bash", "bash", [1, 40, 40, 41]));
        add(41, process("bash", "bash build.sh", [40, 41, 40, 41]));
        add(50, process("man", "man ls", [1, 50, 50, 50]));
        // Over SSH, somebody else's, and the console.
        add(60, process("sshd-session", "sshd", [1, 60, 60, -1]));
        add(61, process("top", "top", [60, 61, 61, 61]));
        let mut other = process("make", "make", [1, 70, 70, 70]);
        other.user = 1001;
        add(70, other);
        let mut console = process("Hyprland", "Hyprland", [1, 80, 80, 80]);
        console.terminal = (4 << 8) | 1;
        add(80, console);
        assert_eq!(
            all.in_terminals(1000, false),
            ["vim", "htop", "bash", "top"]
        );
        assert_eq!(all.in_terminals(1000, true), ["vim", "htop", "bash"]);
        // Of one window: what was started from its process, and that itself.
        assert_eq!(all.in_front(|pid| all.is_of(pid, 20)), [(20, "vim".into())]);
        assert!(all.in_front(|pid| all.is_of(pid, 10)).is_empty());
        assert!(all.is_of(61, 60) && all.is_of(60, 60) && !all.is_of(60, 61));
    }

    #[test]
    fn a_package_manager_counts_while_it_changes_something() {
        let here = Path::new("/");
        let not_here = Path::new("/no such lock");
        let of = |name: &str, words: &str| {
            let one = process(name, words, [1, 5, 5, 5]);
            Processes(HashMap::from([(5, one)]))
        };
        assert_eq!(of("pacman", "pacman -Syu").changes(here), ["pacman"]);
        assert!(of("pacman", "pacman -Q").changes(not_here).is_empty());
        assert!(
            of("vim", "vim").changes(here).is_empty(),
            "a lock left behind"
        );
        let flatpak = |words| of("flatpak", words).changes(not_here);
        assert_eq!(flatpak("flatpak --user update -y"), ["flatpak"]);
        assert!(flatpak("flatpak run install").is_empty());
    }

    #[test]
    fn a_process_is_read_whatever_its_name() {
        let stat = "42 (a) b (c) S 7 42 42 34817 99 4194304 1 2 3";
        let read = Process::parse(stat, Vec::new(), 1000).unwrap();
        assert_eq!((read.name.as_str(), read.parent), ("a) b (c", 7));
        assert_eq!(
            (read.session, read.terminal, read.foreground),
            (42, 34817, 99)
        );
        assert!(Processes::read(Path::new("/proc")).0.len() > 1);
    }

    fn block(who: &str, why: &str, user: u32) -> Block {
        Block {
            who: who.into(),
            why: why.into(),
            user,
        }
    }

    fn person(user: u32, name: &str, from_afar: bool) -> SignedIn {
        SignedIn {
            user,
            name: name.into(),
            from_afar,
        }
    }

    #[test]
    fn all_that_would_be_lost_is_said() {
        let goals = ["Sort my photos".to_owned()];
        let browsers = ["Brave".to_owned()];
        let running = ["vim", "cargo", "vim"].map(str::to_owned);
        let blocks = || {
            Ok(vec![
                block("skyarch", "Updating the system", 0),
                block("skyarch", "A model is being downloaded", 1000),
                block("Backup", "", 1000),
            ])
        };
        let people = || {
            Ok(vec![
                person(1000, "me", false),
                person(1000, "me", true),
                person(1001, "anna", false),
                person(1001, "anna", true),
            ])
        };
        let find = |act| {
            let changes = ["pacman"];
            put(
                act,
                1000,
                &goals,
                &browsers,
                &changes,
                &running,
                blocks(),
                people(),
            )
        };
        let words = |losses: &Losses| -> Vec<String> {
            losses.all.iter().map(|loss| loss.words.clone()).collect()
        };
        let restart = find(Act::Restart);
        assert!(restart.blocked);
        assert_eq!(
            words(&restart),
            [
                "pacman changes the system: broken off, the computer may not start again",
                "skyarch: Updating the system",
                "skyarch: A model is being downloaded",
                "Backup is at work",
                "An agent works: Sort my photos",
                "In a terminal: vim and cargo",
                "anna is signed in too",
                "You are signed in from another computer too",
                "Brave keeps its tabs, but not what is typed on a page and not sent",
            ]
        );
        assert_eq!(restart.all[1].kind, Kind::Danger);
        // What isn't this session's goes on after a log out, and nobody blocks that.
        let log_out = find(Act::LogOut);
        assert!(!log_out.blocked);
        let words = words(&log_out);
        assert!(
            !words
                .iter()
                .any(|w| w.contains("Updating") || w.contains("signed in"))
        );
        assert!(words.iter().any(|w| w.contains("model")));
        // Fewer than were shown are no news.
        assert!(!log_out.beyond(&restart) && restart.beyond(&log_out));
    }

    #[test]
    fn when_logind_says_nothing_that_is_said() {
        let gone = || Err("logind doesn't answer.".to_owned());
        let losses = put(
            Act::Restart,
            1,
            &[],
            &[],
            &[],
            &[],
            gone(),
            Err(String::new()),
        );
        assert_eq!(
            losses.all[0].words,
            "What else runs isn't known: logind doesn't answer."
        );
        assert_eq!(losses.all.len(), 1);
    }

    #[test]
    fn the_agents_goals_are_those_that_still_run() {
        let run = Run::at("bus", ":1.1");
        let work = |goal: &str, state: &str| Worked {
            goal: goal.into(),
            state: state.into(),
            ..Worked::default()
        };
        let works = BTreeMap::from([
            (run.id(1), work("Sort", "done")),
            (run.id(2), work("Book", "asking")),
            (run.id(3), work("Clean", "thinking")),
        ]);
        let agent = Agent {
            works,
            working: true,
            ..Agent::default()
        };
        assert_eq!(at_work(&agent), ["Book", "Clean"]);
        assert!(at_work(&Agent::default()).is_empty());
        let mut losses = Losses::default();
        let many = (0..6).map(|n| format!("goal {n}")).collect();
        losses.add_some(Kind::Agent, many, |n| format!("{n} more"));
        assert_eq!(losses.all.len(), 4);
        assert_eq!(losses.all[3].words, "3 more");
        assert_eq!(clipped(&"a b\n".repeat(80)).chars().count(), LONGEST);
    }
}
