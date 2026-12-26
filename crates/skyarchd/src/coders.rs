//! The developer agents that run in the person's own terminals, whoever started them, and how each stands: for the logos
//! in the shell's bar (docs/architecture.md, "How developer agents stand").
//!
//! **Which.** A process of an agent's name that belongs to a terminal and wasn't started by another agent: a subagent,
//! and an agent that an agent runs, is part of that one's work. The daemon's own harnesses are its children, and have
//! no terminal.
//!
//! **How it stands** it says itself, to its terminal, by the Program Status Protocol (OSC 7501); kitty keeps that and
//! tells it with `ls`. Of what kitty says only the reports' app, state and ID
//! are kept, never their words, a title or the environment.
//!
//! **In other terminals** Claude Code is asked for its list, which is made for that (`claude agents --json`), and that
//! decides; its hooks only have it looked and asked at once, and tell of an error, which the list doesn't know.
//! OpenCode's plugin tells all of it ([`Else`]). Of the others it is only known that they run. In a kitty none of that
//! counts.
//!
//! **Its own turn** Claude Code and OpenCode tell by hooks and a plugin that skyarch's package has for them
//! ([`skyarch_models::turns`]): to the terminal they say that they work for as long as anything of their own runs in the
//! background, though the answer is there ([`turn`]).
//!
//! **Read** is decided here and not by kitty, which also takes the agent's keys for the person's: an answer is read
//! once its pane is the one that shows in the window with the focus, on a workspace that is seen, after it came. An error
//! stays until the agent says something else.
//!
//! **Which window.** One kitty may have several, and tells no number of Hyprland's. A pair is only taken for sure
//! ([`pair`]), and remembered; where there is none, no window is named.
//!
//! **When.** kitty only answers. It is asked every [`EVERY`] while an agent runs, the screen is on and not locked;
//! else nothing is done until a window opens, changes its title or gets the focus.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::process::Stdio;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use skyarch_hypr::{Address, Event, EventStream, Instance, Monitor, Window};
use skyarch_models::agents::{self, AGENTS, Agent};
use skyarch_models::{Paths, claude_code, opencode, terminal, turns};
use zbus::blocking::Connection;

use crate::away::Locked;
use crate::bus::coders;
use crate::kitty::{Held, Kitty, Report, Told};
use crate::processes::{self, Process};

/// How often a terminal is asked while an agent runs in it.
const EVERY: Duration = Duration::from_secs(2);
/// How long after a change of the windows it is looked: they come in twos and threes.
const SETTLES: Duration = Duration::from_millis(120);
/// How often Claude Code is asked for its list, which starts a program.
const ASKS: Duration = Duration::from_secs(5);
/// How long that may take.
const ANSWERS: Duration = Duration::from_secs(3);
/// How often it is looked whether a dark or locked screen is back.
const DARK: Duration = Duration::from_secs(5);
/// After so many looks the processes are gone through without a reason too.
const SCAN: u32 = 5;
/// So often in a row a terminal may give no answer before nothing is known.
const SILENT: u32 = 3;

/// How an agent stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Stands {
    Works,
    /// For an answer or a permission.
    Waits,
    /// And the person hasn't seen it.
    Done,
    Ready,
    /// Its last turn did.
    Failed,
    Unknown,
}

/// What it was last heard to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Says {
    Working,
    Blocked,
    Done,
    Error,
    Idle,
    /// Idle, from one that doesn't tell whether that is news.
    Rests,
}

impl Says {
    fn of(state: &str) -> Option<Says> {
        Some(match state {
            "working" => Says::Working,
            "blocked" => Says::Blocked,
            "done" => Says::Done,
            "error" => Says::Error,
            "idle" => Says::Idle,
            _ => return None,
        })
    }

    /// The most pressing first.
    fn rank(self) -> u8 {
        match self {
            Says::Blocked => 0,
            Says::Working => 1,
            Says::Error => 2,
            Says::Done => 3,
            Says::Idle | Says::Rests => 4,
        }
    }
}

/// What the agent `id` says in a pane, by its `reports`: of the whole, or of its parts where it says nothing of that.
/// Another program's in the same pane don't count.
fn says(id: &str, reports: &[Report]) -> Option<Says> {
    let its = || reports.iter().filter(|report| report.app == id);
    let whole = its().find(|report| report.id.is_empty());
    match whole {
        Some(whole) => Says::of(&whole.state),
        None => its()
            .filter_map(|report| Says::of(&report.state))
            .min_by_key(|says| says.rank()),
    }
}

/// Whether the agent `id` has something of its own running in the background, by its `reports`.
///
/// Claude Code calls itself working for as long as such a thing runs, its answer long there, and nothing it tells sets
/// that apart from a turn: so this is told beside it. Of the others a part means something else: OpenCode's are its
/// sessions, the main one too.
fn has_background(id: &str, reports: &[Report]) -> bool {
    id == claude_code::ID
        && (reports.iter()).any(|r| r.app == id && !r.id.is_empty() && r.state == "working")
}

/// How an agent stands, from one look to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Course {
    stands: Stands,
    /// The person has seen that it is done.
    read: bool,
}

impl Course {
    const NEW: Course = Course {
        stands: Stands::Unknown,
        read: false,
    };

    /// After it `says` this, or nothing any more, while the person sees its pane or not.
    fn next(self, says: Option<Says>, seen: bool) -> Course {
        let was = self.stands;
        let stands = match says {
            Some(Says::Working) => Stands::Works,
            Some(Says::Blocked) => Stands::Waits,
            Some(Says::Error) => Stands::Failed,
            Some(Says::Idle) => Stands::Ready,
            Some(Says::Done) if self.read => Stands::Ready,
            Some(Says::Done) => Stands::Done,
            // It worked, so there is something to see.
            Some(Says::Rests) if matches!(was, Stands::Works | Stands::Waits) => Stands::Done,
            Some(Says::Rests) if was == Stands::Unknown => Stands::Ready,
            Some(Says::Rests) => was,
            // kitty takes what is over away as soon as its pane has the focus, and the rest when a shell is at its
            // prompt again: the agent was put aside.
            None if matches!(was, Stands::Works | Stands::Waits) => Stands::Unknown,
            None => was,
        };
        let read = match (stands, says) {
            (Stands::Done, _) => seen,
            (Stands::Ready, Some(Says::Done)) => true,
            _ => false,
        };
        let stands = if read { Stands::Ready } else { stands };
        Course { stands, read }
    }
}

/// An agent's process: its number, and when it started, as another may have the number later.
type Id = (u64, u64);

/// An agent's last word that its own turn is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Word {
    /// Of the answer: another one has another.
    number: u64,
    /// With an error.
    failed: bool,
    /// Something else of it still runs, by itself. Only OpenCode tells.
    more: bool,
}

/// The agents that said that their own turn is over, and haven't gone on since.
type Over = HashMap<Id, Word>;

static OVER: LazyLock<Mutex<(Over, u64)>> = LazyLock::new(Mutex::default);

fn over() -> MutexGuard<'static, (Over, u64)> {
    OVER.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What an agent said last, for a terminal that keeps no reports. In a kitty it isn't heeded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Else {
    /// It works, or what [`Over`] has of it is all there is to say.
    Goes,
    /// For the person.
    Waits,
    /// It does nothing, and there is nothing to read.
    Rests,
    /// Its turn ended in an error: only Claude Code says it so.
    Broke,
}

impl Else {
    /// The last word counts: whatever comes after `waits`, it waits no longer.
    fn of(word: &str) -> Option<Else> {
        Some(match word {
            "waits" => Else::Waits,
            "rests" => Else::Rests,
            "broke" => Else::Broke,
            "goes" | "on" | "over" | "over-more" | "failed" | "failed-more" => Else::Goes,
            _ => return None,
        })
    }
}

type Elsewhere = HashMap<Id, Else>;

static ELSEWHERE: LazyLock<Mutex<Elsewhere>> = LazyLock::new(Mutex::default);

fn elsewhere() -> MutexGuard<'static, Elsewhere> {
    ELSEWHERE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The agents that tell of their own turn.
const TELL: [&str; 2] = [claude_code::ID, opencode::ID];

/// What the agent that `caller` belongs to says of itself, one of [`turns::WORDS`]. Of one that another agent started,
/// that isn't the main one's: it is nobody's in the bar.
pub fn turn(caller: u64, word: &str) {
    let named = |process: &Process| {
        let mut harnesses = AGENTS.iter().filter(|agent| agent.is_harness());
        harnesses.find(|agent| agent.program == process.name)
    };
    let agent = processes::nearest(caller, |process| named(process).is_some());
    let told = agent.and_then(|process| {
        let agent = named(&process).filter(|agent| TELL.contains(&agent.id))?;
        Some((agent.id, (process.pid, processes::started(process.pid)?)))
    });
    let Some((agent, id)) = told else { return };
    let Some(said) = Else::of(word) else { return };
    // Whether Claude Code waits, and until when, its list says: a hook runs also where nobody is asked in the end, and
    // none tells of the answer.
    if agent != claude_code::ID || said != Else::Waits {
        elsewhere().insert(id, said);
    }
    let own = hear(&mut over(), agent, id, word);
    if own {
        ring(Bell::Windows);
    }
    if !own || agent == claude_code::ID {
        ring(Bell::Elsewhere(id));
    }
}

