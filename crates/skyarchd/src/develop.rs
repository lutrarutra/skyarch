//! Handing programming over: the system agent writes no code. It starts the person's developer agent
//! ([`skyarch_models::terminal`]) in a terminal they see, with a folder and a task, and hears how it stands.
//!
//! Starting it is like a command in the terminal: judged as one, and with one card, which names the program, the
//! folder and the task. From there on it is the person's: it asks its own questions, by their settings, in its
//! terminal, and it ends neither with the request nor with the daemon. What it starts can't use skyarch itself
//! ([`crate::commands::is_a_commands`]), which the next daemon knows too ([`remember`]).
//!
//! A wish about skyarch itself goes the same way, to the source of the installed version (docs/own-builds.md), which
//! is fetched if it isn't there, with the skill for it as the first words. That agent may ask for one thing of the
//! daemon: the card on which the person says whether their own build is used ([`may_ask`]). `develop` and `development`
//! tell of such a one when a build is ready and what the person answered.
//!
//! So does a wish for icons for the apps, to the drafts of icons with the guide for it (`skyarch_draw::guide`). What is
//! drawn is a draft, which the person takes in the settings.
//!
//! How it stands comes from the agent, or from whether its terminal still changes (`skyarch terminal`). `develop`
//! waits for the first that isn't work, and `development` for the next.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use skyarch_apps::{Apps, coding};
use skyarch_draw::guide;
use skyarch_models::Paths;
use skyarch_models::agents::{AGENTS, Agent};
use skyarch_models::terminal::{self, Developer, Found};
use skyarch_own::source::Source;
use skyarch_own::{Build, Places, Wish, build};
use skyarch_skills::SkillKind;
use skyarch_tools::Action;
use skyarch_tools::control::{self, Call, Choice, Question};
use skyarch_tools::terminal::{Develop, Ended, News, Order, Stands};

use crate::agent::{changes_agreed, refused, shut_menus};
use crate::approvals::Asking;
use crate::audit::Peer;
use crate::audited;
use crate::away::KeepsGoing;
use crate::card;
use crate::chats::Stopped;
use crate::commands::{self, Link};
use crate::granted;
use crate::harness::probe;
use crate::packages::BUILD_TOOLS;
use crate::policy::{Effect, Tier};
use crate::processes;
use crate::questions;
use crate::repeats::{self, Deed};
use crate::seat::{Held, Taken};
use crate::settled::visible;
use crate::software::{away, fact};

/// The longest task, which is to be read on a card.
pub const LONGEST: usize = 6000;
/// How long a call waits for news, in minutes.
const MINUTES: u32 = 60;
const LOOK: Duration = Duration::from_millis(200);
/// How often it is looked for a new build.
const LOOK_FOR_BUILDS: Duration = Duration::from_secs(1);
/// How long the person's yes to their own build may wait for the chat to say so, before all is started anew.
const SAYS_SO_WITHIN: Duration = Duration::from_secs(30);
/// How long a program may take to say its version.
const SAYS_WITHIN: Duration = Duration::from_secs(8);

/// A developer agent that was handed a task.
#[derive(Debug)]
struct Work {
    chat: Option<String>,
    /// Its name, and the folder as the person knows it.
    name: String,
    folder: String,
    /// It draws icons.
    icons: bool,
    /// It writes a skill of this kind.
    skill: Option<SkillKind>,
    /// The process of its terminal.
    terminal: u32,
    at: Mutex<At>,
    changed: Condvar,
}

/// How it stands.
#[derive(Debug)]
struct At {
    stands: Stands,
    /// How it ended; `None` in it: its window was closed.
    ended: Option<Option<Ended>>,
    /// The system agent doesn't know of it.
    news: bool,
    /// For one that works on skyarch itself.
    yours: Option<Yours>,
    /// The request that waits for news of it.
    heard_by: Option<u32>,
}

/// How it stands with the person's own build.
#[derive(Debug)]
struct Yours {
    places: Places,
    /// The builds that were there before, or that were told of.
    had: HashSet<String>,
    looked: Option<Instant>,
    /// It was told that the agent stopped without a build, to say what it will do.
    talked: bool,
    /// The build that is ready, and what is in it.
    ready: Option<Build>,
    /// What the person said to the card, and whether that was told.
    answer: Option<(Said, bool)>,
}

/// What came of the card for the person's own build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    /// Yes: it starts now.
    Now,
    /// Yes: it starts when they log in again.
    AtLogin,
    No,
    /// Nobody answered.
    Nothing,
}

impl Said {
    fn state(self) -> &'static str {
        match self {
            Said::Now => "used_now",
            Said::AtLogin => "used_at_login",
            Said::No => "declined",
            Said::Nothing => "unanswered",
        }
    }
}

impl Yours {
    fn new(places: Places) -> Yours {
        let had = places.builds().into_iter().map(|build| build.id).collect();
        Yours {
            places,
            had,
            looked: None,
            talked: false,
            ready: None,
            answer: None,
        }
    }

    /// Looks for a build that wasn't there.
    fn look(&mut self) {
        if self.looked.is_some_and(|at| at.elapsed() < LOOK_FOR_BUILDS) {
            return;
        }
        self.looked = Some(Instant::now());
        let new = self
            .places
            .ready()
            .filter(|build| !self.had.contains(&build.id));
        if new.is_some() {
            self.ready = new;
        }
    }
}

impl At {
    fn new(yours: Option<Yours>) -> At {
        At {
            stands: Stands::Works,
            ended: None,
            news: false,
            yours,
            heard_by: None,
        }
    }

    /// How it stands, in a word.
    fn state(&self) -> &'static str {
        match &self.ended {
            Some(Some(ended)) if ended.failed.is_some() => "not_started",
            Some(Some(_)) => "ended",
            Some(None) => "closed",
            None => match self.stands {
                Stands::Works => "works",
                Stands::Finished => "finished",
                Stands::Waits => "waits",
                Stands::Failed => "failed",
                Stands::Quiet => "quiet",
            },
        }
    }

    /// The next that is to be told: that it no longer works, if that is news.
    fn next(&mut self) -> Option<&'static str> {
        let over = self.ended.is_some();
        let stopped = over || self.stands != Stands::Works;
        if let Some(yours) = &mut self.yours {
            if let Some((said, told @ false)) = &mut yours.answer {
                *told = true;
                // It ends what was to say of the build.
                yours.had.extend(yours.ready.take().map(|build| build.id));
                return Some(said.state());
            }
            // Built again and again while it is made right: what counts is that it stops with one.
            if stopped && !over {
                yours.look();
                if let Some(build) = &yours.ready
                    && yours.had.insert(build.id.clone())
                {
                    self.news = false;
                    return Some("ready");
                }
                // It says what it will do, then works for long, with pauses in which only its build runs.
                let asks = matches!(self.stands, Stands::Waits | Stands::Failed);
                if self.news && !asks {
                    self.news = false;
                    let first = !std::mem::replace(&mut yours.talked, true);
                    return first.then_some("talks");
                }
            }
        }
        (std::mem::take(&mut self.news) && stopped).then(|| self.state())
    }
}

