//! What skyarch takes of the computer, for the panel at the bar's card: the memory and the processor's time of its
//! models, its agents' programs and itself. Measured when somebody asks ([`Load::look`]), and never by itself.
//!
//! - **Memory** is a process's proportional share (`Pss`, with what of it is swapped out): what several share is
//!   counted once over all of them. The models of voice are inside the daemon: theirs is worked out by
//!   `voice::engines`, and the rest of the daemon is skyarch's own.
//! - **Processor** is the time that was taken since the last look, in percent of the whole processor: with ten cores, one
//!   that is busy is 10 %. The first look has none. A program's includes that of those it started, also of
//!   those that ended since, which the kernel adds to their parent's.
//! - **Graphics memory** is told only where the kernel does (`drm-*` in `/proc/<pid>/fdinfo`), and only a graphics
//!   card's own: what is in the computer's may be in the process's already.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::harness;
use crate::voice::engines::{self, Part};

/// A look so long ago tells nothing of how busy something is now.
const RECENT: Duration = Duration::from_secs(5);
/// The least time to tell how busy something is by: the kernel counts in hundredths of a second.
const LEAST: Duration = Duration::from_millis(200);
const LLAMA: &str = "llama-server";
const LLAMA_UNIT: &str = "/skyarch-llama.service";
/// What the names of skyarch's programs begin with.
const OURS: &str = "skyarch";

/// What something takes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct Uses {
    /// In bytes; none where it isn't known.
    pub memory: Option<u64>,
    /// In percent of the whole processor; none at the first look.
    pub processor: Option<f64>,
    /// The memory is more or less that.
    pub about: bool,
}

impl Uses {
    fn and(self, other: Uses) -> Uses {
        Uses {
            memory: [self.memory, other.memory]
                .into_iter()
                .flatten()
                .reduce(|a, b| a + b),
            processor: [self.processor, other.processor]
                .into_iter()
                .flatten()
                .reduce(|a, b| a + b),
            about: self.about || other.about,
        }
    }
}

/// An agent's programs that run.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Agent {
    /// `claude-code`.
    pub id: &'static str,
    #[serde(flatten)]
    pub uses: Uses,
}

/// The server of the models on this computer.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Local {
    /// The model it has loaded, as it calls it; empty if none.
    pub model: String,
    #[serde(flatten)]
    pub uses: Uses,
    /// What it takes of a graphics card's own memory, where that is known.
    pub graphics: Option<u64>,
}

/// All of it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Looked {
    /// How much memory the computer has.
    pub has: Option<u64>,
    /// The parts of voice that have a model loaded, or work without one.
    #[serde(skip)]
    pub voice: Vec<(Part, Uses)>,
    pub agents: Vec<Agent>,
    pub local: Option<Local>,
    pub skyarch: Uses,
    pub total: Uses,
}

/// Remembers the last look.
#[derive(Debug, Default)]
pub struct Load(Mutex<Option<Taken>>);

/// The processor's time that was taken until then, in the kernel's ticks.
#[derive(Debug, Clone, Default)]
struct Taken {
    at: Option<Instant>,
    /// By each process whose programs are counted together, with when it started.
    trees: HashMap<(u32, u64), u64>,
    /// By each of the daemon's threads.
    threads: HashMap<u32, u64>,
}

/// A process that runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Process {
    pid: u32,
    parent: u32,
    name: String,
    /// When it started, in ticks: with its number that tells which one it is.
    started: u64,
    /// What it took of the processor's time, and what those took that it started and that ended.
    own: u64,
    ended: u64,
}

impl Process {
    /// From `/proc/<pid>/stat`, or a thread's.
    fn parse(stat: &str) -> Option<Process> {
        // The name may have spaces and brackets in it.
        let (start, rest) = stat.rsplit_once(')')?;
        let (pid, name) = start.split_once('(')?;
        let rest: Vec<&str> = rest.split_whitespace().collect();
        let number = |at: usize| rest.get(at)?.parse::<u64>().ok();
        Some(Process {
            pid: pid.trim().parse().ok()?,
            name: name.to_owned(),
            parent: rest.get(1)?.parse().ok()?,
            own: number(11)? + number(12)?,
            ended: number(13)? + number(14)?,
            started: number(19)?,
        })
    }

    /// Those in a folder with one for each: `/proc`, or a process's `task`.
    fn all(folder: &Path) -> Vec<Process> {
        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
        entries
            .filter(|e| e.file_name().as_encoded_bytes()[0].is_ascii_digit())
            .filter_map(|e| Process::parse(&read(&e.path().join("stat"))?))
            .collect()
    }
}