/// Keeps `word` of `agent`. Returns whether it was one.
fn hear((words, last): &mut (Over, u64), agent: &str, id: Id, word: &str) -> bool {
    if word == "on" {
        words.remove(&id);
        return true;
    }
    let (kind, more) = match word.strip_suffix("-more") {
        Some(kind) => (kind, true),
        None => (word, false),
    };
    let failed = match kind {
        "over" => false,
        "failed" => true,
        _ => return false,
    };
    // OpenCode says it again when what else runs has changed. Claude Code only says it of another answer, also where a
    // hook of the person's had it go on, which it doesn't tell.
    let same = (words.get(&id))
        .filter(|before| agent == opencode::ID && before.failed == failed)
        .map(|before| before.number);
    let number = same.unwrap_or_else(|| {
        *last += 1;
        *last
    });
    let word = Word {
        number,
        failed,
        more,
    };
    words.insert(id, word);
    true
}

/// Has it looked again at once.
fn ring(why: Bell) {
    if let Some(ring) = RING.get() {
        let _ = ring.send(why);
    }
}

/// An agent that runs.
struct Coder {
    id: Id,
    agent: &'static Agent,
    /// Itself, what started it, what started that, and so on.
    line: Vec<u64>,
    course: Course,
    /// See [`has_background`].
    background: bool,
    /// What it last said of the whole was that it rests. kitty takes that away once it was seen, and leaves what its
    /// parts say.
    rests: bool,
    /// The number of the last [`Word`] that was heeded.
    word: u64,
    /// And of the last whose answer was read, whatever it said in between.
    word_read: u64,
    /// It has said how it stands: to its terminal, or by [`Else`] in one that keeps no reports.
    speaks: bool,
    /// Its terminal is a kitty that listens.
    in_kitty: bool,
    /// How often in a row its terminal hasn't answered.
    silent: u32,
}

/// The agents among `processes`, each with its [`Coder::line`]. `daemon` is this process.
fn find(
    processes: &[Process],
    daemon: u64,
    in_terminal: impl Fn(u64) -> bool,
) -> Vec<(u64, &'static Agent, Vec<u64>)> {
    /// More are never between two programs.
    const DEEPEST: usize = 64;

    let harnesses = || AGENTS.iter().filter(|agent| agent.is_harness());
    let named: HashMap<u64, &'static Agent> = processes
        .iter()
        .filter_map(|p| Some((p.pid, harnesses().find(|a| a.program == p.name)?)))
        .collect();
    if named.is_empty() {
        return Vec::new();
    }
    let parents: HashMap<u64, u64> = processes.iter().map(|p| (p.pid, p.parent)).collect();
    let line = |pid: u64| -> Vec<u64> {
        std::iter::successors(parents.get(&pid).copied(), |pid| parents.get(pid).copied())
            .take(DEEPEST)
            .take_while(|pid| *pid > 1)
            .collect()
    };
    let mut found: Vec<_> = named
        .iter()
        .map(|(pid, agent)| (*pid, *agent, line(*pid)))
        .filter(|(pid, _, line)| {
            !line.iter().any(|p| *p == daemon || named.contains_key(p)) && in_terminal(*pid)
        })
        .collect();
    for (pid, _, line) in &mut found {
        // A terminal can start it without a shell between.
        line.insert(0, *pid);
    }
    found.sort_by_key(|(pid, ..)| *pid);
    found
}

/// Which of Hyprland's windows each of a kitty's `held` is, by kitty's number: `pairs` as far as they were known. `before` and
/// `after` are its windows as Hyprland listed them right before and after kitty was asked: only what stayed the same
/// tells anything.
///
/// Nothing is guessed. A pair is sure where each has one window; where both say of theirs that it has the focus and call
/// it the same; where a title is on one window alone on both sides; and where only one is left on both.
fn pair(pairs: &mut BTreeMap<u64, Address>, held: &[Held], before: &[&Window], after: &[&Window]) {
    pairs.retain(|id, address| {
        held.iter().any(|h| h.id == *id) && after.iter().any(|w| w.address == *address)
    });
    let same: Vec<&Window> = after
        .iter()
        .copied()
        .filter(|w| {
            let was = before.iter().find(|b| b.address == w.address);
            was.is_some_and(|b| b.title == w.title && b.has_focus() == w.has_focus())
        })
        .collect();
    if let ([one], [window]) = (held, after) {
        *pairs = BTreeMap::from([(one.id, window.address)]);
        return;
    }
    let focused = held.iter().find(|h| h.focused);
    if let (Some(one), Some(window)) = (focused, same.iter().find(|w| w.has_focus()))
        && one.title == window.title
    {
        pairs.retain(|_, address| *address != window.address);
        pairs.insert(one.id, window.address);
    }
    for one in held {
        let alike = held.iter().filter(|h| h.title == one.title).count();
        let mut titled = after.iter().filter(|w| w.title == one.title);
        if let (1, Some(window), None) = (alike, titled.next(), titled.next())
            && same.iter().any(|w| w.address == window.address)
            && !pairs.contains_key(&one.id)
            && !pairs.values().any(|address| *address == window.address)
        {
            pairs.insert(one.id, window.address);
        }
    }
    let mut left = held.iter().filter(|h| !pairs.contains_key(&h.id));
    let mut free = after
        .iter()
        .filter(|w| !pairs.values().any(|address| *address == w.address));
    if let (true, Some(one), None, Some(window), None) = (
        held.len() == after.len(),
        left.next(),
        left.next(),
        free.next(),
        free.next(),
    ) {
        pairs.insert(one.id, window.address);
    }
}

/// The way to an agent's pane.
#[derive(Debug, Clone, Copy)]
pub struct Way {
    kitty: i64,
    window: u64,
    pane: u64,
}

/// By the agent's process.
pub type Ways = HashMap<u64, Way>;

impl Way {
    /// Has the pane show, once its window has the focus: kitty would ask for that itself, which looks as if it wanted
    /// attention.
    pub fn take(self) -> Result<(), String> {
        const WITHIN: Duration = Duration::from_millis(1500);
        const LOOK: Duration = Duration::from_millis(40);

        let kitty = Kitty::of_process(self.kitty).ok_or("its terminal is gone")?;
        let until = Instant::now() + WITHIN;
        loop {
            let held = kitty.held()?;
            let window = held.iter().find(|h| h.id == self.window);
            let window = window.ok_or("its window is gone")?;
            let pane = window.panes.iter().find(|p| p.id == self.pane);
            if pane.ok_or("it is gone")?.front {
                return Ok(());
            }
            if window.focused {
                kitty.bring(self.pane)?;
                // They see it now.
                ring(Bell::Windows);
                return Ok(());
            }
            if Instant::now() >= until {
                return Err("its window didn't get the focus".into());
            }
            thread::sleep(LOOK);
        }
    }
}

/// An agent as it is told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Shown {
    pid: u64,
    agent: &'static str,
    name: &'static str,
    stands: Stands,
    /// Something of its own runs in the background, however it stands itself.
    background: bool,
    window: Option<Address>,
    workspace: Option<i64>,
    front: bool,
    alone: bool,
}

/// The workspace of a window, also of one that was hidden from it or closed there.
fn home(window: &Window) -> Option<i64> {
    let workspace = &window.workspace;
    let from = workspace.hidden_from().or(workspace.closing_from());
    from.or(Some(workspace.id).filter(|id| *id > 0))
}

/// The workspace that all `windows` are on.
fn shared(windows: &[&Window]) -> Option<i64> {
    let first = home(windows.first()?)?;
    let all = windows.iter().all(|w| home(w) == Some(first));
    all.then_some(first)
}

/// Whether the person sees `window` with the focus. On an empty workspace of another screen no window has it, and the
/// last one still says so.
fn is_seen(window: &Window, monitors: &[Monitor]) -> bool {
    let on = monitors.iter().filter(|m| m.focused && m.on && !m.disabled);
    let mut shown = on.flat_map(|m| [&m.active_workspace, &m.special_workspace]);
    window.has_focus() && shown.any(|w| !w.name.is_empty() && w.name == window.workspace.name)
}

/// A look at the desktop.
struct Look {
    before: Vec<Window>,
    after: Vec<Window>,
    monitors: Vec<Monitor>,
    /// What each kitty that has an agent in it told, by its process; `None` for one that didn't answer.
    kitties: HashMap<i64, Option<Vec<Held>>>,
    /// How Claude Code's own list has them, by process; `None` if it wasn't asked.
    claude: Option<HashMap<u64, Says>>,
    /// Whose own turn was over before any of that was asked.
    over: Over,
    /// What was said by then for terminals that keep no reports.
    elsewhere: Elsewhere,
}

impl Look {
    /// The windows of the terminal that an agent runs in: the nearest program in its `line` that has any.
    fn terminal(&self, line: &[u64]) -> Option<(i64, Vec<&Window>)> {
        terminal(&self.after, line)
    }
}