/// A terminal with a developer agent in it, as the next daemon finds it too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Terminal {
    pid: u32,
    /// When it started, as another process may have the number later.
    started: u64,
    /// It works on skyarch itself.
    yours: bool,
}

impl Terminal {
    fn is_there(&self) -> bool {
        processes::started(self.pid.into()) == Some(self.started)
    }
}

static TERMINALS: Mutex<Vec<Terminal>> = Mutex::new(Vec::new());

fn open_terminals() -> MutexGuard<'static, Vec<Terminal>> {
    TERMINALS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where the open ones are written down, for as long as the person is logged in.
fn written_down() -> Option<PathBuf> {
    Some(control::socket_path()?.with_file_name("coding-terminals"))
}

/// Those that an earlier daemon opened: it may have been started anew for the very build that one made.
pub fn remember() {
    let read = written_down().and_then(|file| fs::read(file).ok());
    let open: Vec<Terminal> = read
        .and_then(|read| serde_json::from_slice(&read).ok())
        .unwrap_or_default();
    open_terminals().extend(open.into_iter().filter(Terminal::is_there));
}

fn note_terminal(pid: u32, yours: bool) -> Result<(), String> {
    let started = processes::started(pid.into()).ok_or("the terminal has closed")?;
    let mut open = open_terminals();
    open.retain(Terminal::is_there);
    open.push(Terminal {
        pid,
        started,
        yours,
    });
    let file = written_down().ok_or("XDG_RUNTIME_DIR is not set")?;
    let new = file.with_extension("new");
    fs::write(&new, json!(*open).to_string())
        .and_then(|()| fs::rename(&new, &file))
        .map_err(|e| format!("can't note the terminal: {e}"))
}

/// The processes of the terminals that developer agents are in.
pub fn terminals() -> Vec<u32> {
    let mut open = open_terminals();
    open.retain(Terminal::is_there);
    open.iter().map(|terminal| terminal.pid).collect()
}

/// Whether the process `pid`, which is an agent's command, may ask for `call` all the same: below the terminal of a
/// developer agent that works on skyarch itself, or of one that the person started for that and let use the desktop, and only for the card for the person's own build. They answer it by hand,
/// and what a command does never counts as that.
pub fn may_ask(pid: u32, call: &Call) -> bool {
    matches!(call, Call::OwnBuild { .. })
        && (yours_above(pid).is_some() || granted::is_for_skyarch(pid))
}

/// The terminal of a developer agent for skyarch itself that the process `pid` is below.
fn yours_above(pid: u32) -> Option<u32> {
    let mut open = open_terminals().clone();
    open.retain(|terminal| terminal.yours && terminal.is_there());
    open.iter()
        .map(|terminal| terminal.pid)
        .find(|terminal| processes::descends(pid.into(), (*terminal).into()))
}

/// Tells the chat whose developer agent the process `pid` is of what the person `said` to the card for their own build.
/// Where all is started anew for it, which ends the request, this waits until the request has said so.
pub fn answered(held: &mut Taken<'_>, pid: u32, said: Said) {
    let Some(terminal) = yours_above(pid) else {
        return;
    };
    let work = works()
        .iter()
        .rev()
        .find(|w| w.terminal == terminal)
        .cloned();
    let Some(work) = work else {
        return;
    };
    let heard_by = work.at().heard_by;
    work.change(|at| {
        if let Some(yours) = &mut at.yours {
            yours.answer = Some((said, false));
        }
    });
    let chats = held.agent.running().clone();
    if let Some(request) = heard_by.filter(|_| said == Said::Now) {
        held.away(|| {
            let until = Instant::now() + SAYS_SO_WITHIN;
            let runs = || {
                chats
                    .snapshot()
                    .iter()
                    .any(|c| c.request == request && c.state.running())
            };
            while runs() && Instant::now() < until {
                std::thread::sleep(LOOK);
            }
        });
    }
}

/// What came of the developer agent of `chat` that nobody heard yet: for the start of its next request.
pub fn unheard(chat: Option<&str>) -> Option<String> {
    let work = last(chat)?;
    let mut at = work.at();
    let state = at.next()?;
    Some(told(&work.record(&at, state)))
}

/// What the system agent is to know of the person's own features after an update, and whether it is to offer to have
/// them carried over: once for each version. Nothing starts by itself.
pub fn left_behind() -> Option<String> {
    let places = Places::user()?;
    let left = places.left_behind()?;
    let offers = !left.offered && places.note_offered().is_ok();
    Some(left_said(&left, offers))
}

fn left_said(left: &skyarch_own::LeftBehind, offers: bool) -> String {
    let names: Vec<String> = left.changes.iter().map(|name| visible(name)).collect();
    let about = format!(
        "skyarch was updated to {}, and what the user had made their own in it isn't in use since: {}. A developer agent \
         can carry it over: develop with skyarch true.",
        visible(&left.version),
        names.join("; ")
    );
    match offers {
        true => format!(
            "{about} When what they ask for now is done, offer that in one sentence. Start it only after their yes."
        ),
        false => format!("{about} They know: speak of it only if they do."),
    }
}

impl Work {
    fn at(&self) -> MutexGuard<'_, At> {
        self.at.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, change: impl FnOnce(&mut At)) {
        let mut at = self.at();
        change(&mut at);
        at.news = true;
        self.changed.notify_all();
    }

    /// Hears from its terminal until that is over.
    fn follow(self: &Arc<Work>, link: Link) {
        let work = self.clone();
        std::thread::spawn(move || {
            loop {
                match link.news() {
                    Some(News::Stands(stands)) => work.change(|at| at.stands = stands),
                    Some(News::Ended(ended)) => {
                        work.change(|at| at.ended = Some(Some(ended)));
                        break;
                    }
                    Some(News::Goes { .. }) => {}
                    None => {
                        work.change(|at| at.ended = Some(None));
                        break;
                    }
                }
            }
        });
    }

    /// Waits until it no longer works, and that is news. `None` at the end of the time, or once nobody waits.
    fn wait(&self, time: Duration, over: &dyn Fn() -> bool) -> Option<Value> {
        let until = Instant::now() + time;
        let mut at = self.at();
        loop {
            if let Some(state) = at.next() {
                return Some(self.record(&at, state));
            }
            if over() || Instant::now() >= until {
                return None;
            }
            at = self
                .changed
                .wait_timeout(at, LOOK)
                .map(|(at, _)| at)
                .unwrap_or_else(|e| e.into_inner().0);
        }
    }

    fn record(&self, at: &At, state: &str) -> Value {
        let yours = at.yours.as_ref();
        json!({
            "name": self.name,
            "folder": self.folder,
            "state": state,
            "yours": yours.is_some(),
            "icons": self.icons,
            "skill": self.skill,
            "changes": yours.and_then(|y| y.ready.as_ref()).map(|build| {
                build.changes.iter().map(|change| visible(&change.name)).collect::<Vec<_>>()
            }),
            "code": at.ended.iter().flatten().find_map(|ended| ended.code),
            "why": at.ended.iter().flatten().find_map(|ended| ended.failed.clone()),
        })
    }
}