/// A file of the kernel's; a program's name in it may be anything.
fn read(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Has the C library give the system what was freed: it keeps most of a model that was let go of, for later.
pub fn give_back() {
    #[cfg(target_env = "gnu")]
    // SAFETY: it takes no pointer, and may be called from any thread at any time.
    #[allow(unsafe_code)]
    unsafe {
        libc::malloc_trim(0);
    }
}

/// How much of the memory the daemon itself takes, all its models with it.
pub fn own_memory() -> Option<u64> {
    share(&read(Path::new("/proc/self/smaps_rollup"))?)
}

/// The proportional share in a `smaps_rollup`, with what is swapped out.
fn share(rollup: &str) -> Option<u64> {
    let of = |name: &str| {
        let line = rollup.lines().find_map(|line| line.strip_prefix(name))?;
        line.split_whitespace().next()?.parse::<u64>().ok()
    };
    Some((of("Pss:")? + of("SwapPss:").unwrap_or(0)) * 1024)
}

/// A process's memory, and whether that is only what no other has a part in: what it shares isn't told
/// of every process.
fn memory(pid: u32) -> Option<(u64, bool)> {
    let process = Path::new("/proc").join(pid.to_string());
    if let Some(share) = read(&process.join("smaps_rollup")).and_then(|r| share(&r)) {
        return Some((share, false));
    }
    let statm = read(&process.join("statm"))?;
    let mut pages = statm.split_whitespace().skip(1).map(str::parse::<u64>);
    let (resident, shared) = (pages.next()?.ok()?, pages.next()?.ok()?);
    let page = rustix::param::page_size() as u64;
    Some((resident.saturating_sub(shared) * page, true))
}

/// `root` and all that it started, or those did, but for `without` and theirs.
fn tree<'p>(all: &'p [Process], root: u32, without: &[u32]) -> Vec<&'p Process> {
    let mut found: Vec<&Process> = all.iter().filter(|p| p.pid == root).collect();
    let mut at = 0;
    while let Some(parent) = found.get(at) {
        let pid = parent.pid;
        // Read one after the other, a number may be another's by then: none is taken twice.
        let its = all
            .iter()
            .filter(|p| p.parent == pid && !without.contains(&p.pid));
        let new: Vec<&Process> = its.filter(|p| !found.contains(p)).collect();
        found.extend(new);
        at += 1;
    }
    found
}

/// What is known when a look is taken.
struct Now<'a> {
    before: Option<&'a Taken>,
    /// How many ticks the whole processor had since then.
    ticks: Option<f64>,
    taken: Taken,
}

impl Now<'_> {
    /// `ticks` that were taken since the last look, in percent.
    fn percent(&self, ticks: u64) -> Option<f64> {
        Some((ticks as f64 / self.ticks? * 100.0).min(100.0))
    }

    /// Of a process and what it started.
    fn tree(&mut self, tree: &[&Process]) -> Option<f64> {
        let root = tree.first()?;
        let key = (root.pid, root.started);
        let ticks = tree.iter().map(|p| p.own + p.ended).sum();
        self.taken.trees.insert(key, ticks);
        // One that wasn't there: it began since.
        let before = self.before?.trees.get(&key).copied().unwrap_or(0);
        self.percent(ticks.saturating_sub(before))
    }

    /// Of the daemon's threads that `which` names.
    fn threads(&self, which: impl Fn(&str) -> bool, threads: &[Process]) -> Option<f64> {
        let before = &self.before?.threads;
        let its = threads.iter().filter(|t| which(&t.name));
        let since = |t: &Process| {
            t.own
                .saturating_sub(before.get(&t.pid).copied().unwrap_or(0))
        };
        self.percent(its.map(since).sum())
    }

    fn uses(&mut self, tree: &[&Process]) -> Uses {
        let read: Vec<_> = tree.iter().filter_map(|p| memory(p.pid)).collect();
        Uses {
            memory: (!read.is_empty()).then(|| read.iter().map(|(m, _)| m).sum()),
            about: read.iter().any(|(_, least)| *least),
            processor: self.tree(tree),
        }
    }
}