fn terminal<'a>(windows: &'a [Window], line: &[u64]) -> Option<(i64, Vec<&'a Window>)> {
    line.iter().find_map(|pid| {
        let pid = i64::try_from(*pid).ok()?;
        let its = windows.iter().filter(|w| w.mapped && w.pid == pid);
        let its: Vec<&Window> = its.collect();
        (!its.is_empty()).then_some((pid, its))
    })
}

/// The pane of `held` that an agent runs in, and its window.
fn pane<'a>(held: &'a [Held], line: &[u64]) -> Option<(&'a Held, &'a Told)> {
    held.iter().find_map(|window| {
        let pane = window.panes.iter().find(|p| line.contains(&p.root))?;
        Some((window, pane))
    })
}

#[derive(Default)]
struct Coders {
    all: Vec<Coder>,
    /// By the kitty's process.
    pairs: HashMap<i64, BTreeMap<u64, Address>>,
    /// Words of [`Over`] that no longer hold, as the agent stands otherwise since.
    past: Vec<(Id, Word)>,
    /// Those that went on after [`Else::Broke`] without a word.
    mended: Vec<Id>,
}

impl Coders {
    /// Takes over which agents run now.
    fn are(&mut self, found: Vec<(Id, &'static Agent, Vec<u64>)>) {
        let mut before = std::mem::take(&mut self.all);
        for (id, agent, line) in found {
            let known = before.iter().position(|c| c.id == id && c.agent == agent);
            let known = known.map(|at| before.swap_remove(at));
            self.all.push(match known {
                Some(known) => Coder { line, ..known },
                None => Coder {
                    id,
                    agent,
                    line,
                    course: Course::NEW,
                    background: false,
                    rests: false,
                    word: 0,
                    word_read: 0,
                    speaks: false,
                    in_kitty: false,
                    silent: 0,
                },
            });
        }
    }

    fn is_in_kitty(&self, id: Id) -> bool {
        (self.all.iter()).any(|coder| coder.id == id && coder.in_kitty)
    }

    /// Forgets the words that no longer hold, unless there is a newer one, and those of agents that ended.
    fn tidy(&mut self) {
        let past = std::mem::take(&mut self.past);
        let runs = |id: &Id| self.all.iter().any(|coder| coder.id == *id);
        over()
            .0
            .retain(|id, word| runs(id) && !past.contains(&(*id, *word)));
        let mended = std::mem::take(&mut self.mended);
        // One that has just started may have said something before it was found.
        elsewhere().retain(|id, said| {
            let gone_on = *said == Else::Broke && mended.contains(id);
            !gone_on && processes::started(id.0) == Some(id.1)
        });
    }

    /// What is to be shown after this look, and the ways there.
    fn see(&mut self, look: &Look) -> (Vec<Shown>, Ways) {
        for (pid, held) in &look.kitties {
            let of = |all: &'_ [Window]| -> Vec<Window> {
                let its = all.iter().filter(|w| w.mapped && w.pid == *pid);
                its.cloned().collect()
            };
            if let Some(held) = held {
                let (before, after) = (of(&look.before), of(&look.after));
                let (before, after): (Vec<&Window>, Vec<&Window>) =
                    (before.iter().collect(), after.iter().collect());
                pair(self.pairs.entry(*pid).or_default(), held, &before, &after);
            }
        }
        self.pairs.retain(|pid, _| look.kitties.contains_key(pid));

        let lines: Vec<Vec<u64>> = self.all.iter().map(|c| c.line.clone()).collect();
        let (mut shown, mut ways) = (Vec::new(), Ways::new());
        for coder in &mut self.all {
            let Some((terminal, windows)) = look.terminal(&coder.line) else {
                coder.course = Course::NEW;
                continue;
            };
            let asked = look.kitties.get(&terminal);
            let held = asked.and_then(Option::as_ref);
            let place = held.and_then(|held| pane(held, &coder.line));
            let paired = place.and_then(|(one, _)| self.pairs.get(&terminal)?.get(&one.id));
            let window = match (paired, &windows[..]) {
                (Some(address), _) => windows.iter().find(|w| w.address == *address).copied(),
                // Its panes aren't told, but there is only one window.
                (None, [one]) if held.is_none() => Some(*one),
                _ => None,
            };
            let front = place.is_none_or(|(_, pane)| pane.front);
            let seen = front && window.is_some_and(|w| is_seen(w, &look.monitors));

            // Two agents in one pane, one of them stopped: only the other one speaks.
            let speaks = place.filter(|(_, pane)| pane.programs.contains(&coder.id.0));
            let told = speaks.and_then(|(_, pane)| says(coder.agent.id, &pane.reports));
            let whole = speaks.and_then(|(_, pane)| {
                let its = |r: &&Report| r.app == coder.agent.id && r.id.is_empty();
                pane.reports.iter().find(its)
            });
            let told = match whole {
                Some(whole) => {
                    coder.rests = matches!(&*whole.state, "done" | "error" | "idle");
                    told
                }
                None if coder.rests && told == Some(Says::Working) => {
                    let waited = coder.course.stands == Stands::Waits;
                    waited.then_some(Says::Idle)
                }
                None => told,
            };
            let parts =
                speaks.is_some_and(|(_, pane)| has_background(coder.agent.id, &pane.reports));
            coder.in_kitty = asked.is_some();
            let other = look.elsewhere.get(&coder.id).copied();
            let other = other.filter(|_| !coder.in_kitty);
            let told = match (coder.agent.id, other) {
                (opencode::ID, Some(Else::Goes)) => Some(Says::Working),
                (opencode::ID, Some(Else::Waits)) => Some(Says::Blocked),
                (opencode::ID, Some(Else::Rests)) => Some(Says::Idle),
                _ => told,
            };
            let word = look.over.get(&coder.id).copied();
            // In a terminal that keeps no reports.
            let listed = look.claude.as_ref().and_then(|list| list.get(&coder.id.0));
            let listed = listed.filter(|_| coder.agent.id == claude_code::ID && !coder.speaks);
            let unanswered = asked.is_some_and(Option::is_none);
            // Its own turn is over, whatever it says of the whole.
            let answered = match (coder.agent.id, told.or(listed.copied())) {
                (_, None | Some(Says::Blocked)) => None,
                (opencode::ID, _) => word,
                // Nothing else runs in the background: then it says itself when it is over. Without that, another hook of
                // the person's that has the turn go on would look like its end.
                (_, Some(Says::Working)) if parts || listed.is_some() => word,
                _ => {
                    self.past.extend(word.map(|word| (coder.id, word)));
                    None
                }
            };
            let told = match answered {
                Some(word) => {
                    if word.number != coder.word {
                        // Another answer, though it may have worked too short for a look.
                        coder.word = word.number;
                        coder.course = coder.course.next(Some(Says::Working), seen);
                    }
                    coder.course.read |= word.number == coder.word_read;
                    Some(if word.failed { Says::Error } else { Says::Done })
                }
                None => told,
            };
            // What its list doesn't tell. One that works again without a word, after it had come to rest, has gone on.
            let mut broke = coder.agent.id == claude_code::ID && other == Some(Else::Broke);
            if broke
                && listed == Some(&Says::Working)
                && coder.course.stands == Stands::Failed
                && !coder.background
            {
                self.mended.push(coder.id);
                broke = false;
            }
            coder.speaks |= told.is_some() && listed.is_none();
            if listed.is_some() || coder.speaks && !unanswered {
                let more = answered.is_some_and(|word| word.more || listed.is_some())
                    || broke && listed == Some(&Says::Working);
                coder.background = parts || more;
            }
            coder.silent = if unanswered { coder.silent + 1 } else { 0 };
            coder.course = if unanswered {
                // Only the first few times: it may be busy.
                match coder.silent < SILENT {
                    true => coder.course,
                    false => Course::NEW,
                }
            } else if coder.speaks {
                coder.course.next(told, seen)
            } else if coder.agent.id == claude_code::ID {
                match &look.claude {
                    Some(list) => match list.get(&coder.id.0) {
                        Some(says) if broke && *says != Says::Blocked => {
                            coder.course.next(Some(Says::Error), seen)
                        }
                        Some(says) => coder.course.next(told.or(Some(*says)), seen),
                        None => Course::NEW,
                    },
                    None if broke
                        && !matches!(coder.course.stands, Stands::Unknown | Stands::Waits) =>
                    {
                        coder.course.next(Some(Says::Error), seen)
                    }
                    // It isn't asked with every look, but may be read by now.
                    None if coder.course.stands == Stands::Done => coder.course.next(None, seen),
                    None => coder.course,
                }
            } else {
                Course::NEW
            };
            if let (Some(word), true) = (answered, coder.course.read) {
                coder.word_read = word.number;
            }

            if let Some((one, pane)) = place {
                let way = Way {
                    kitty: terminal,
                    window: one.id,
                    pane: pane.id,
                };
                ways.insert(coder.id.0, way);
            }
            let workspace = match window {
                Some(_) => None,
                None => shared(&windows),
            };
            if window.is_none() && workspace.is_none() {
                continue;
            }
            let agents = |pane: &Told| lines.iter().any(|line| line.contains(&pane.root));
            shown.push(Shown {
                pid: coder.id.0,
                agent: coder.agent.id,
                name: coder.agent.name,
                stands: coder.course.stands,
                background: coder.background && coder.course.stands != Stands::Unknown,
                window: window.map(|w| w.address),
                workspace,
                front,
                alone: place.is_some_and(|(one, _)| one.panes.iter().all(agents)),
            });
        }
        (shown, ways)
    }
}