fn works() -> MutexGuard<'static, Vec<Arc<Work>>> {
    static WORKS: Mutex<Vec<Arc<Work>>> = Mutex::new(Vec::new());
    WORKS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The one of `chat` that was handed a task last.
fn last(chat: Option<&str>) -> Option<Arc<Work>> {
    let works = works();
    works
        .iter()
        .rev()
        .find(|w| w.chat.as_deref() == chat)
        .cloned()
}

/// The version of `found` for people. An installation of the person's is asked, once for each file it is.
pub fn version(found: &Found) -> Option<String> {
    if let Some(known) = known_version(found) {
        return known;
    }
    let mut command = terminal::plainly(found);
    command.arg("--version");
    let said = probe::run_within(command, found.agent.name, SAYS_WITHIN).ok();
    let version = said.and_then(|said| read_version(&said.output));
    asked().insert(this_file(found), version.clone());
    version
}

type Asked = HashMap<(PathBuf, Option<SystemTime>), Option<String>>;

fn asked() -> MutexGuard<'static, Asked> {
    static ASKED: OnceLock<Mutex<Asked>> = OnceLock::new();
    ASKED
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

fn this_file(found: &Found) -> (PathBuf, Option<SystemTime>) {
    let changed = fs::metadata(&found.program).and_then(|m| m.modified()).ok();
    (found.program.clone(), changed)
}

/// The same without starting anything: `None` where it wasn't asked yet.
fn known_version(found: &Found) -> Option<Option<String>> {
    if !found.own {
        let programs = skyarch_models::install::programs(found.agent).ok()?;
        let within = found.program.strip_prefix(programs).ok()?;
        return Some(within.iter().next()?.to_str().map(str::to_owned));
    }
    asked().get(&this_file(found)).cloned()
}

/// Asks the person's own installations for their versions, if they weren't yet.
pub fn ask_versions() {
    let harnesses = AGENTS.iter().filter(|agent| agent.is_harness());
    harnesses.filter_map(terminal::persons).for_each(|found| {
        version(&found);
    });
}

/// What the settings show of `agent` in the person's terminal: their own installation, whether skyarch's copy is
/// theirs to use, and which of the two programs for them, if one does.
pub fn in_terminal(paths: &Paths, agent: &'static Agent) -> Value {
    let own = terminal::persons(agent);
    let develops = terminal::developer(paths, &terminal::developers(paths));
    let develops = develops
        .ok()
        .flatten()
        .filter(|found| found.agent.id == agent.id);
    json!({
        "own": own.map(|found| json!({
            "program": found.program,
            "version": known_version(&found).flatten(),
        })),
        "shared": terminal::is_shared(paths, agent).unwrap_or(true),
        "copy": terminal::copy(paths, agent).is_some(),
        "desktop": terminal::takes_desktop(agent),
        "develops": develops.map(|found| if found.own { "own" } else { "copy" }),
    })
}
/// The version in what a program says to `--version`.
fn read_version(said: &str) -> Option<String> {
    let mut words = said
        .split_whitespace()
        .map(|word| word.trim_start_matches('v'));
    let version = words.find(|word| word.starts_with(|c: char| c.is_ascii_digit()))?;
    let plain = |c: char| c.is_ascii_alphanumeric() || ".-+".contains(c);
    Some(version.chars().take_while(|c| plain(*c)).take(30).collect())
}

/// Whose it is, for people: `your own, 2.1.358`.
pub fn whose(own: bool, version: Option<&str>) -> String {
    let whose = if own { "your own" } else { "skyarch's copy" };
    match version {
        Some(version) => format!("{whose}, {version}"),
        None => whose.into(),
    }
}

/// What a wish about skyarch itself needs beside the wish.
#[derive(Debug, Clone, PartialEq)]
struct Itself {
    /// Where its source is or will be.
    folder: PathBuf,
    /// It has to be fetched.
    fetch: bool,
    /// The first words for the developer agent: the skill that says how it is done.
    first: String,
}

/// How a change to skyarch itself is begun here; why it can't be.
fn skyarch_itself(places: &Places, missing: &[&str]) -> Result<Itself, String> {
    let official = places
        .official()
        .map_err(|e| format!("not done: {e}, so it can't be changed from here"))?;
    if !missing.is_empty() {
        return Err(format!(
            "not started yet: to make a skyarch of their own, the user needs the tools that build it, which this \
             computer lacks ({}). Tell them in one plain sentence that this is a download, once, and comes from Arch \
             Linux. Then install {BUILD_TOOLS}: a card shows them how much it is, and asks for an administrator's \
             password. After that call develop again with the same task.",
            missing.join(", ")
        ));
    }
    let wish = Wish::of(places, &official);
    Ok(Itself {
        first: format!("{} The system agent passes on their wish:", wish.words()),
        folder: wish.folder,
        fetch: wish.fetch,
    })
}

/// A task as it is to be handed over.
#[derive(Debug)]
struct Wanted {
    folder: PathBuf,
    folder_shown: String,
    /// The folder isn't there yet.
    new: bool,
    /// The task is a change to skyarch itself, whose source has to be fetched first where this says so.
    itself: Option<bool>,
    /// The task is to draw icons.
    icons: bool,
    /// The task is to write or change a skill of this kind.
    skill: Option<SkillKind>,
    /// What the system agent said is to be done, which the person reads.
    wish: String,
    /// All that the developer agent is given: before the wish may be skyarch's own words.
    task: String,
    why: String,
}