impl Load {
    /// What is taken now. `shell`: the process that asks, if it is the shell. Reads a few files of every process:
    /// not on the bus's thread.
    pub fn look(&self, shell: Option<u32>) -> Looked {
        let mut last = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let at = Instant::now();
        let since = last.as_ref().and_then(|t| Some(at - t.at?));
        let before = last.as_ref().filter(|_| since.is_some_and(|s| s < RECENT));
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        let a_second = rustix::param::clock_ticks_per_second() as f64;
        let mut now = Now {
            before,
            ticks: since
                .filter(|s| *s >= LEAST && *s < RECENT)
                .map(|s| s.as_secs_f64() * a_second * cores as f64),
            taken: Taken {
                at: Some(at),
                ..Taken::default()
            },
        };
        let processes = Process::all(Path::new("/proc"));
        let threads = Process::all(Path::new("/proc/self/task"));
        now.taken.threads = threads.iter().map(|t| (t.pid, t.own)).collect();
        let looked = look(&mut now, &processes, &threads, &harness::running(), shell);
        let taken = now.taken;
        // Asked twice at once, the next look is still told what was taken since the first.
        if since.is_none_or(|since| since >= LEAST) {
            *last = Some(taken);
        }
        looked
    }
}

fn look(
    now: &mut Now<'_>,
    all: &[Process],
    threads: &[Process],
    harnesses: &[(u32, &'static str)],
    shell: Option<u32>,
) -> Looked {
    let own = std::process::id();
    let roots: Vec<u32> = harnesses.iter().map(|(pid, _)| *pid).collect();
    let mut agents: Vec<Agent> = Vec::new();
    for (pid, id) in harnesses {
        let uses = now.uses(&tree(all, *pid, &[]));
        match agents.iter_mut().find(|a| a.id == *id) {
            Some(agent) => agent.uses = agent.uses.and(uses),
            None => agents.push(Agent { id, uses }),
        }
    }

    let servers: Vec<&Process> = all
        .iter()
        .filter(|p| p.name == LLAMA && is_ours(p.pid))
        .collect();
    let first = servers
        .iter()
        .find(|p| !servers.iter().any(|other| other.pid == p.parent));
    let local = first.map(|root| {
        let its = tree(all, root.pid, &[]);
        let mut uses = now.uses(&its);
        if files(&its).any(|info| is_silent(&info)) {
            uses.memory = None;
        }
        Local {
            // The one it started has the model.
            model: its
                .iter()
                .rev()
                .find_map(|p| model(p.pid))
                .unwrap_or_default(),
            uses,
            graphics: graphics(&its),
        }
    });

    // The daemon: its models, and the rest of it.
    let whole = own_memory();
    let held: Vec<(Part, Option<engines::Held>)> = Part::ALL.map(|p| (p, engines::held(p))).into();
    let sizes: Vec<u64> = held
        .iter()
        .map(|(_, h)| h.as_ref().and_then(|h| h.memory).unwrap_or(0))
        .collect();
    let (sizes, rest) = divide(whole.unwrap_or(0), &sizes);
    let voice: Vec<(Part, Uses)> = held
        .iter()
        .zip(sizes)
        .map(|((part, held), size)| {
            let known = held.as_ref().is_some_and(|h| h.memory.is_some());
            let uses = Uses {
                memory: known.then_some(size),
                processor: now.threads(|name| part.has_thread(name), threads),
                about: known,
            };
            (*part, uses)
        })
        .collect();
    let busy: f64 = voice.iter().filter_map(|(_, uses)| uses.processor).sum();
    let daemon = all.iter().find(|p| p.pid == own).cloned();
    let alone = daemon.iter().map(|d| Process {
        ended: 0,
        ..d.clone()
    });
    let alone: Vec<Process> = alone.collect();
    let all_of_it = now.tree(&alone.iter().collect::<Vec<_>>());
    let mut skyarch = Uses {
        memory: whole.map(|_| rest),
        // Counted a moment apart.
        processor: all_of_it.map(|all| (all - busy).max(0.0)),
        about: false,
    };
    // What it started that is no agent, and skyarch's other programs that run beside it.
    let beside = daemon.map_or(0, |d| d.parent);
    let others = all.iter().filter(|p| {
        let is_beside = beside > 1 && p.parent == beside && p.name.starts_with(OURS);
        p.pid != own
            && !roots.contains(&p.pid)
            && (p.parent == own || is_beside || shell == Some(p.pid))
    });
    for other in others {
        // An app that was opened from the shell isn't skyarch.
        let its = match other.parent == own {
            true => tree(all, other.pid, &roots),
            false => vec![other],
        };
        skyarch = skyarch.and(now.uses(&its));
    }

    // How the daemon's is divided is a guess, and not what it is together.
    let measured = |uses: &Uses| Uses {
        about: false,
        ..*uses
    };
    let rows = voice.iter().map(|(_, uses)| measured(uses));
    let rows = rows.chain(agents.iter().map(|a| a.uses));
    let rows = rows.chain(local.iter().map(|l| l.uses));
    Looked {
        has: read(Path::new("/proc/meminfo")).and_then(|m| installed(&m)),
        total: rows.fold(skyarch, Uses::and),
        voice,
        agents,
        local,
        skyarch,
    }
}

/// Divides the `whole` of the daemon's memory in its models' `sizes` and the rest. Some of a model may have been
/// given back to the kernel since: together they are never more than there is.
fn divide(whole: u64, sizes: &[u64]) -> (Vec<u64>, u64) {
    let sum: u64 = sizes.iter().sum();
    if sum <= whole {
        return (sizes.to_vec(), whole - sum);
    }
    let part = whole as f64 / sum as f64;
    let sizes = sizes.iter().map(|size| (*size as f64 * part) as u64);
    let sizes: Vec<u64> = sizes.collect();
    let rest = whole - sizes.iter().sum::<u64>().min(whole);
    (sizes, rest)
}

fn installed(meminfo: &str) -> Option<u64> {
    let line = meminfo.lines().find_map(|l| l.strip_prefix("MemTotal:"))?;
    let kib: u64 = line.split_whitespace().next()?.parse().ok()?;
    Some(kib * 1024)
}

/// Whether a server of models is the one that skyarch runs, not one of the person's own.
fn is_ours(pid: u32) -> bool {
    let groups = read(&Path::new("/proc").join(pid.to_string()).join("cgroup"));
    groups.is_some_and(|groups| groups.lines().any(in_unit))
}

fn in_unit(line: &str) -> bool {
    line.ends_with(LLAMA_UNIT) || line.contains(&format!("{LLAMA_UNIT}/"))
}

/// The model that a server was started with.
fn model(pid: u32) -> Option<String> {
    let line = read(&Path::new("/proc").join(pid.to_string()).join("cmdline"))?;
    let words: Vec<&str> = line.split('\0').collect();
    named(&words)
}

fn named(words: &[&str]) -> Option<String> {
    let after = |options: [&str; 2]| {
        let at = words.iter().position(|word| options.contains(word))?;
        words.get(at + 1).filter(|word| !word.is_empty())
    };
    let name = after(["--alias", "-a"]).or_else(|| after(["--model", "-m"]))?;
    Some((*name).to_owned())
}

/// What the kernel says of each file that processes have open.
fn files(processes: &[&Process]) -> impl Iterator<Item = String> {
    let folders = processes.iter().map(|process| {
        let of = Path::new("/proc").join(process.pid.to_string());
        of.join("fdinfo")
    });
    let entries = folders.flat_map(|folder| fs::read_dir(folder).into_iter().flatten().flatten());
    entries.filter_map(|file| read(&file.path()))
}

/// Whether a file is of Apple's graphics processor, whose driver says nothing of memory. A model is all in what that
/// has, and it isn't in the process's own: 0.3 GB would be said of one that takes 7 GB (M1 Pro, 2026-12-25).
fn is_silent(info: &str) -> bool {
    let driver = info
        .lines()
        .find_map(|line| line.strip_prefix("drm-driver:"));
    driver.is_some_and(|driver| driver.trim() == "asahi")
}

/// What processes have of a graphics card's own memory, where the driver tells.
fn graphics(processes: &[&Process]) -> Option<u64> {
    // Several files may be the same user of the card.
    let clients: HashMap<_, _> = files(processes).filter_map(|info| on_card(&info)).collect();
    let all: u64 = clients.values().sum();
    (all > 0).then_some(all)
}

/// Which user of which graphics card a file is, and how much of the card's own memory that has.
fn on_card(info: &str) -> Option<((String, String), u64)> {
    let fields: HashMap<&str, &str> = info
        .lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name, value.trim()))
        .collect();
    let client = (*fields.get("drm-client-id")?).to_owned();
    let card = fields
        .get("drm-pdev")
        .copied()
        .unwrap_or_default()
        .to_owned();
    // `drm-memory-` is an older name for the same.
    let of = |kind: &str| -> Option<u64> {
        let its = fields.iter().filter_map(|(name, value)| {
            let region = name.strip_prefix(kind)?;
            let own = region.starts_with("vram") || region.starts_with("local");
            own.then(|| bytes(value)).flatten()
        });
        its.reduce(|a, b| a + b)
    };
    let bytes = of("drm-resident-").or_else(|| of("drm-memory-"))?;
    Some(((card, client), bytes))
}