/// How Claude Code's own list has the sessions that run, for terminals that keep no reports. Of what it prints only the
/// process and `status` are taken.
fn claude() -> Option<HashMap<u64, Says>> {
    let paths = Paths::user().ok()?;
    let agent = Agent::find(claude_code::ID)?;
    if agents::is_off(&paths, agent).ok()? {
        return None;
    }
    let mut child = terminal::plainly(&terminal::find(&paths, agent)?)
        .args(["agents", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let (sender, read) = mpsc::channel();
    thread::spawn(move || {
        let mut text = String::new();
        let done = std::io::Read::read_to_string(&mut out, &mut text);
        let _ = sender.send(done.map(|_| text));
    });
    let text = read.recv_timeout(ANSWERS);
    if text.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    Some(listed(&text.ok()?.ok()?))
}

fn listed(text: &str) -> HashMap<u64, Says> {
    let list: Vec<Value> = serde_json::from_str(text).unwrap_or_default();
    let one = |session: &Value| {
        let says = match session["status"].as_str()? {
            "busy" => Says::Working,
            "waiting" => Says::Blocked,
            "idle" => Says::Rests,
            _ => return None,
        };
        Some((session["pid"].as_u64()?, says))
    };
    list.iter().filter_map(one).collect()
}

/// Who hears that it is to be looked again.
static RING: OnceLock<Sender<Bell>> = OnceLock::new();

/// Why it is looked again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bell {
    /// A title changed: a program may have started. Some do that ten times a second.
    Title,
    /// The windows or the focus are others.
    Windows,
    /// An agent said something for terminals that keep no reports. Claude Code is asked for its list then.
    Elsewhere(Id),
}

impl Bell {
    fn of(event: &Event) -> Option<Bell> {
        match event {
            Event::WindowTitle { .. } => Some(Bell::Title),
            Event::WindowOpened { .. }
            | Event::WindowClosed { .. }
            | Event::WindowFocused { .. }
            | Event::WindowMoved { .. }
            | Event::WorkspaceFocused { .. } => Some(Bell::Windows),
            _ => None,
        }
    }
}

/// Follows them for as long as the daemon runs.
pub fn start(connection: &Connection, hyprland: &Instance, locked: &Locked) -> std::io::Result<()> {
    // The person had switched on what skyarch's package has for everybody now.
    match Paths::user().and_then(|paths| turns::take_back(&paths)) {
        Ok(false) => {}
        Ok(true) => println!("took skyarch's hooks out of the settings of Claude Code"),
        Err(e) => eprintln!("skyarch's hooks stay in the settings of Claude Code: {e}"),
    }
    let (ring, bells) = mpsc::channel();
    let _ = RING.set(ring.clone());
    let events = hyprland.clone();
    thread::Builder::new()
        .name("coders' windows".into())
        .spawn(move || listen(&events, &ring))?;
    let watch = Watch {
        connection: connection.clone(),
        hyprland: hyprland.clone(),
        locked: locked.clone(),
        coders: Coders::default(),
        asked: None,
        again: 0,
        scanned: 0,
    };
    thread::Builder::new()
        .name("coders".into())
        .spawn(move || watch.run(&bells))?;
    Ok(())
}

fn listen(hyprland: &Instance, ring: &Sender<Bell>) {
    loop {
        if let Ok(events) = EventStream::connect(hyprland) {
            for event in events {
                let Ok(event) = event else { break };
                if let Some(bell) = Bell::of(&event)
                    && ring.send(bell).is_err()
                {
                    return;
                }
            }
        }
        thread::sleep(Duration::from_secs(1));
    }
}

struct Watch {
    connection: Connection,
    hyprland: Instance,
    locked: Locked,
    coders: Coders,
    /// When Claude Code was last asked for its list.
    asked: Option<Instant>,
    /// With how many of the next looks it is asked, whenever that was: its list has it a moment after the hook began.
    again: u32,
    /// How many looks ago the processes were gone through.
    scanned: u32,
}

impl Watch {
    fn run(mut self, bells: &Receiver<Bell>) {
        let mut scan = true;
        loop {
            let looked = Instant::now();
            let dark = self.look(scan);
            scan = false;
            // Until something is to be done: with nobody there to be told of, for as long as nothing happens.
            let mut due = match (self.coders.all.is_empty(), dark) {
                (true, _) => None,
                (false, true) => Some(looked + DARK),
                (false, false) => Some(looked + EVERY),
            };
            loop {
                let bell = match due {
                    None => bells.recv().map_err(|_| RecvTimeoutError::Disconnected),
                    Some(due) => bells.recv_timeout(due.saturating_duration_since(Instant::now())),
                };
                if let Ok(Bell::Elsewhere(id)) = bell {
                    if self.coders.is_in_kitty(id) {
                        continue;
                    }
                    self.again = 2;
                }
                let soon = match bell {
                    Ok(Bell::Windows | Bell::Elsewhere(_)) if !dark => Instant::now() + SETTLES,
                    Ok(_) if dark && !self.coders.all.is_empty() => continue,
                    // Not more often than it is asked anyway.
                    Ok(_) => (Instant::now() + SETTLES).max(looked + EVERY),
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                scan = true;
                due = Some(due.map_or(soon, |due| due.min(soon)));
            }
        }
    }

    /// Looks, and tells what is new. True where nobody could see it, and so nothing was asked.
    fn look(&mut self, scan: bool) -> bool {
        if self.locked.since().is_some() {
            return true;
        }
        self.scanned += 1;
        if scan || self.scanned >= SCAN {
            self.scanned = 0;
            let daemon = u64::from(std::process::id());
            let found = find(&processes::all(), daemon, processes::has_terminal);
            let started = found.into_iter().filter_map(|(pid, agent, line)| {
                Some(((pid, processes::started(pid)?), agent, line))
            });
            self.coders.are(started.collect());
        } else {
            let runs = |coder: &Coder| processes::started(coder.id.0) == Some(coder.id.1);
            self.coders.all.retain(runs);
        }
        if self.coders.all.is_empty() {
            self.coders.pairs.clear();
            self.tell(&[], Ways::new());
            return false;
        }
        let (Ok(monitors), Ok(before)) = (self.hyprland.monitors(), self.hyprland.windows()) else {
            return false;
        };
        if !monitors.iter().any(|m| m.on && !m.disabled) {
            return true;
        }
        let terminals: HashSet<i64> = (self.coders.all.iter())
            .filter_map(|coder| Some(terminal(&before, &coder.line)?.0))
            .collect();
        let over = over().0.clone();
        let elsewhere = elsewhere().clone();
        let kitties: HashMap<i64, Option<Vec<Held>>> = terminals
            .into_iter()
            .filter_map(|pid| Some((pid, Kitty::of_process(pid)?.held().ok())))
            .collect();
        let claude = self.claude(&kitties, &before).then(claude);
        let Ok(after) = self.hyprland.windows() else {
            return false;
        };
        let look = Look {
            before,
            after,
            monitors,
            kitties,
            // Asked and no answer: nothing is known of any.
            claude: claude.map(Option::unwrap_or_default),
            over,
            elsewhere,
        };
        let (shown, ways) = self.coders.see(&look);
        self.coders.tidy();
        self.tell(&shown, ways);
        false
    }

    /// Whether Claude Code is to be asked itself now, as one runs whose terminal doesn't have it say how it stands.
    /// While one waits and the person is in its window, they may answer any moment: then with every look.
    fn claude(&mut self, kitties: &HashMap<i64, Option<Vec<Held>>>, windows: &[Window]) -> bool {
        let reports = |held: &Vec<Held>, coder: &Coder| {
            let pane = pane(held, &coder.line);
            pane.is_some_and(|(_, pane)| says(coder.agent.id, &pane.reports).is_some())
        };
        let silent = |coder: &Coder| {
            let mut told = kitties.values().flatten();
            let speaks = coder.speaks || told.any(|held| reports(held, coder));
            coder.agent.id == claude_code::ID && !speaks
        };
        let answers = |coder: &Coder| {
            let its = terminal(windows, &coder.line);
            let there = its.is_some_and(|(_, its)| its.iter().any(|w| w.has_focus()));
            coder.course.stands == Stands::Waits && !coder.in_kitty && there
        };
        let due = self.again > 0 || self.asked.is_none_or(|at| at.elapsed() >= ASKS);
        self.again = self.again.saturating_sub(1);
        let all = &self.coders.all;
        let asks = all.iter().any(|c| silent(c) && (due || answers(c)));
        if asks {
            self.asked = Some(Instant::now());
        }
        asks
    }

    fn tell(&self, shown: &[Shown], ways: Ways) {
        let running = serde_json::to_string(shown).unwrap_or_else(|_| "[]".into());
        if let Err(e) = coders::publish(&self.connection, running, ways) {
            eprintln!("skyarchd: telling how the developer agents stand: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn process(pid: u64, parent: u64, name: &str) -> Process {
        Process {
            pid,
            parent,
            name: name.into(),
            shell: false,
        }
    }

    fn window(address: u64, pid: i64, title: &str, workspace: &str, focus: i64) -> Window {
        let id = workspace.parse::<i64>().unwrap_or(-98);
        serde_json::from_value(json!({
            "address": format!("{address:#x}"), "mapped": true, "hidden": false, "at": [0, 0], "size": [9, 9],
            "workspace": { "id": id, "name": workspace }, "floating": false, "monitor": 0, "class": "kitty",
            "title": title, "initialClass": "kitty", "initialTitle": "kitty", "pid": pid, "xwayland": false,
            "fullscreen": 0, "focusHistoryID": focus,
        }))
        .unwrap()
    }

    fn monitor(workspace: &str, on: bool) -> Monitor {
        serde_json::from_value(json!({
            "id": 0, "name": "ONE", "description": "", "width": 9, "height": 9, "refreshRate": 60.0, "x": 0, "y": 0,
            "scale": 1.0, "transform": 0, "focused": true, "dpmsStatus": on, "disabled": false,
            "activeWorkspace": { "id": 1, "name": workspace },
        }))
        .unwrap()
    }

    fn held(id: u64, title: &str, focused: bool, panes: Vec<Told>) -> Held {
        Held {
            id,
            focused,
            title: title.into(),
            panes,
        }
    }

    /// A pane with a shell `root`, in which `program` runs and reports `state`.
    fn told(id: u64, root: u64, program: u64, app: &str, state: &str, front: bool) -> Told {
        let report = Report {
            app: app.into(),
            id: String::new(),
            state: state.into(),
        };
        Told {
            id,
            root,
            programs: vec![program],
            front,
            reports: Vec::from_iter((!state.is_empty()).then_some(report)),
        }
    }

    fn look(windows: Vec<Window>, kitties: Vec<(i64, Option<Vec<Held>>)>) -> Look {
        Look {
            before: windows.clone(),
            after: windows,
            monitors: vec![monitor("1", true)],
            kitties: kitties.into_iter().collect(),
            claude: None,
            over: Over::new(),
            elsewhere: Elsewhere::new(),
        }
    }

    fn running(all: &[(u64, &str, &[u64])]) -> Coders {
        let mut coders = Coders::default();
        let found = all
            .iter()
            .map(|(pid, id, line)| ((*pid, 1), Agent::find(id).unwrap(), line.to_vec()));
        coders.are(found.collect());
        coders
    }

    #[test]
    fn only_the_persons_main_agents_count() {
        let all = [
            process(1, 0, "systemd"),
            process(5, 1, "skyarchd"),
            process(6, 5, "claude"),
            process(10, 1, "kitty"),
            process(11, 10, "zsh"),
            process(12, 11, "claude"),
            process(13, 12, "zsh"),
            process(14, 13, "codex"),
            process(20, 10, "zsh"),
            process(21, 20, "node"),
            process(22, 21, "codex"),
            process(30, 1, "opencode"),
        ];
        let found = find(&all, 5, |pid| pid != 30);
        let found: Vec<(u64, &str)> = found.iter().map(|(p, a, _)| (*p, a.id)).collect();
        assert_eq!(found, [(12, "claude-code"), (22, "codex")]);
        assert_eq!(find(&all, 5, |_| true)[1].2, [22, 21, 20, 10]);
    }

    #[test]
    fn an_agent_speaks_for_itself_and_its_parts_only_where_it_doesnt() {
        let report = |app: &str, id: &str, state: &str| Report {
            app: app.into(),
            id: id.into(),
            state: state.into(),
        };
        let all = [
            report("codex", "", "working"),
            report("claude-code", "sub", "blocked"),
            report("claude-code", "", "done"),
        ];
        assert_eq!(says("claude-code", &all), Some(Says::Done));
        assert_eq!(says("claude-code", &all[..2]), Some(Says::Blocked));
        assert_eq!(says("pi", &all), None);
        // One that a later version of the protocol has.
        assert_eq!(says("pi", &[report("pi", "", "paused")]), None);
    }

    #[test]
    fn what_runs_in_the_background_is_told_beside_how_it_stands() {
        let mut coders = running(&[(12, "claude-code", &[11, 10])]);
        let mut see = |whole: &str, part: Option<&str>| {
            let mut pane = told(1, 11, 12, "claude-code", whole, true);
            pane.reports.extend(part.map(|state| Report {
                app: "claude-code".into(),
                id: "a1".into(),
                state: state.into(),
            }));
            let kitty = vec![(10, Some(vec![held(1, "x", false, vec![pane])]))];
            let shown = coders
                .see(&look(vec![window(0xa, 10, "x", "1", 3)], kitty))
                .0;
            (shown[0].stands, shown[0].background)
        };
        assert_eq!(see("working", None), (Stands::Works, false));
        // Its turn may be over or not: nothing tells.
        assert_eq!(see("working", Some("working")), (Stands::Works, true));
        assert_eq!(see("done", Some("working")), (Stands::Done, true));
        assert_eq!(see("idle", Some("done")), (Stands::Ready, false));

        // OpenCode has a part for the main session too.
        let part = Report {
            app: "opencode".into(),
            id: "ses_1".into(),
            state: "working".into(),
        };
        assert!(!has_background("opencode", &[part]));
    }

    #[test]
    fn its_own_turn_is_over_though_something_goes_on() {
        let mut coders = running(&[(12, "claude-code", &[11, 10])]);
        let mut see = |whole: &str, part: bool, over: Option<u64>, focus: i64| {
            let mut pane = told(1, 11, 12, "claude-code", whole, true);
            pane.reports.extend(part.then(|| Report {
                app: "claude-code".into(),
                id: "a1".into(),
                state: "working".into(),
            }));
            let kitty = vec![(10, Some(vec![held(1, "x", false, vec![pane])]))];
            let mut look = look(vec![window(0xa, 10, "x", "1", focus)], kitty);
            look.over = over
                .map(|number| ((12, 1), word(number, false, false)))
                .into_iter()
                .collect();
            let shown = coders.see(&look).0;
            let past = std::mem::take(&mut coders.past);
            (shown[0].stands, shown[0].background, past.len())
        };
        assert_eq!(see("working", true, None, 3), (Stands::Works, true, 0));
        assert_eq!(see("working", true, Some(1), 3), (Stands::Done, true, 0));
        // The person looks, and goes away again.
        assert_eq!(see("working", true, Some(1), 0), (Stands::Ready, true, 0));
        assert_eq!(see("working", true, Some(1), 3), (Stands::Ready, true, 0));
        // A finished helper wakes it: kitty hears that sooner than the hook tells it.
        assert_eq!(see("working", false, Some(1), 3), (Stands::Works, false, 1));
        assert_eq!(see("working", true, None, 3), (Stands::Works, true, 0));
        assert_eq!(see("working", true, Some(2), 3), (Stands::Done, true, 0));
        // A helper asks the person something. What became of the turn holds on, and is news still.
        assert_eq!(see("blocked", true, Some(2), 3), (Stands::Waits, true, 0));
        assert_eq!(see("working", true, Some(2), 3), (Stands::Done, true, 0));
        // Another hook has the turn go on, with nothing in the background.
        assert_eq!(see("working", false, Some(3), 3), (Stands::Works, false, 1));
    }

    fn word(number: u64, failed: bool, more: bool) -> Word {
        Word {
            number,
            failed,
            more,
        }
    }

    #[test]
    fn a_word_is_of_one_answer() {
        let mut over = (Over::new(), 0);
        let id = (12, 1);
        let mut hear = |agent, said| {
            let heard = hear(&mut over, agent, id, said);
            (heard, over.0.get(&id).copied())
        };
        assert_eq!(hear(claude_code::ID, "something"), (false, None));
        assert_eq!(hear(claude_code::ID, "over").1, Some(word(1, false, false)));
        // It went on without a word.
        assert_eq!(hear(claude_code::ID, "over").1, Some(word(2, false, false)));
        assert_eq!(hear(claude_code::ID, "on"), (true, None));
        // What else runs is no answer.
        assert_eq!(
            hear(opencode::ID, "over-more").1,
            Some(word(3, false, true))
        );
        assert_eq!(hear(opencode::ID, "over").1, Some(word(3, false, false)));
        assert_eq!(
            hear(opencode::ID, "failed-more").1,
            Some(word(4, true, true))
        );
        assert_eq!(hear(opencode::ID, "on"), (true, None));
        assert_eq!(hear(opencode::ID, "over").1, Some(word(5, false, false)));
    }

    #[test]
    fn opencode_tells_of_its_turn_beside_its_reports() {
        let mut coders = running(&[(12, "opencode", &[11, 10])]);
        let mut see = |whole: &str, over: Option<Word>, looks: bool| {
            let pane = told(1, 11, 12, "opencode", whole, true);
            let kitty = vec![(10, Some(vec![held(1, "x", false, vec![pane])]))];
            let focus = if looks { 0 } else { 3 };
            let mut look = look(vec![window(0xa, 10, "x", "1", focus)], kitty);
            look.over = over.map(|word| ((12, 1), word)).into_iter().collect();
            let shown = coders.see(&look).0;
            (shown[0].stands, shown[0].background)
        };
        assert_eq!(see("idle", None, false), (Stands::Ready, false));
        assert_eq!(see("working", None, false), (Stands::Works, false));
        // Its helper works on. A command in the background isn't in its reports.
        let (more, end) = (word(1, false, true), word(1, false, false));
        assert_eq!(see("working", Some(more), false), (Stands::Done, true));
        assert_eq!(see("idle", Some(more), false), (Stands::Done, true));
        assert_eq!(see("idle", Some(more), true), (Stands::Ready, true));
        assert_eq!(see("idle", Some(more), false), (Stands::Ready, true));
        // The helper asks for something, and gets it: the answer is still read.
        assert_eq!(see("blocked", Some(more), false), (Stands::Waits, false));
        assert_eq!(see("working", Some(more), false), (Stands::Ready, true));
        assert_eq!(see("idle", Some(end), false), (Stands::Ready, false));
        // It goes on, and ends unread.
        assert_eq!(see("working", None, false), (Stands::Works, false));
        let next = word(2, false, false);
        assert_eq!(see("idle", Some(next), false), (Stands::Done, false));
        assert_eq!(see("idle", Some(next), true), (Stands::Ready, false));
        // An error stays also when it was seen.
        let wrong = word(3, true, true);
        assert_eq!(see("working", Some(wrong), true), (Stands::Failed, true));
        assert_eq!(
            see("idle", Some(word(3, true, false)), true),
            (Stands::Failed, false)
        );
        // They stopped it: nothing to read.
        assert_eq!(see("idle", None, false), (Stands::Ready, false));
    }

    #[test]
    fn claude_code_tells_of_its_turn_in_any_terminal() {
        let mut coders = running(&[(12, "claude-code", &[11, 10])]);
        let mut see = |says: Option<Says>, over: Option<Word>, looks: bool| {
            let focus = if looks { 0 } else { 3 };
            let mut look = look(vec![window(0xa, 10, "x", "1", focus)], Vec::new());
            look.claude = says.map(|says| HashMap::from([(12, says)]));
            look.over = over.map(|word| ((12, 1), word)).into_iter().collect();
            let shown = coders.see(&look).0;
            (shown[0].stands, shown[0].background)
        };
        let over = Some(word(1, false, false));
        assert_eq!(
            see(Some(Says::Working), None, false),
            (Stands::Works, false)
        );
        assert_eq!(see(Some(Says::Working), over, false), (Stands::Done, true));
        // It isn't asked with every look.
        assert_eq!(see(None, over, false), (Stands::Done, true));
        assert_eq!(see(None, over, true), (Stands::Ready, true));
        assert_eq!(see(Some(Says::Working), over, false), (Stands::Ready, true));
        assert_eq!(see(Some(Says::Rests), over, false), (Stands::Ready, false));
        assert_eq!(
            see(Some(Says::Blocked), None, false),
            (Stands::Waits, false)
        );
    }

    #[test]
    fn what_was_read_stays_read_while_and_after_the_background_works() {
        let mut coders = running(&[(12, "claude-code", &[11, 10])]);
        // What the whole and the part say, the word that the turn is over, and whether the person looks.
        let mut see = |whole: &str, part: &str, over: Option<u64>, looks: bool| {
            let mut pane = told(1, 11, 12, "claude-code", whole, true);
            pane.reports.extend((!part.is_empty()).then(|| Report {
                app: "claude-code".into(),
                id: "a1".into(),
                state: part.into(),
            }));
            let kitty = vec![(10, Some(vec![held(1, "x", false, vec![pane])]))];
            let focus = if looks { 0 } else { 3 };
            let mut look = look(vec![window(0xa, 10, "x", "1", focus)], kitty);
            look.over = over
                .map(|number| ((12, 1), word(number, false, false)))
                .into_iter()
                .collect();
            let shown = coders.see(&look).0;
            (shown[0].stands, shown[0].background)
        };
        let (works, waits) = ((Stands::Works, true), (Stands::Waits, true));
        let (unread, read) = ((Stands::Done, true), (Stands::Ready, true));
        let quiet = |stands| (stands, false);

        // It came while they looked. The person ends the helper: no turn, and nothing new to read.
        assert_eq!(see("working", "working", None, true), works);
        assert_eq!(see("working", "working", Some(1), true), read);
        assert_eq!(see("done", "", Some(1), false), quiet(Stands::Ready));

        // Read later; then a helper wakes it, and its answer is new.
        assert_eq!(see("working", "working", None, false), works);
        assert_eq!(see("working", "working", Some(2), false), unread);
        assert_eq!(see("working", "working", Some(2), true), read);
        assert_eq!(see("working", "working", Some(2), false), read);
        assert_eq!(see("working", "", None, false), quiet(Stands::Works));
        assert_eq!(see("done", "", Some(3), false), quiet(Stands::Done));
        assert_eq!(see("done", "", None, true), quiet(Stands::Ready));

        // The same with another helper left, and a turn too short for a look between.
        assert_eq!(see("working", "working", Some(4), true), read);
        assert_eq!(see("working", "working", Some(5), false), unread);

        // Without the switch. kitty takes the "done" away as they look, and later what is left.
        assert_eq!(see("working", "", None, false), quiet(Stands::Works));
        assert_eq!(see("done", "working", None, false), unread);
        assert_eq!(see("", "working", None, true), read);
        assert_eq!(see("", "working", None, false), read);
        assert_eq!(see("", "blocked", None, false).0, waits.0);
        assert_eq!(see("", "working", None, false), read);
        assert_eq!(see("", "", None, false), quiet(Stands::Ready));
        assert_eq!(see("idle", "working", None, false), read);

        // What needs the person is above all that.
        assert_eq!(see("blocked", "working", Some(6), false), waits);
        assert_eq!(see("error", "working", None, true).0, Stands::Failed);
        assert_eq!(see("", "working", None, true).0, Stands::Failed);
    }

    #[test]
    fn an_answer_is_unread_until_it_is_seen() {
        let go = |course: Course, says, seen| course.next(says, seen);
        let works = go(Course::NEW, Some(Says::Working), false);
        assert_eq!(works.stands, Stands::Works);
        let done = go(works, Some(Says::Done), false);
        assert_eq!(done.stands, Stands::Done);
        assert_eq!(go(done, Some(Says::Done), false).stands, Stands::Done);
        // kitty takes it away as the agent uses the window too: that isn't the person.
        assert_eq!(go(done, None, false).stands, Stands::Done);
        let read = go(done, Some(Says::Done), true);
        assert_eq!(read.stands, Stands::Ready);
        assert_eq!(go(read, Some(Says::Done), false).stands, Stands::Ready);
        assert_eq!(go(read, None, false).stands, Stands::Ready);
        let again = go(go(read, Some(Says::Working), true), Some(Says::Done), false);
        assert_eq!(again.stands, Stands::Done);
        // It came while they looked.
        assert_eq!(go(works, Some(Says::Done), true).stands, Stands::Ready);
    }

    #[test]
    fn an_error_stays_and_what_was_put_aside_is_unknown() {
        let failed = Course::NEW.next(Some(Says::Error), true);
        assert_eq!(failed.stands, Stands::Failed);
        assert_eq!(failed.next(None, true).stands, Stands::Failed);
        assert_eq!(failed.next(Some(Says::Idle), true).stands, Stands::Ready);
        let waits = Course::NEW.next(Some(Says::Blocked), true);
        assert_eq!(waits.stands, Stands::Waits);
        assert_eq!(waits.next(None, false).stands, Stands::Unknown);
        assert_eq!(Course::NEW.next(None, false).stands, Stands::Unknown);
    }

    #[test]
    fn one_that_only_rests_is_done_after_work() {
        let rests = |course: Course, seen| course.next(Some(Says::Rests), seen);
        assert_eq!(rests(Course::NEW, false).stands, Stands::Ready);
        let done = rests(Course::NEW.next(Some(Says::Working), false), false);
        assert_eq!(done.stands, Stands::Done);
        assert_eq!(rests(done, false).stands, Stands::Done);
        assert_eq!(rests(rests(done, true), false).stands, Stands::Ready);
    }

    #[test]
    fn windows_are_paired_only_for_sure() {
        fn all(
            pairs: &mut BTreeMap<u64, Address>,
            held: &[Held],
            before: &[Window],
            after: &[Window],
        ) -> Vec<(u64, u64)> {
            let (before, after): (Vec<_>, Vec<_>) =
                (before.iter().collect(), after.iter().collect());
            pair(pairs, held, &before, &after);
            pairs.iter().map(|(id, address)| (*id, address.0)).collect()
        }
        let of = |titles: [&str; 2], focused: Option<u64>| {
            [1, 2].map(|id| held(id, titles[id as usize - 1], focused == Some(id), vec![]))
        };
        let two = |a: &str, b: &str, focus: i64| {
            [
                window(0xa, 7, a, "1", focus),
                window(0xb, 7, b, "2", 1 - focus),
            ]
        };
        let new = BTreeMap::new;
        let same = two("x", "x", 5);
        // Alike, and nobody is there.
        assert_eq!(all(&mut new(), &of(["x", "x"], None), &same, &same), []);
        // The one with the focus, and so the other one too; which is remembered.
        let first = two("x", "x", 0);
        let mut pairs = new();
        let sure = [(1, 0xa), (2, 0xb)];
        assert_eq!(
            all(&mut pairs, &of(["x", "x"], Some(1)), &first, &first),
            sure
        );
        assert_eq!(all(&mut pairs, &of(["x", "x"], None), &same, &same), sure);
        // The focus moved while it was asked.
        let moved = two("x", "x", 1);
        assert_eq!(
            all(&mut new(), &of(["x", "x"], Some(1)), &first, &moved),
            []
        );
        // What has the focus is called something else there.
        assert_eq!(
            all(&mut new(), &of(["y", "x"], Some(1)), &first, &first)[..],
            []
        );
        // By their titles.
        let named = two("y", "x", 5);
        assert_eq!(
            all(&mut new(), &of(["x", "y"], None), &named, &named),
            [(1, 0xb), (2, 0xa)]
        );
        // One of them closed.
        assert_eq!(
            all(&mut pairs, &of(["x", "x"], None)[1..], &same, &same[1..]),
            [(2, 0xb)]
        );
    }

    #[test]
    fn what_is_shown_names_the_window_or_says_that_it_isnt_known() {
        let mut coders = running(&[(12, "claude-code", &[11, 10]), (22, "codex", &[21, 10])]);
        let windows = |second: &str| {
            vec![
                window(0xa, 10, "x", "1", 4),
                window(0xb, 10, "x", second, 5),
            ]
        };
        let kitty = |focus| {
            let one = told(1, 11, 12, "claude-code", "blocked", true);
            let two = told(2, 21, 22, "codex", "done", true);
            let bare = told(3, 31, 31, "", "", false);
            vec![(
                10,
                Some(vec![
                    held(1, "x", focus, vec![one]),
                    held(2, "x", false, vec![two, bare]),
                ]),
            )]
        };
        // Both on workspace 1: at least that is known.
        let (shown, _) = coders.see(&look(windows("1"), kitty(false)));
        assert_eq!((shown[0].window, shown[0].workspace), (None, Some(1)));
        assert_eq!(shown[0].stands, Stands::Waits);
        let (shown, _) = coders.see(&look(windows("special:hidden-1-5"), kitty(false)));
        assert_eq!(shown.len(), 2);
        let (shown, _) = coders.see(&look(windows("2"), kitty(false)));
        assert!(shown.is_empty(), "either may be the one");
        // Once the person was there.
        let mut there = windows("2");
        there[0].focus_history_id = 0;
        let (shown, ways) = coders.see(&look(there, kitty(true)));
        assert_eq!(shown[0].window, Some(Address(0xa)));
        assert_eq!(shown[1].window, Some(Address(0xb)));
        assert_eq!((shown[0].alone, shown[1].alone), (true, false));
        assert_eq!((ways[&12].pane, ways[&22].window), (1, 2));
        let (shown, _) = coders.see(&look(windows("2"), kitty(false)));
        assert_eq!(shown[1].window, Some(Address(0xb)), "it is remembered");
    }

    #[test]
    fn done_is_read_with_its_pane_in_front_on_a_screen_that_is_on() {
        let see = |front: bool, focus: i64, workspace: &str, on: bool| {
            let mut coders = running(&[(12, "claude-code", &[11, 10])]);
            let pane = told(1, 11, 12, "claude-code", "done", front);
            let windows = vec![window(0xa, 10, "x", workspace, focus)];
            let mut look = look(
                windows,
                vec![(10, Some(vec![held(1, "x", true, vec![pane])]))],
            );
            look.monitors = vec![monitor("1", on)];
            coders.see(&look).0[0].stands
        };
        assert_eq!(see(true, 0, "1", true), Stands::Ready);
        assert_eq!(see(false, 0, "1", true), Stands::Done);
        assert_eq!(see(true, 1, "1", true), Stands::Done);
        // The last one that had the focus, on a workspace they left.
        assert_eq!(see(true, 0, "2", true), Stands::Done);
        assert_eq!(see(true, 0, "1", false), Stands::Done);
        // They went to an empty workspace of the other screen.
        let mut away = monitor("1", true);
        away.focused = false;
        let mut other = monitor("5", true);
        other.id = 1;
        assert!(!is_seen(&window(0xa, 10, "x", "1", 0), &[away, other]));
    }

    #[test]
    fn a_terminal_that_is_busy_for_a_moment_changes_nothing() {
        let mut coders = running(&[(12, "pi", &[11, 10])]);
        let windows = || vec![window(0xa, 10, "x", "1", 3)];
        let pane = told(1, 11, 12, "pi", "working", true);
        let kitty = vec![(10, Some(vec![held(1, "x", false, vec![pane])]))];
        coders.see(&look(windows(), kitty));
        let stands =
            |coders: &mut Coders| coders.see(&look(windows(), vec![(10, None)])).0[0].stands;
        assert_eq!(stands(&mut coders), Stands::Works);
        assert_eq!(stands(&mut coders), Stands::Works);
        assert_eq!(stands(&mut coders), Stands::Unknown);
    }

    #[test]
    fn in_another_terminal_claude_is_asked_and_the_others_only_run() {
        let mut coders = running(&[(12, "claude-code", &[11, 10]), (22, "codex", &[21, 20])]);
        let windows = vec![window(0xa, 10, "x", "1", 3), window(0xb, 20, "y", "1", 4)];
        let mut stands = |list: Option<&str>| {
            let mut look = look(windows.clone(), vec![]);
            look.claude = list.map(listed);
            let shown = coders.see(&look).0;
            assert!(shown.iter().all(|s| s.window.is_some() && !s.alone));
            [shown[0].stands, shown[1].stands]
        };
        let busy =
            r#"[{"pid":12,"status":"busy","name":"hunter2","cwd":"/x"},{"kind":"background"}]"#;
        assert_eq!(stands(Some(busy)), [Stands::Works, Stands::Unknown]);
        assert_eq!(stands(None), [Stands::Works, Stands::Unknown]);
        let idle = busy.replace("busy", "idle");
        assert_eq!(stands(Some(&idle))[0], Stands::Done);
        assert_eq!(stands(None)[0], Stands::Done);
        assert_eq!(stands(Some("no such command"))[0], Stands::Unknown);
    }

    /// Every word, for an agent in a kitty: what is shown is what the present words alone make of it.
    #[test]
    fn in_kitty_what_is_said_for_other_terminals_changes_nothing() {
        let all = [Else::Goes, Else::Waits, Else::Rests, Else::Broke];
        for agent in ["claude-code", "opencode", "codex", "pi", "antigravity"] {
            for other in all {
                let mut with = running(&[(12, agent, &[11, 10])]);
                let mut without = running(&[(12, agent, &[11, 10])]);
                let part = |state: &str| Report {
                    app: agent.into(),
                    id: "a1".into(),
                    state: state.into(),
                };
                // What it reports of the whole and of a part, its word, whether kitty answers and the person looks.
                let course = [
                    ("", "", None, true, false),
                    ("idle", "", None, true, false),
                    ("working", "", None, true, false),
                    ("blocked", "", None, true, false),
                    ("working", "working", None, true, false),
                    (
                        "working",
                        "working",
                        Some(word(1, false, true)),
                        true,
                        false,
                    ),
                    (
                        "working",
                        "working",
                        Some(word(1, false, true)),
                        false,
                        false,
                    ),
                    ("working", "", None, true, false),
                    ("done", "", Some(word(2, false, false)), true, false),
                    ("done", "", None, true, true),
                    ("", "", None, true, false),
                    ("error", "", Some(word(3, true, false)), true, false),
                    ("", "", None, false, false),
                    ("", "", None, false, false),
                    ("", "", None, false, false),
                ];
                for (step, (whole, half, over, answers, looks)) in course.into_iter().enumerate() {
                    let see = |coders: &mut Coders, said: Option<Else>| {
                        let mut pane = told(1, 11, 12, agent, whole, true);
                        let half = Some(half).filter(|half| !half.is_empty());
                        pane.reports.extend(half.map(part));
                        let held = answers.then(|| vec![held(1, "x", false, vec![pane])]);
                        let focus = if looks { 0 } else { 3 };
                        let mut look =
                            look(vec![window(0xa, 10, "x", "1", focus)], vec![(10, held)]);
                        // Until it has said something Claude Code is asked for its list in kitty too.
                        look.claude = (step == 0).then(|| HashMap::from([(12, Says::Working)]));
                        look.over = over.map(|word| ((12, 1), word)).into_iter().collect();
                        look.elsewhere = said.map(|said| ((12, 1), said)).into_iter().collect();
                        let shown = coders.see(&look).0;
                        assert!(coders.mended.is_empty() && coders.is_in_kitty((12, 1)));
                        (shown, std::mem::take(&mut coders.past))
                    };
                    let (said, not) = (see(&mut with, Some(other)), see(&mut without, None));
                    assert_eq!(said, not, "{agent}, {other:?}, step {step}");
                }
            }
        }
    }

    /// Two agents in a terminal without reports, as VS Code's: one window, and a shell between.
    fn elsewhere_as(
        agent: &str,
    ) -> impl FnMut(Option<Else>, Option<Word>, Option<Says>, bool) -> (Stands, bool) {
        let mut coders = running(&[(12, agent, &[11, 10])]);
        move |said, over, listed, looks| {
            let focus = if looks { 0 } else { 3 };
            let mut look = look(vec![window(0xa, 10, "x", "1", focus)], Vec::new());
            look.claude = listed.map(|says| HashMap::from([(12, says)]));
            look.over = over.map(|word| ((12, 1), word)).into_iter().collect();
            look.elsewhere = said.map(|said| ((12, 1), said)).into_iter().collect();
            let shown = coders.see(&look).0;
            assert_eq!(shown[0].window, Some(Address(0xa)));
            (shown[0].stands, shown[0].background)
        }
    }

    #[test]
    fn opencode_tells_all_of_it_where_no_reports_are_kept() {
        let mut see = elsewhere_as("opencode");
        let mut see = |said, over, looks| see(said, over, None, looks);
        let (goes, waits, rests) = (Some(Else::Goes), Some(Else::Waits), Some(Else::Rests));
        // One that has no plugin, or an older one that hasn't said anything.
        assert_eq!(see(None, None, false), (Stands::Unknown, false));
        assert_eq!(see(rests, None, false), (Stands::Ready, false));
        assert_eq!(see(goes, None, false), (Stands::Works, false));
        assert_eq!(see(waits, None, false), (Stands::Waits, false));
        assert_eq!(
            see(waits, None, true),
            (Stands::Waits, false),
            "seen is no answer"
        );
        assert_eq!(see(goes, None, false), (Stands::Works, false));
        // Its answer is there and a helper works on, which asks for something.
        let (more, end) = (Some(word(1, false, true)), Some(word(1, false, false)));
        assert_eq!(see(goes, more, false), (Stands::Done, true));
        assert_eq!(see(waits, more, false), (Stands::Waits, false));
        assert_eq!(see(goes, more, false), (Stands::Done, true));
        assert_eq!(see(goes, end, true), (Stands::Ready, false));
        assert_eq!(see(goes, end, false), (Stands::Ready, false));
        // An error stays; stopped by the person there is nothing to read.
        assert_eq!(see(goes, None, false), (Stands::Works, false));
        assert_eq!(
            see(goes, Some(word(2, true, false)), true),
            (Stands::Failed, false)
        );
        assert_eq!(
            see(goes, Some(word(2, true, false)), false),
            (Stands::Failed, false)
        );
        assert_eq!(see(goes, None, false), (Stands::Works, false));
        assert_eq!(see(waits, None, false), (Stands::Waits, false));
        assert_eq!(see(rests, None, false), (Stands::Ready, false));
    }

    #[test]
    fn whether_claude_code_waits_only_its_list_says() {
        let mut see = elsewhere_as("claude-code");
        let mut see = |said, listed| see(said, None, listed, false).0;
        assert_eq!(see(None, Some(Says::Working)), Stands::Works);
        // It isn't even kept.
        assert_eq!(see(Some(Else::Waits), None), Stands::Works);
        assert_eq!(see(None, Some(Says::Blocked)), Stands::Waits);
        assert_eq!(see(None, None), Stands::Waits);
        // Allowed, and declined.
        assert_eq!(see(None, Some(Says::Working)), Stands::Works);
        assert_eq!(see(None, Some(Says::Blocked)), Stands::Waits);
        assert_eq!(see(Some(Else::Goes), Some(Says::Rests)), Stands::Done);
    }

    #[test]
    fn claude_code_tells_of_an_error_in_any_terminal() {
        let mut see = elsewhere_as("claude-code");
        let mut see = |said, listed| see(said, None, listed, false);
        let (goes, broke) = (Some(Else::Goes), Some(Else::Broke));
        // Not in the list, as one that has its settings elsewhere: nothing is known of it.
        assert_eq!(see(broke, Some(Says::Rests)), (Stands::Failed, false));
        assert_eq!(see(goes, Some(Says::Working)), (Stands::Works, false));
        // The hook is heard before the list is asked.
        assert_eq!(see(broke, None), (Stands::Failed, false));
        assert_eq!(see(broke, Some(Says::Rests)), (Stands::Failed, false));
        assert_eq!(see(broke, None), (Stands::Failed, false));
        // A helper of it works on, and asks for something.
        assert_eq!(see(goes, Some(Says::Working)), (Stands::Works, false));
        assert_eq!(see(broke, Some(Says::Working)), (Stands::Failed, true));
        assert_eq!(see(broke, Some(Says::Blocked)).0, Stands::Waits);
        assert_eq!(see(broke, Some(Says::Working)), (Stands::Failed, true));
        assert_eq!(see(broke, Some(Says::Rests)), (Stands::Failed, false));
    }

    #[test]
    fn claude_code_that_goes_on_by_itself_after_an_error_works() {
        let mut coders = running(&[(12, "claude-code", &[11, 10])]);
        let mut see = |said: Option<Else>, listed| {
            let mut look = look(vec![window(0xa, 10, "x", "1", 3)], Vec::new());
            look.claude = Some(HashMap::from([(12, listed)]));
            look.elsewhere = said.map(|said| ((12, 1), said)).into_iter().collect();
            let stands = coders.see(&look).0[0].stands;
            (stands, std::mem::take(&mut coders.mended).len())
        };
        assert_eq!(see(None, Says::Working), (Stands::Works, 0));
        assert_eq!(see(Some(Else::Broke), Says::Rests), (Stands::Failed, 0));
        assert_eq!(see(Some(Else::Broke), Says::Working), (Stands::Works, 1));
        assert_eq!(see(None, Says::Rests), (Stands::Done, 0));
    }

    #[test]
    fn a_terminal_with_several_windows_is_shown_where_all_are_on_one_workspace() {
        // VS Code: one process, whichever window the terminal is in.
        let mut coders = running(&[(12, "opencode", &[11, 10])]);
        let mut see = |second: &str| {
            let windows = vec![
                window(0xa, 10, "a", "1", 0),
                window(0xb, 10, "b", second, 1),
            ];
            let mut look = look(windows, Vec::new());
            look.elsewhere = Elsewhere::from([((12, 1), Else::Waits)]);
            let shown = coders.see(&look).0;
            shown.first().map(|s| (s.window, s.workspace, s.stands))
        };
        assert_eq!(see("1"), Some((None, Some(1), Stands::Waits)));
        assert_eq!(see("2"), None);
    }

    #[test]
    fn a_word_for_other_terminals_holds_until_the_next() {
        for word in skyarch_models::turns::WORDS {
            assert!(Else::of(word).is_some(), "{word}");
        }
        assert_eq!(Else::of("waits"), Some(Else::Waits));
        for word in ["on", "over", "over-more", "failed", "failed-more", "goes"] {
            assert_eq!(Else::of(word), Some(Else::Goes), "{word}");
        }
        assert_eq!(Else::of("something"), None);
        // Those of the own turn stay what they were.
        let mut over = (Over::new(), 0);
        for word in ["waits", "goes", "rests", "broke"] {
            assert!(!hear(&mut over, claude_code::ID, (12, 1), word));
        }
        assert_eq!(over, (Over::new(), 0));
    }

    #[test]
    fn a_process_that_took_over_a_number_is_another_agent() {
        let mut coders = running(&[(12, "pi", &[11, 10])]);
        coders.all[0].course = Course::NEW.next(Some(Says::Error), false);
        let pi = Agent::find("pi").unwrap();
        coders.are(vec![((12, 1), pi, vec![9])]);
        assert_eq!(coders.all[0].course.stands, Stands::Failed);
        assert_eq!(coders.all[0].line, [9]);
        coders.are(vec![((12, 2), pi, vec![9])]);
        assert_eq!(coders.all[0].course, Course::NEW);
    }

    #[test]
    fn what_is_told_holds_no_words() {
        let shown = Shown {
            pid: 12,
            agent: "codex",
            name: "Codex",
            stands: Stands::Done,
            background: false,
            window: Some(Address(0xa)),
            workspace: None,
            front: true,
            alone: false,
        };
        assert_eq!(
            serde_json::to_value(&shown).unwrap(),
            json!({ "pid": 12, "agent": "codex", "name": "Codex", "stands": "done", "background": false,
                    "window": "0xa", "workspace": null, "front": true, "alone": false })
        );
    }
}