impl Wanted {
    fn of(
        action: &Action,
        home: Option<PathBuf>,
        itself: impl FnOnce() -> Result<Itself, String>,
    ) -> Result<Wanted, String> {
        let Action::Develop {
            task,
            folder,
            why,
            skyarch,
            icons,
            skill,
        } = action
        else {
            return Err("not a task".into());
        };
        if [*skyarch, *icons, skill.is_some()]
            .iter()
            .filter(|is| **is)
            .count()
            > 1
        {
            return Err(
                "not done: a task is about skyarch itself, about icons or about a skill: one of them".into(),
            );
        }
        let task = task.trim();
        if task.is_empty() {
            return Err("there is no task in it".into());
        }
        if task.chars().count() > LONGEST {
            return Err(format!(
                "not done: a task has at most {LONGEST} characters, as the user is to read it"
            ));
        }
        let home = home
            .filter(|h| h.is_absolute())
            .ok_or("the home folder isn't known")?;
        let home = fs::canonicalize(&home).map_err(|e| format!("the home folder: {e}"))?;
        let wish = task.to_owned();
        let mut fetch = None;
        let (asked, task) = match skyarch {
            _ if skill.is_some() => {
                let kind = skill.unwrap_or(SkillKind::System);
                let folder = skyarch_skills::user_dir(kind).ok_or("the home folder isn't known")?;
                let first = skyarch_skills::guide::words(kind, None);
                (
                    folder,
                    format!("{first} The system agent passes on their wish:\n\n{task}"),
                )
            }
            _ if *icons => {
                let folder = guide::folder().ok_or("the home folder isn't known")?;
                let first = guide::words();
                (
                    folder,
                    format!("{first} The system agent passes on their wish:\n\n{task}"),
                )
            }
            true => {
                let itself = itself()?;
                fetch = Some(itself.fetch);
                (itself.folder, format!("{}\n\n{task}", itself.first))
            }
            false => {
                let folder = folder.as_deref().map(str::trim).unwrap_or_default();
                let folder = match folder.strip_prefix("~/") {
                    Some(rest) => home.join(rest),
                    None => PathBuf::from(folder),
                };
                (folder, task.to_owned())
            }
        };
        if !asked.is_absolute() || asked.components().any(|c| c.as_os_str() == "..") {
            return Err(
                "not done: folder is the project's whole path, such as ~/projects/site; one that isn't there yet \
                 is made"
                    .into(),
            );
        }
        // What the card shows is where it works: links in what is there already are followed.
        let there = asked.ancestors().find(|folder| folder.exists());
        let there = there.ok_or("not done: there is no such folder")?;
        let rest = asked.strip_prefix(there).unwrap_or(Path::new(""));
        let real = fs::canonicalize(there).map_err(|e| format!("not done: the folder: {e}"))?;
        if !real.is_dir() {
            return Err("not done: that is a file, not a folder".into());
        }
        let new = !rest.as_os_str().is_empty();
        let folder = if new { real.join(rest) } else { real };
        if folder.to_str().is_none() {
            return Err("not done: the folder's name can't be shown".into());
        }
        Ok(Wanted {
            folder_shown: commands::short(&folder, &home),
            folder,
            new,
            itself: fetch,
            icons: *icons,
            skill: *skill,
            wish,
            task,
            why: why.trim().to_owned(),
        })
    }

    fn asking(
        &self,
        found: &Found,
        version: Option<&str>,
        why: String,
        request: Option<u32>,
    ) -> Asking {
        let name = found.agent.name;
        let folder = visible(&self.folder_shown);
        let mut facts = vec![
            fact(
                "command",
                false,
                match self.itself {
                    Some(_) => format!(
                        "{name} ({}), with skyarch's instructions for changing it",
                        whose(found.own, version)
                    ),
                    None if self.icons => format!(
                        "{name} ({}), with skyarch's instructions for drawing icons",
                        whose(found.own, version)
                    ),
                    None => match self.skill {
                        Some(kind) => format!(
                            "{name} ({}), with skyarch's instructions for writing a {}",
                            whose(found.own, version),
                            kind.title().to_lowercase()
                        ),
                        None => format!("{name} ({})", whose(found.own, version)),
                    },
                },
            ),
            fact(
                "data",
                false,
                match (self.itself, self.new) {
                    (Some(true), _) => {
                        format!(
                            "In {folder}, where a copy of skyarch's source is fetched to first, about 20 MB"
                        )
                    }
                    (Some(false), _) => format!("In {folder}, your copy of skyarch's source"),
                    (None, true) => format!("In {folder}, a new folder"),
                    (None, false) => format!("In {folder}"),
                },
            ),
            fact(
                "access",
                false,
                format!(
                    "It works with your own sign-in and settings for {name}, and asks its questions in its terminal"
                ),
            ),
        ];
        if self.itself.is_some() {
            facts.push(fact(
                "access",
                false,
                "The skyarch you use stays as it is: what is made is used only after another yes of yours, and you can \
                 always go back"
                    .into(),
            ));
        }
        if self.icons {
            facts.push(fact(
                "access",
                false,
                "Your apps keep their icons: what is drawn is used only when you press Use in Settings, Icons".into(),
            ));
        }
        if self.skill.is_some() {
            facts.push(fact(
                "access",
                false,
                "What it writes stays off until you turn it on in Settings, Skills".into(),
            ));
        }
        if !self.why.is_empty() {
            facts.push(fact(
                "reason",
                false,
                format!("The agent says: {}", visible(&self.why)),
            ));
        }
        let command = visible(&self.wish);
        let detail: Vec<&str> = std::iter::once(command.as_str())
            .chain(facts.iter().map(|f| f.text.as_str()))
            .collect();
        Asking {
            tier: 2,
            action: match self.itself {
                Some(_) => format!("Have {name} change skyarch for you"),
                None if self.icons => format!("Have {name} draw icons for your apps"),
                None => match self.skill {
                    Some(kind) => {
                        format!(
                            "Have {name} write a {} for you",
                            kind.title().to_lowercase()
                        )
                    }
                    None => format!("Have {name} program in a terminal"),
                },
            },
            why,
            detail: detail.join("\n"),
            facts,
            command,
            request,
            ..Asking::default()
        }
    }
}

/// What programs for the person: chosen, the only one, or by their answer, which is kept.
fn developer(held: &mut Taken<'_>, id: &str, gave_up: &AtomicBool) -> Result<Found, Stopped> {
    let paths = Paths::user().map_err(|e| e.to_string())?;
    let (all, one) = held.away(|| {
        let all = terminal::developers(&paths);
        let one = terminal::developer(&paths, &all);
        (all, one)
    });
    if let Some(one) = one.map_err(|e| e.to_string())? {
        return Ok(one);
    }
    if all.is_empty() {
        return Err(
            "not done: no developer agent is installed. The user can get one in Settings, Agents: say so, and don't \
             write the code yourself"
                .into(),
        );
    }
    let question = which(&all, version);
    let answered = questions::put(held, id, std::slice::from_ref(&question), gave_up)?;
    let answer = answered["answers"][0]["chosen"][0]
        .as_str()
        .unwrap_or_default();
    let at = question
        .choices
        .iter()
        .position(|choice| choice.label == answer);
    let Some(found) = at.and_then(|at| all.get(at)) else {
        return Err(
            "not done: the user didn't say which developer agent they want. They can choose one in Settings, Agents"
                .into(),
        );
    };
    let chosen = Developer {
        agent: found.agent.id.to_owned(),
        own: found.own,
    };
    terminal::choose_developer(&paths, Some(chosen)).map_err(|e| e.to_string())?;
    Ok(found.clone())
}