/// `12 MiB`, as the kernel writes it.
fn bytes(value: &str) -> Option<u64> {
    let mut words = value.split_whitespace();
    let number: u64 = words.next()?.parse().ok()?;
    let unit = match words.next() {
        None => 1,
        Some("KiB") => 1 << 10,
        Some("MiB") => 1 << 20,
        Some("GiB") => 1 << 30,
        Some(_) => return None,
    };
    Some(number * unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, parent: u32, name: &str, own: u64) -> Process {
        Process {
            pid,
            parent,
            name: name.into(),
            started: 7,
            own,
            ended: 0,
        }
    }

    #[test]
    fn a_process_is_read_whatever_its_name() {
        let stat = "812 (tmux: (a) b) S 9 812 812 0 -1 4194560 5 6 7 8 30 12 4 3 20 0 1 0 5521 1 2";
        let read = Process::parse(stat).unwrap();
        let wanted = Process {
            own: 42,
            ended: 7,
            started: 5521,
            ..process(812, 9, "tmux: (a) b", 0)
        };
        assert_eq!(read, wanted);
        assert_eq!(Process::parse("812 (cut) S 9"), None);
        assert_eq!(Process::parse("nonsense"), None);
    }

    #[test]
    fn memory_is_the_share_with_what_is_swapped_out() {
        let rollup = "7ff000-7ff fff ---p 00000000 00:00 0 [rollup]\nRss: 900 kB\nPss: 400 kB\n\
                      Pss_Dirty: 90 kB\nPss_Anon: 80 kB\nSwap: 70 kB\nSwapPss: 60 kB\n";
        assert_eq!(share(rollup), Some(460 * 1024));
        assert_eq!(share("Rss: 900 kB\nPss: 400 kB\n"), Some(400 * 1024));
        assert_eq!(share(""), None);
        assert_eq!(
            installed("MemTotal:  16 kB\nMemFree: 2 kB"),
            Some(16 * 1024)
        );
        // This test's own.
        assert!(own_memory().is_some_and(|bytes| bytes > 100_000));
        let (own, least) = memory(std::process::id()).unwrap();
        assert!(own > 100_000 && !least);
        assert_eq!(memory(u32::MAX), None);
    }

    #[test]
    fn a_program_has_all_that_it_started() {
        let all = [
            process(10, 1, "skyarchd", 1),
            process(20, 10, "claude", 1),
            process(21, 20, "skyarch", 1),
            process(22, 21, "sh", 1),
            process(30, 10, "flatpak", 1),
            process(40, 1, "other", 1),
        ];
        let pids = |root, without: &[u32]| -> Vec<u32> {
            tree(&all, root, without).iter().map(|p| p.pid).collect()
        };
        assert_eq!(pids(20, &[]), [20, 21, 22]);
        assert_eq!(pids(10, &[20]), [10, 30]);
        assert_eq!(pids(99, &[]), [0; 0]);
        // Two that are each other's parent, as numbers were given anew meanwhile.
        let ring = [process(5, 6, "a", 1), process(6, 5, "b", 1)];
        assert_eq!(tree(&ring, 5, &[]).len(), 2);
    }

    fn now(before: &Taken, ticks: f64) -> Now<'_> {
        Now {
            before: Some(before),
            ticks: Some(ticks),
            taken: Taken::default(),
        }
    }

    #[test]
    fn the_processor_is_what_was_taken_since_the_last_look() {
        // Two cores for a second.
        let before = Taken {
            trees: HashMap::from([((20, 7), 100)]),
            threads: HashMap::from([(3, 40), (4, 10)]),
            ..Taken::default()
        };
        let mut now = now(&before, 200.0);
        let (mut root, child) = (process(20, 1, "claude", 90), process(21, 20, "sh", 60));
        assert_eq!(now.tree(&[&root, &child]), Some(25.0));
        // The one that it started ended: its time is its parent's now, and isn't counted again.
        root.ended = 60;
        assert_eq!(now.tree(&[&root]), Some(25.0));
        assert_eq!(now.taken.trees[&(20, 7)], 150);
        // Another with the same number, which began since.
        root = Process {
            started: 9,
            ..process(20, 1, "claude", 20)
        };
        assert_eq!(now.tree(&[&root]), Some(10.0));
        // Never less than nothing, nor more than all.
        assert_eq!(now.tree(&[&process(20, 1, "claude", 50)]), Some(0.0));
        assert_eq!(now.tree(&[&process(20, 1, "claude", 9000)]), Some(100.0));

        let threads = [
            process(3, 1, "recogniser", 60),
            process(4, 1, "mouth", 11),
            process(5, 1, "recogniser", 30),
        ];
        let of = |part: Part| now.threads(|name| part.has_thread(name), &threads);
        assert_eq!(
            (of(Part::Hearing), of(Part::Speaking)),
            (Some(25.0), Some(0.5))
        );
        // The first look can't tell.
        let mut first = Now {
            before: None,
            ticks: None,
            taken: Taken::default(),
        };
        assert_eq!(first.tree(&[&child]), None);
        assert_eq!(first.threads(|_| true, &threads), None);
    }

    #[test]
    fn models_never_take_more_than_there_is() {
        assert_eq!(divide(430, &[170, 230]), (vec![170, 230], 30));
        assert_eq!(divide(200, &[100, 300]), (vec![50, 150], 0));
        assert_eq!(divide(24, &[0, 0]), (vec![0, 0], 24));
        assert_eq!(divide(0, &[0, 0]), (vec![0, 0], 0));
    }

    #[test]
    fn what_is_not_known_is_left_out_of_a_sum() {
        let known = Uses {
            memory: Some(5),
            processor: Some(1.5),
            about: false,
        };
        let about = Uses {
            about: true,
            processor: None,
            ..known
        };
        assert_eq!(known.and(Uses::default()), known);
        assert_eq!(Uses::default().and(known), known);
        let both = known.and(about);
        assert_eq!(
            (both.memory, both.processor, both.about),
            (Some(10), Some(1.5), true)
        );
    }

    #[test]
    fn the_server_of_models_is_skyarchs_own() {
        let group =
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/skyarch-llama.service";
        assert!(in_unit(group));
        assert!(in_unit(&format!("{group}/model")));
        assert!(!in_unit("0::/user.slice/user-1000.slice/session-2.scope"));
        assert!(!in_unit(&format!("{group}.d")));
        let words = ["llama-server", "--port", "1", "-m", "/m/Qwen4-35B/w.gguf"];
        assert_eq!(named(&words).as_deref(), Some("/m/Qwen4-35B/w.gguf"));
        let words = ["llama-server", "-m", "/w.gguf", "--alias", "Qwen4-35B"];
        assert_eq!(named(&words).as_deref(), Some("Qwen4-35B"));
        assert_eq!(named(&["llama-server", "--models-max", "1"]), None);
        assert_eq!(named(&["llama-server", "-m"]), None);
    }

    #[test]
    fn graphics_memory_is_the_cards_own_or_unsaid() {
        let amd = "pos:\t0\ndrm-driver:\tamdgpu\ndrm-client-id:\t12\ndrm-pdev:\t0000:03:00.0\n\
                   drm-total-vram:\t900 MiB\ndrm-resident-vram:\t800 MiB\ndrm-resident-gtt:\t20 MiB\n\
                   drm-memory-vram:\t700 MiB\n";
        let user = ("0000:03:00.0".to_owned(), "12".to_owned());
        assert_eq!(on_card(amd), Some((user, 800 << 20)));
        let older = "drm-client-id:\t3\ndrm-memory-vram:\t5 KiB\n";
        assert_eq!(on_card(older), Some(((String::new(), "3".into()), 5 << 10)));
        // All that Apple's says.
        assert_eq!(on_card("drm-driver:\tasahi\ndrm-client-id:\t2573\n"), None);
        assert!(is_silent("drm-driver:\tasahi\ndrm-client-id:\t2573\n") && !is_silent(amd));
        assert_eq!(on_card("pos:\t0\nflags:\t02\n"), None);
    }

    #[test]
    fn a_look_has_this_process_and_adds_up() {
        let load = Load::default();
        let first = load.look(None);
        assert!(first.skyarch.memory.is_some() && first.skyarch.processor.is_none());
        std::thread::sleep(LEAST + Duration::from_millis(50));
        let looked = load.look(None);
        assert!(looked.skyarch.processor.is_some());
        let rows = looked.voice.iter().map(|(_, uses)| uses.memory);
        let rows = rows.chain([looked.skyarch.memory]);
        let rows = rows.chain(looked.agents.iter().map(|a| a.uses.memory));
        let rows = rows.chain(looked.local.iter().map(|l| l.uses.memory));
        assert_eq!(looked.total.memory, Some(rows.flatten().sum()));
    }
}