/// The question which of `all` it is to be.
fn which(all: &[Found], version: impl Fn(&Found) -> Option<String>) -> Question {
    let choices = all.iter().take(questions::MAX_CHOICES).map(|found| Choice {
        label: format!(
            "{} ({})",
            found.agent.name,
            whose(found.own, version(found).as_deref())
        ),
        about: String::new(),
    });
    Question {
        question:
            "Which developer agent programs for you? You can change this in Settings, Agents."
                .into(),
        heading: "Developer agent".into(),
        choices: choices.collect(),
        ..Question::default()
    }
}

/// Hands a task over, audited with the agent as actor: judged by the policy, and with the person's approval by hand.
pub fn act(
    held: &mut Taken<'_>,
    apps: &Apps,
    peer: &Peer,
    parent: &str,
    action: &Action,
    effect: Effect,
    gave_up: &AtomicBool,
) -> Result<Value, Stopped> {
    let call = Call::Act {
        action: action.clone(),
    };
    let outcome = audited(held, "agent", peer, &call, Some(parent), |held, id| {
        let unwritten = |e: std::io::Error| format!("cannot write the audit log: {e}");
        let request = held.desktop.serving();
        let chats = held.agent.running().clone();
        let stopping = || request.is_some_and(|asked| chats.stopping(asked));
        Stopped::over(stopping(), gave_up.load(Ordering::SeqCst), false)?;
        held.desktop.in_sight()?;
        changes_agreed(held, apps, id, action, effect, gave_up)?;
        let Held {
            desktop,
            agent,
            audit,
        } = &mut **held;
        let verdict = agent.judge(desktop, apps, action, None).declared(effect);
        audit
            .note(id, "policy", verdict.record())
            .map_err(unwritten)?;
        // Never without somebody to ask, whatever the policy says.
        if verdict.tier == Tier::Refuse || agent.approvals().is_none() {
            return Err(refused(&verdict));
        }
        let home = || std::env::var_os("HOME").map(PathBuf::from);
        let itself = || {
            let places = Places::user().ok_or("the home folder isn't known")?;
            skyarch_itself(&places, &build::to_install())
        };
        let wanted = held.away(|| Wanted::of(action, home(), itself))?;
        let Held {
            desktop,
            agent,
            audit: _,
        } = &mut **held;
        if chats.by_secrets(request, |s| s.certain().are_in(&wanted.task)) {
            return Err(Stopped::from(
                "not done: what was typed into a password field is in the task, and a task is shown",
            ));
        }
        let deed = Deed::of(desktop, agent, apps, action, None);
        if desktop
            .asked_mut()
            .is_some_and(|asked| asked.repeats.knows(&deed))
        {
            return Err(repeats::again());
        }
        let found = developer(held, id, gave_up)?;
        let version = held.away(|| version(&found));
        let asking = wanted.asking(&found, version.as_deref(), verdict.reason(), request);
        let Held { desktop, agent, .. } = &mut **held;
        shut_menus(desktop, agent, action, None, true)?;
        card::agree(
            held,
            id,
            action,
            asking,
            "a developer agent",
            effect,
            &deed,
            gave_up,
        )?;
        // While they were asked it may have been locked, and the folder changed.
        held.desktop.in_sight()?;
        let now = held.away(|| Wanted::of(action, home(), itself))?;
        if now.folder != wanted.folder || now.task != wanted.task || !found.program.exists() {
            return Err(
                "not done: the folder or the developer agent isn't as it was when the user was asked"
                    .into(),
            );
        }
        if let Some(asked) = held.desktop.asked_mut() {
            asked.does(&deed);
        }
        fs::create_dir_all(&wanted.folder).map_err(|e| format!("not done: the folder: {e}"))?;
        if wanted.icons {
            coding::put_guide(&wanted.folder, guide::NAME, guide::GUIDE)
                .map_err(|e| format!("not done: the guide for drawing icons: {e}"))?;
        }
        if let Some(kind) = wanted.skill {
            let (name, text) = skyarch_skills::guide::guide(kind);
            coding::put_guide(&wanted.folder, name, &text)
                .map_err(|e| format!("not done: the guide for writing skills: {e}"))?;
        }
        let yours = match wanted.itself {
            Some(fetch) => Some(source(held, fetch, gave_up)?),
            None => None,
        };
        let mut link = commands::open_link(held, apps, id, (action, effect), gave_up)?;
        Stopped::over(stopping(), gave_up.load(Ordering::SeqCst), false)?;
        let work = Arc::new(Work {
            chat: held.desktop.chat().map(str::to_owned),
            name: found.agent.name.to_owned(),
            folder: visible(&wanted.folder_shown),
            icons: wanted.icons,
            skill: wanted.skill,
            terminal: link.pid(),
            at: Mutex::new(At::new(yours)),
            changed: Condvar::new(),
        });
        note_terminal(link.pid(), wanted.itself.is_some())?;
        link.say(&Order::Develop(Develop {
            agent: found.agent.id.to_owned(),
            name: found.agent.name.to_owned(),
            program: found.program.display().to_string(),
            own: found.own,
            task: wanted.task.clone(),
            folder: wanted.folder.display().to_string(),
            icons: wanted.icons,
        }))
        .map_err(|e| format!("the terminal has closed: {e}"))?;
        work.follow(link);
        {
            let mut works = works();
            // One that has ended is kept while its chat has no other.
            works.retain(|other| other.at().ended.is_none() || other.chat != work.chat);
            works.push(work.clone());
        }
        let started = json!({ "agent": found.agent.id, "own": found.own });
        held.audit.note(id, "started", started).map_err(unwritten)?;
        let minutes = match wanted.itself {
            Some(_) => commands::MOST_MINUTES,
            None => MINUTES,
        };
        hear(held, &work, minutes, gave_up)
    });
    if let Some(asked) = held.desktop.asked_mut() {
        asked.did(&outcome);
    }
    outcome
}

/// Has the source of the installed skyarch ready, with the skills, and what builds there are.
fn source(held: &mut Taken<'_>, fetch: bool, gave_up: &AtomicBool) -> Result<Yours, Stopped> {
    away(held, gave_up, |tell, _| {
        let places = Places::user().ok_or_else(|| "the home folder isn't known".to_owned())?;
        if fetch {
            tell("Getting the source of your skyarch, about 20 MB".into());
        }
        let got = places
            .official()
            .and_then(|official| Source::get(&places, &official));
        got.map_err(|e| {
            format!("not done: {e}. Nothing has changed. It needs the internet, so it may work when asked again later")
        })?;
        Ok::<_, Stopped>(Yours::new(places))
    })
}

/// Waits for news of what this chat's developer agent does (`development`). Without `minutes` it only says how it
/// stands.
pub fn news(
    held: &mut Taken<'_>,
    minutes: Option<u32>,
    gave_up: &AtomicBool,
) -> Result<Value, Stopped> {
    let work = last(held.desktop.chat());
    let work = work.ok_or("no developer agent was started in this chat")?;
    match minutes {
        Some(minutes) => hear(
            held,
            &work,
            minutes.clamp(1, commands::MOST_MINUTES),
            gave_up,
        ),
        None => {
            let mut at = work.at();
            let state = at.next().unwrap_or_else(|| at.state());
            Ok(work.record(&at, state))
        }
    }
}

fn hear(
    held: &mut Taken<'_>,
    work: &Work,
    minutes: u32,
    gave_up: &AtomicBool,
) -> Result<Value, Stopped> {
    let request = held.desktop.serving();
    let chats = held.agent.running().clone();
    let heard = away(held, gave_up, |tell, over| {
        let _going = KeepsGoing::start("A developer agent works");
        let works = {
            let mut at = work.at();
            at.heard_by = request;
            at.stands == Stands::Works
        };
        tell(match works {
            true => format!("{} works in its terminal", work.name),
            false => format!("Listens for news from {}", work.name),
        });
        // The computer may lock meanwhile: it is another program that works.
        chats.aside(request, || {
            work.wait(Duration::from_secs(u64::from(minutes) * 60), over)
        })
    });
    let stopping = request.is_some_and(|asked| chats.stopping(asked));
    // It goes on in its terminal all the same.
    Stopped::over(stopping, gave_up.load(Ordering::SeqCst), true)?;
    Ok(heard.unwrap_or_else(|| {
        let at = work.at();
        work.record(&at, at.state())
    }))
}

/// What the system agent is told of how it stands.
pub fn told(result: &Value) -> String {
    let name = result["name"].as_str().unwrap_or("The developer agent");
    let folder = result["folder"].as_str().unwrap_or("its folder");
    let there = format!("{name} works in {folder}");
    if result["yours"] == true
        && let Some(told) = told_of_yours(result, name)
    {
        return told;
    }
    match result["state"].as_str().unwrap_or_default() {
        "finished" if result["icons"] == true => format!(
            "{name} says that it has finished. What it drew is a draft in Settings, Icons, and the user's apps keep their \
             icons until they press Use there: say so. That is theirs to do, not yours. Its terminal is open for changes."
        ),
        "finished" if result["skill"].is_string() => {
            let kind = SkillKind::ALL
                .into_iter()
                .find(|kind| result["skill"] == kind.to_string());
            let tab = kind.unwrap_or(SkillKind::System).tab();
            format!(
                "{name} says that it has finished. What it wrote is in Settings, Skills, {tab}, and stays off until the \
                 user turns it on there: say so. That is theirs to do, not yours. Its terminal is open for changes."
            )
        }
        "finished" => format!(
            "{name} says that it has finished in {folder}. Its terminal is open, and the user can go on with it \
             there. To see what it said, observe that window."
        ),
        "waits" => format!(
            "{there}, and has asked the user something in its terminal. Tell them: the answer is theirs, not yours. \
             development with minutes waits for what comes next."
        ),
        "quiet" => format!(
            "{there}, and nothing has changed in its terminal for a while: it has finished, or waits for the user, \
             to sign in for example. Observe that window to see which."
        ),
        "failed" => format!(
            "{name} says that it couldn't go on in {folder}. Why is in its terminal: observe that window."
        ),
        "works" => format!("{there}, and isn't finished. development with minutes waits on."),
        "not_started" => format!(
            "{name} couldn't be started: {}",
            result["why"].as_str().unwrap_or("it didn't say why")
        ),
        "closed" => format!(
            "The user closed the terminal of {name}, which may have done a part. Don't start it again unasked."
        ),
        _ => match result["code"].as_i64() {
            Some(0) => format!("{name} was ended in {folder}, by the user or by itself."),
            Some(code) => format!(
                "{name} ended in {folder} with the exit code {code}. Why is in its terminal."
            ),
            None => format!("{name} ended in {folder}. Why is in its terminal."),
        },
    }
}

/// The same of one that works on skyarch itself, where there is more to say.
fn told_of_yours(result: &Value, name: &str) -> Option<String> {
    const WAIT: &str = "Then call development with minutes 120 at once";
    Some(match result["state"].as_str()? {
        "talks" | "finished" | "quiet" => format!(
            "{name} has said in its terminal what it is going to do, or asks something there. Tell the user in one \
             sentence that it waits for their answer in its terminal: it is theirs, not yours. {WAIT}: you hear when \
             their own version is ready."
        ),
        "waits" => format!(
            "{name} asks the user something in its terminal. Tell them in one sentence: the answer is theirs, not \
             yours. {WAIT}: you hear when their own version is ready."
        ),
        "works" => format!("{name} still works on it. {WAIT}, or tell the user that it goes on in its terminal."),
        "ready" => {
            let changes = result["changes"].as_array().into_iter().flatten();
            let changes: Vec<&str> = changes.filter_map(Value::as_str).collect();
            format!(
                "The user's own version of skyarch is ready, with: {}. {name} shows it in its terminal and asks there \
                 whether to use it. Say so in one sentence. {WAIT}: you hear what they answered.",
                changes.join("; ")
            )
        }
        "used_now" => "The user said yes to their own version of skyarch, and it starts in a few seconds: the top bar \
                       and this chat are gone for a moment. Say so now, in one sentence, and do nothing else."
            .into(),
        "used_at_login" => "The user said yes to their own version of skyarch. It starts when they log out and in \
                            again, this first time, as only then it may see the screen. Say so in one sentence."
            .into(),
        "declined" => format!(
            "The user said no to using their own version. Nothing is switched, and it is kept. Say so in one sentence, \
             and that they can tell {name} in its terminal what they want different."
        ),
        "unanswered" => "Nobody answered the card for the user's own version, so nothing is switched. Say so in one \
                         sentence. The developer agent can ask again."
            .into(),
        _ => return None,
    })
}

/// What was done, in words for people.
pub fn said(result: &Value) -> String {
    let name = result["name"].as_str().unwrap_or("A developer agent");
    let folder = result["folder"].as_str().unwrap_or("its folder");
    let yours = match result["state"].as_str().unwrap_or_default() {
        "talks" => format!("{name} waits for your answer in its terminal"),
        "ready" => "Your own version of skyarch is ready".to_owned(),
        "used_now" => "You chose your own version: it starts now".to_owned(),
        "used_at_login" => "You chose your own version: it starts at your next login".to_owned(),
        "declined" => "You declined to use your own version".to_owned(),
        "unanswered" => "Nobody answered about your own version".to_owned(),
        _ => String::new(),
    };
    if !yours.is_empty() {
        return yours;
    }
    match result["state"].as_str().unwrap_or_default() {
        "finished" => format!("{name} has finished in {folder}"),
        "waits" => format!("{name} waits for your answer in its terminal"),
        "quiet" => format!("{name} has finished in {folder}, or waits for you there"),
        "failed" => format!("{name} couldn't go on in {folder}"),
        "works" => format!("{name} works in {folder}"),
        "not_started" => format!("{name} couldn't be started"),
        _ => format!("{name} has ended in {folder}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn develop(task: &str, folder: &str) -> Action {
        Action::Develop {
            task: task.into(),
            folder: Some(folder.into()),
            why: "you asked for a page".into(),
            skyarch: false,
            icons: false,
            skill: None,
        }
    }

    fn found(id: &str, own: bool) -> Found {
        Found {
            agent: Agent::find(id).unwrap(),
            program: "/x".into(),
            own,
        }
    }

    fn not_itself() -> Result<Itself, String> {
        panic!("it isn't about skyarch");
    }

    fn work(yours: Option<Yours>) -> Arc<Work> {
        Arc::new(Work {
            chat: Some("a".into()),
            name: "Codex".into(),
            folder: "~/site".into(),
            icons: false,
            skill: None,
            terminal: 1,
            at: Mutex::new(At::new(yours)),
            changed: Condvar::new(),
        })
    }

    #[test]
    fn a_task_goes_to_a_folder_that_the_card_names() {
        let home = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(home.path()).unwrap();
        fs::create_dir(home.join("real")).unwrap();
        fs::write(home.join("file"), "").unwrap();
        std::os::unix::fs::symlink(home.join("real"), home.join("link")).unwrap();
        let wanted = |folder: &str| {
            Wanted::of(
                &develop("make a page", folder),
                Some(home.clone()),
                not_itself,
            )
        };
        let there = wanted("~/real").unwrap();
        assert_eq!((there.folder_shown.as_str(), there.new), ("~/real", false));
        let new = wanted("~/link/new/site").unwrap();
        assert_eq!(
            (new.folder_shown.as_str(), new.new),
            ("~/real/new/site", true)
        );
        for wrong in ["", "site", "~/real/../..", "~/file", "~/file/x"] {
            assert!(wanted(wrong).is_err(), "{wrong:?}");
        }
        assert!(Wanted::of(&develop(" ", "~/real"), Some(home.clone()), not_itself).is_err());
        let long = "x".repeat(LONGEST + 1);
        assert!(Wanted::of(&develop(&long, "~/real"), Some(home.clone()), not_itself).is_err());

        let asking = new.asking(&found("codex", true), Some("0.180.0"), "x".into(), Some(1));
        assert_eq!(asking.action, "Have Codex program in a terminal");
        assert_eq!((asking.command.as_str(), asking.tier), ("make a page", 2));
        assert_eq!(asking.facts[0].text, "Codex (your own, 0.180.0)");
        assert_eq!(asking.facts[1].text, "In ~/real/new/site, a new folder");
        assert!(asking.wider.is_empty());
    }

    #[test]
    fn a_wish_about_skyarch_itself_goes_to_its_source_with_the_skill_for_it() {
        let home = tempfile::tempdir().unwrap();
        let action = Action::Develop {
            task: "a bigger clock".into(),
            folder: Some("/somewhere".into()),
            why: String::new(),
            skyarch: true,
            icons: false,
            skill: None,
        };
        let folder = home.path().join("own/source");
        let itself = Itself {
            folder: folder.clone(),
            fetch: true,
            first: "Use the skill customize-skyarch:".into(),
        };
        let wanted = Wanted::of(&action, Some(home.path().to_owned()), || Ok(itself)).unwrap();
        assert!(
            wanted.folder.ends_with("own/source"),
            "not what the agent said"
        );
        assert_eq!(
            wanted.task,
            "Use the skill customize-skyarch:\n\na bigger clock"
        );
        let asking = wanted.asking(&found("codex", false), None, "x".into(), Some(1));
        assert_eq!(asking.action, "Have Codex change skyarch for you");
        assert_eq!(asking.command, "a bigger clock");
        assert!(asking.facts[1].text.contains("is fetched to first"));
        assert!(
            asking
                .facts
                .iter()
                .any(|f| f.text.contains("only after another yes"))
        );
    }

    #[test]
    fn a_wish_for_icons_goes_to_the_drafts_with_the_guide_for_it() {
        let home = tempfile::tempdir().unwrap();
        let action = |skyarch| Action::Develop {
            task: "like watercolour".into(),
            folder: Some("/somewhere".into()),
            why: String::new(),
            skyarch,
            icons: true,
            skill: None,
        };
        let wanted = |skyarch| {
            let home = Some(home.path().to_owned());
            Wanted::of(&action(skyarch), home, not_itself)
        };
        assert!(wanted(true).is_err());
        let wanted = wanted(false).unwrap();
        assert!(wanted.folder.ends_with("skyarch/icon-drafts"));
        assert!(wanted.task.starts_with(&guide::words()));
        assert!(wanted.task.ends_with("wish:\n\nlike watercolour"));
        let asking = wanted.asking(&found("codex", false), None, "x".into(), Some(1));
        assert_eq!(asking.action, "Have Codex draw icons for your apps");
        assert_eq!(asking.command, "like watercolour");
        assert!(asking.detail.contains("only when you press Use"));
        let done = json!({ "name": "Codex", "state": "finished", "icons": true });
        assert!(told(&done).contains("a draft in Settings, Icons"));
    }

    #[test]
    fn a_wish_for_a_skill_goes_to_those_of_its_kind_with_the_guide_for_it() {
        let home = tempfile::tempdir().unwrap();
        for (kind, one) in
            SkillKind::ALL
                .into_iter()
                .zip(["system skill", "developer skill", "workflow"])
        {
            let action = Action::Develop {
                task: "the news".into(),
                folder: Some("/somewhere".into()),
                why: String::new(),
                skyarch: false,
                icons: false,
                skill: Some(kind),
            };
            let wanted = Wanted::of(&action, Some(home.path().to_owned()), not_itself).unwrap();
            assert!(
                wanted
                    .folder
                    .ends_with(format!("skyarch/{}", kind.folder()))
            );
            assert!(
                wanted
                    .task
                    .starts_with(&skyarch_skills::guide::words(kind, None))
            );
            assert!(wanted.task.ends_with("wish:\n\nthe news"));
            let asking = wanted.asking(&found("codex", false), None, "x".into(), Some(1));
            assert_eq!(asking.action, format!("Have Codex write a {one} for you"));
            assert!(asking.detail.contains("stays off until you turn it on"));
            let done = json!({ "name": "Codex", "state": "finished", "skill": kind });
            assert!(told(&done).contains(&format!("Settings, Skills, {}", kind.tab())));
        }
    }

    #[test]
    fn of_a_change_to_skyarch_the_build_and_the_answer_are_told() {
        let home = tempfile::tempdir().unwrap();
        let places = Places::made_up(home.path());
        let commit = "1".repeat(40);
        fs::write(
            home.path().join("official"),
            format!("repository https://example.com/x.git\ncommit {commit}\nversion 1.0\n"),
        )
        .unwrap();
        // Without the tools it isn't begun, and what to do is said.
        let why = skyarch_itself(&places, &["rust", "cmake"]).unwrap_err();
        assert!(
            why.contains("(rust, cmake)") && why.contains(BUILD_TOOLS),
            "{why}"
        );
        let itself = skyarch_itself(&places, &[]).unwrap();
        assert!(itself.fetch && itself.first.contains("skill customize-skyarch"));

        let built = |id: &str| {
            let folder = places.build(id).unwrap();
            fs::create_dir_all(&folder).unwrap();
            let change = json!({ "name": "Fox", "why": "Because." });
            let build = json!({ "id": id, "base": commit, "version": "1.0", "changes": [change] });
            fs::write(folder.join("build.json"), build.to_string()).unwrap();
        };
        built("aaa");
        let work = work(Some(Yours::new(places.clone())));
        let look_again = || work.at().yours.as_mut().unwrap().looked = None;
        let short = Duration::from_millis(250);
        let state = || {
            let heard = work.wait(short, &|| false);
            heard.map(|h| h["state"].as_str().unwrap().to_owned())
        };
        work.change(|at| at.stands = Stands::Finished);
        assert_eq!(
            state().as_deref(),
            Some("talks"),
            "one that was there is no news"
        );
        // While the build runs its turn may end more than once.
        work.change(|at| at.stands = Stands::Works);
        work.change(|at| at.stands = Stands::Finished);
        assert_eq!(state(), None);
        work.change(|at| at.stands = Stands::Waits);
        assert_eq!(state().as_deref(), Some("waits"));
        work.change(|at| at.stands = Stands::Works);
        built("bbb");
        look_again();
        assert_eq!(state(), None, "it still looks at it");
        work.change(|at| at.stands = Stands::Finished);
        let ready = work.wait(short, &|| false).unwrap();
        assert_eq!(
            (ready["state"].as_str(), &ready["changes"]),
            (Some("ready"), &json!(["Fox"]))
        );
        assert!(told(&ready).contains("is ready, with: Fox"));
        assert_eq!(state(), None);
        for (answer, told) in [(Said::No, "declined"), (Said::AtLogin, "used_at_login")] {
            work.change(|at| at.yours.as_mut().unwrap().answer = Some((answer, false)));
            assert_eq!(state().as_deref(), Some(told));
            assert_eq!(state(), None);
        }
        work.change(|at| at.ended = Some(None));
        assert_eq!(state().as_deref(), Some("closed"));

        // After an update.
        std::os::unix::fs::symlink("builds/bbb", home.path().join("own/on")).unwrap();
        let next = fs::read_to_string(home.path().join("official")).unwrap();
        fs::write(home.path().join("official"), next.replace('1', "2")).unwrap();
        let left = places.left_behind().unwrap();
        let offer = left_said(&left, true);
        assert!(
            offer.contains("since: Fox.") && offer.contains("only after their yes"),
            "{offer}"
        );
        assert!(left_said(&left, false).contains("only if they do"));
        assert!(
            skyarch_itself(&places, &[])
                .unwrap()
                .first
                .contains("skill update-skyarch")
        );
    }

    #[test]
    fn only_the_card_for_the_own_build_is_shown_and_only_for_an_agent_that_works_on_skyarch() {
        let card = Call::OwnBuild {
            build: "abc".into(),
        };
        // A terminal with a program below it.
        let mut shell = std::process::Command::new("/usr/bin/sh")
            .args(["-c", "sleep 60 & echo $!; wait"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = String::new();
        let mut from = std::io::BufReader::new(shell.stdout.take().unwrap());
        std::io::BufRead::read_line(&mut from, &mut said).unwrap();
        let below: u32 = said.trim().parse().unwrap();
        let terminal = shell.id();
        let open = |yours| Terminal {
            pid: terminal,
            started: processes::started(terminal.into()).unwrap(),
            yours,
        };
        assert!(!may_ask(below, &card));
        open_terminals().push(open(false));
        assert!(commands::is_a_commands(below) && !may_ask(below, &card));
        open_terminals().clear();
        open_terminals().push(open(true));
        assert!(commands::is_a_commands(below) && may_ask(below, &card));
        for call in [
            Call::Hello,
            Call::Observe,
            Call::Skill {
                skill: "x".into(),
                on: true,
            },
        ] {
            assert!(!may_ask(below, &call), "{call:?}");
        }
        assert!(!may_ask(1, &card));
        // Another process with the number of one that has ended isn't it.
        open_terminals()[0].started += 1;
        assert!(!may_ask(below, &card) && terminals().is_empty());
        let below = rustix::process::Pid::from_raw(below.cast_signed()).unwrap();
        rustix::process::kill_process(below, rustix::process::Signal::KILL).unwrap();
        shell.wait().unwrap();
    }

    #[test]
    fn the_question_tells_whose_each_is() {
        let all = [
            found("claude-code", true),
            found("claude-code", false),
            found("pi", false),
        ];
        let question = which(&all, |found| (!found.own).then(|| "1.2".into()));
        let labels: Vec<_> = question.choices.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Claude Code (your own)",
                "Claude Code (skyarch's copy, 1.2)",
                "Pi (skyarch's copy, 1.2)"
            ]
        );
        questions::checked(vec![question]).unwrap();
    }

    #[test]
    fn news_is_told_once_and_waited_for() {
        let work = work(None);
        let short = Duration::from_millis(300);
        let state = |heard: Option<Value>| heard.map(|h| h["state"].as_str().unwrap().to_owned());
        assert_eq!(state(work.wait(short, &|| false)), None);
        work.change(|at| at.stands = Stands::Waits);
        assert_eq!(state(work.wait(short, &|| false)).as_deref(), Some("waits"));
        assert_eq!(state(work.wait(short, &|| false)), None, "that isn't news");
        let later = work.clone();
        let thread = std::thread::spawn(move || {
            later.change(|at| at.stands = Stands::Works);
            std::thread::sleep(Duration::from_millis(100));
            later.change(|at| at.stands = Stands::Finished);
        });
        let heard = work.wait(Duration::from_secs(20), &|| false);
        assert_eq!(state(heard).as_deref(), Some("finished"));
        thread.join().unwrap();
        work.change(|at| at.ended = Some(None));
        assert_eq!(
            state(work.wait(short, &|| false)).as_deref(),
            Some("closed")
        );
        let nobody = work.wait(Duration::from_secs(20), &|| true);
        assert_eq!(nobody, None);
    }

    #[test]
    fn a_version_is_read_from_what_it_says() {
        for (said, version) in [
            ("2.1.358 (Claude Code)\n", Some("2.1.358")),
            ("codex-cli 0.180.0", Some("0.180.0")),
            ("v1.11.0", Some("1.11.0")),
            ("no", None),
        ] {
            assert_eq!(read_version(said).as_deref(), version);
        }
    }
}
