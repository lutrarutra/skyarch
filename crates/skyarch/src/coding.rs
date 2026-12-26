//! The developer agents for the person's own work ([`skyarch_models::terminal`]): `skyarch agent run`, which the names
//! in skyarch's folder in `PATH` start; `skyarch agent open`, which the entries in the app search start, and which
//! asks for a folder first; `skyarch agent begin`, which the conversation's card starts in a terminal, for a task that
//! the person typed there; `skyarch agent models`, by which that card learns which models one can be started with; and
//! `skyarch agent tell`, by which one that was handed a task says how it stands; and `skyarch agent turn`, which the
//! hooks and the plugin of skyarch's package start ([`skyarch_models::turns`]).

use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use rustix::termios::{OptionalActions, tcgetattr, tcsetattr};
use skyarch_apps::coding::{self as shared, Aim, Handed, Models};
use skyarch_models::agents::Agent;
use skyarch_models::coding_models::{self, Asks};
use skyarch_models::terminal::{self, Desktop, Found, Stand, Telling};
use skyarch_models::{Error as Wrong, Paths, turns};

use crate::aim;
use skyarch_draw::guide;

fn found(paths: &Paths, id: &str) -> Result<Found, Box<dyn Error>> {
    let agent = Agent::find(id)
        .filter(|agent| agent.is_harness())
        .ok_or_else(|| Wrong::Invalid(format!("no developer agent {id:?}")))?;
    terminal::find(paths, agent).ok_or_else(|| {
        let name = agent.name;
        let why = match terminal::is_shared(paths, agent) {
            Ok(false) if agent.installed().is_some() => {
                format!("skyarch's copy of {name} isn't used in the terminal, as you set it in Settings, Agents")
            }
            _ => format!("{name} isn't installed: get it in Settings, Agents"),
        };
        Wrong::Invalid(why).into()
    })
}

/// Becomes the person's `id` agent, with `arguments`, in the folder this was started in.
pub fn run(paths: &Paths, id: &str, arguments: &[OsString]) -> Result<(), Box<dyn Error>> {
    let found = found(paths, id)?;
    if !found.own && terminal::is_an_update(found.agent, arguments) {
        return Err(Wrong::Invalid(terminal::no_update(found.agent)).into());
    }
    Err(become_it(&found, arguments, None))
}

fn become_it(found: &Found, arguments: &[OsString], folder: Option<&Path>) -> Box<dyn Error> {
    let mut command = terminal::plainly(found);
    let e = replaced(command.args(arguments), folder);
    format!("{} couldn't be started: {e}", found.program.display()).into()
}

/// Becomes `command`, in `folder`; why not, if it returns.
fn replaced(command: &mut Command, folder: Option<&Path>) -> io::Error {
    if let Some(folder) = folder {
        // PWD too: a shell would have set it.
        command.current_dir(folder).env("PWD", folder);
    }
    command.exec()
}

/// Asks for a folder, and becomes the person's `id` agent there.
pub fn open(paths: &Paths, id: &str) -> Result<(), Box<dyn Error>> {
    stays(opens(paths, id))
}

/// Has an error stay to be read, as the window would close with it.
fn stays(outcome: Result<(), Box<dyn Error>>) -> Result<(), Box<dyn Error>> {
    if let Err(e) = &outcome
        && io::stdin().is_terminal()
    {
        println!("{e}\n\nPress Enter to close this window.");
        let _ = io::stdin().read_line(&mut String::new());
    }
    outcome
}

/// Becomes the developer agent that the person typed a task for in the card, which `file` has: in their folder, with the
/// task as one argument, in a conversation that goes on with them.
///
/// Nobody is asked, as the person started it. It gives no one more than `skyarch agent run` does: what the agent has a
/// command do is judged before it runs, whichever of the two it is.
pub fn begin(paths: &Paths, file: &Path) -> Result<(), Box<dyn Error>> {
    stays(begins(paths, file))
}

fn begins(paths: &Paths, file: &Path) -> Result<(), Box<dyn Error>> {
    let mut handed = Handed::take(file).map_err(|e| format!("the task couldn't be read: {e}"))?;
    let desktop = match handed.desktop.take() {
        Some(word) => match takes_desktop(&word) {
            Ok(start) => {
                // What the daemon was told, and not what a file says.
                handed = start;
                true
            }
            Err(why) => !goes_without(&why)?,
        },
        None => false,
    };
    let gone = |handed: &Handed, why: String| -> Box<dyn Error> {
        // It has left the card, and is to be read somewhere.
        match handed.task.is_empty() {
            true => why.into(),
            false => format!("{why}\n\nYour task was:\n\n{}", plain(&handed.task)).into(),
        }
    };
    let agent = Agent::find(&handed.agent)
        .filter(|agent| agent.is_harness())
        .ok_or_else(|| gone(&handed, format!("no developer agent {:?}", handed.agent)))?;
    let found = which(paths, agent, handed.own).ok_or_else(|| {
        let why = format!("{} isn't there any more: see Settings, Agents", agent.name);
        gone(&handed, why)
    })?;
    let ready = aim::ready(&handed, desktop).map_err(|e| gone(&handed, e))?;
    let mut command = developer(&found, &ready.task, handed.model.as_deref(), None, desktop)
        .map_err(|e| gone(&handed, e.to_string()))?;
    if handed.aim == Some(Aim::Icons) {
        command.env(guide::GIVEN, "1");
    }
    let e = replaced(&mut command, Some(&ready.folder));
    Err(gone(
        &handed,
        format!("{} couldn't be started: {e}", found.program.display()),
    ))
}

/// `found` started as a developer, which is all that such an agent gets, from the card and from the system agent
/// alike: `task`, `model`, the developer skills that are on (by links or a copy, see `takes_skills`), and with `desktop`, the person's switch, skyarch's
/// tools for that and by these the system skills (`granted` in skyarchd). A system skill or a workflow is nowhere in what
/// is made here.
pub fn developer(
    found: &Found,
    task: &str,
    model: Option<&str>,
    telling: Option<Telling<'_>>,
    desktop: bool,
) -> Result<Command, Box<dyn Error>> {
    // One may have been changed by hand since it was turned on.
    skyarch_skills::links::keep();
    let skills = match terminal::takes_skills(found.agent) {
        Some(below) => skyarch_skills::developer::hand_over(below)
            .map_err(|e| format!("your developer skills couldn't be handed over: {e}"))?,
        None => {
            skyarch_skills::developer::clear();
            None
        }
    };
    let server = match desktop {
        true => Some((std::env::current_exe()?, skyarch_models::own::runtime()?)),
        false => None,
    };
    let server = (server.as_ref()).map(|(skyarch, runtime)| Desktop { skyarch, runtime });
    Ok(terminal::begun(
        found,
        task,
        model,
        telling,
        server,
        skills.as_deref(),
    )?)
}

/// The program of `agent` that the person has: their `own`, or skyarch's copy.
fn which(paths: &Paths, agent: &'static Agent, own: bool) -> Option<Found> {
    match own {
        true => terminal::persons(agent),
        false => terminal::copy(paths, agent),
    }
}

/// How long an agent may take to say which models it has.
const LISTS_WITHIN: Duration = Duration::from_secs(10);

/// The models that the person's `id` agent can be started with. Nothing is asked of a model for it
/// ([`skyarch_models::coding_models`]).
pub fn models(paths: &Paths, id: &str, own: bool) -> Result<Models, Box<dyn Error>> {
    let agent = Agent::find(id)
        .filter(|agent| agent.is_harness())
        .ok_or_else(|| Wrong::Invalid(format!("no developer agent {id:?}")))?;
    let Some(found) = which(paths, agent, own) else {
        return Ok(Models::unknown(&format!(
            "{} isn't there any more: see Settings, Agents.",
            agent.name
        )));
    };
    let commands = match coding_models::asks(&found) {
        Asks::Known(models) => return Ok(models),
        Asks::By(commands) => commands,
    };
    let until = Instant::now() + LISTS_WITHIN;
    let mut answer = None;
    for mut command in commands {
        answer = said(&mut command, until);
        if answer.is_none() {
            break;
        }
    }
    Ok(match answer {
        Some(answer) => coding_models::read(agent, &answer),
        None => Models::unknown(&coding_models::couldnt(agent)),
    })
}

/// What `command` prints, if it ends well and in time. All that it started ends with it.
fn said(command: &mut Command, until: Instant) -> Option<String> {
    let mut child = command
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let (tell, told) = mpsc::channel();
    let output = child.stdout.take()?;
    thread::spawn(move || {
        let mut read = Vec::new();
        let done = output.take(MOST_SAID).read_to_end(&mut read);
        tell.send(done.map(|_| read))
    });
    let process = Pid::from_child(&child);
    // Not reaped yet, so that its number stays its own until all of them have ended.
    let look = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
    let runs = || matches!(waitid(WaitId::Pid(process), look), Ok(None));
    while runs() && Instant::now() < until {
        thread::sleep(Duration::from_millis(10));
    }
    let ended = !runs();
    let _ = kill_process_group(process, Signal::KILL);
    let status = child.wait().ok()?;
    let read = told.recv_timeout(Duration::from_secs(1)).ok()?.ok()?;
    let read = (ended && status.success()).then_some(read)?;
    String::from_utf8(read).ok()
}

/// The most that is read of it. Codex's catalog has its instructions too.
const MOST_SAID: u64 = 16 << 20;

/// This process is the agent from here on that the person lets use the desktop, by the `word` that the shell got for it:
/// what it is to start.
fn takes_desktop(word: &str) -> Result<Handed, String> {
    let taken = zbus::blocking::Connection::session().and_then(|bus| {
        bus.call_method(
            Some("ai.skyarch.Agent1"),
            "/ai/skyarch/Agents1",
            Some("ai.skyarch.Agents1"),
            "TakeDesktop",
            &word,
        )?
        .body()
        .deserialize::<String>()
    });
    let start = taken.map_err(|e| match e {
        zbus::Error::MethodError(_, Some(why), _) => why,
        e => e.to_string(),
    })?;
    serde_json::from_str(&start).map_err(|e| e.to_string())
}

/// Whether the person has the agent start all the same, though it can't use the desktop. An error where nobody is there
/// to say so.
fn goes_without(why: &str) -> Result<bool, Box<dyn Error>> {
    let why = format!("It can't use the desktop: {why}.");
    if !io::stdin().is_terminal() {
        return Err(why.into());
    }
    println!("{why}\n\nPress Enter to start it without, or close this window.");
    match io::stdin().read_line(&mut String::new())? {
        0 => Err("not started".into()),
        _ => Ok(true),
    }
}

/// `text` for a terminal, which is told nothing by it.
fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect()
}

fn opens(paths: &Paths, id: &str) -> Result<(), Box<dyn Error>> {
    let found = found(paths, id)?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let home = home
        .filter(|home| home.is_absolute())
        .ok_or("HOME isn't set")?;
    let mut asked = Asked::new(shared::folders(), home);
    let Some(folder) = ask(&found, &mut asked)? else {
        return Ok(());
    };
    shared::remember(&folder)?;
    Err(become_it(&found, &[], Some(&folder)))
}

/// Says at `socket` that the agent stands so, and passes on what the person's own program would have been told
/// (`then`, as JSON) with `rest`.
pub fn tell(
    socket: &Path,
    stand: &str,
    then: Option<&str>,
    rest: &[OsString],
) -> Result<(), Box<dyn Error>> {
    let stand = Stand::find(stand).ok_or("no such stand")?;
    // An agent waits for this, and it matters to nobody else whether it is heard.
    let _ = terminal::tell(socket, stand);
    if let Some(then) = then {
        let words: Vec<String> = serde_json::from_str(then)?;
        let (program, before) = words.split_first().ok_or("no program")?;
        return Err(Command::new(program).args(before).args(rest).exec().into());
    }
    Ok(())
}

/// Tells the daemon how the own turn goes of the developer agent that started this: `word` is one of [`turns::WORDS`].
///
/// The agent may wait for it: so it never takes long, says nothing and never fails, also with no daemon there, which it
/// doesn't start. What it is handed on its input are the person's words and the answer: nothing of that is read.
pub fn turn(word: &str) {
    const LIMIT: Duration = Duration::from_millis(500);

    let Some(word) = turns::WORDS.into_iter().find(|one| *one == word) else {
        return;
    };
    let (tell, told) = mpsc::channel();
    thread::spawn(move || {
        let _ = tell.send(say_turn(word, LIMIT));
    });
    let _ = told.recv_timeout(LIMIT);
}

fn say_turn(word: &str, limit: Duration) -> zbus::Result<()> {
    let bus = zbus::blocking::connection::Builder::session()?
        .method_timeout(limit)
        .build()?;
    let daemon: zbus::blocking::Proxy<'_> = zbus::blocking::proxy::Builder::new(&bus)
        .destination("ai.skyarch.Agent1")?
        .path("/ai/skyarch/CodingAgents1")?
        .interface("ai.skyarch.CodingAgents1")?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()?;
    // With an answer to wait for: the daemon looks whose this is while it still runs.
    let quietly = zbus::proxy::MethodFlags::NoAutoStart.into();
    daemon.call_with_flags::<_, _, ()>("Turn", quietly, &word)?;
    Ok(())
}

/// What the person has picked and typed so far.
struct Asked {
    folders: Vec<PathBuf>,
    home: PathBuf,
    /// Which of the folders; the last place is for typing one.
    at: usize,
    typed: String,
    /// Said under it: why not, or what Tab could mean.
    note: String,
    /// A folder that isn't there: Enter once more makes it.
    makes: Option<PathBuf>,
}

/// What a key came to.
#[derive(Debug, PartialEq)]
enum Went {
    On,
    Folder(PathBuf),
    Away,
}

impl Asked {
    fn new(folders: Vec<PathBuf>, home: PathBuf) -> Asked {
        Asked {
            folders,
            home,
            at: 0,
            typed: String::new(),
            note: String::new(),
            makes: None,
        }
    }

    fn types(&self) -> bool {
        self.at == self.folders.len()
    }

    /// Takes what came from the keyboard at once.
    fn key(&mut self, key: &str) -> Went {
        self.note.clear();
        let makes = self.makes.take();
        match key {
            "\u{3}" | "\u{4}" | "\u{1b}" => return Went::Away,
            "\u{1b}[A" | "\u{1b}OA" => self.at = self.at.saturating_sub(1),
            "\u{1b}[B" | "\u{1b}OB" => self.at = (self.at + 1).min(self.folders.len()),
            "\r" | "\n" => return self.enter(makes),
            "\t" => {
                self.at = self.folders.len();
                self.complete();
            }
            "\u{7f}" | "\u{8}" => {
                self.typed.pop();
            }
            "\u{15}" => self.typed.clear(),
            key if key.starts_with('\u{1b}') && !key.starts_with("\u{1b}[200~") => {}
            text => {
                // Pasted, or typed.
                let text = text.replace("\u{1b}[200~", "").replace("\u{1b}[201~", "");
                self.at = self.folders.len();
                self.typed.extend(text.chars().filter(|c| !c.is_control()));
            }
        }
        Went::On
    }

    fn enter(&mut self, makes: Option<PathBuf>) -> Went {
        if let Some(folder) = self.folders.get(self.at) {
            return Went::Folder(folder.clone());
        }
        let folder = self.meant(self.typed.trim());
        if folder.is_dir() {
            // Without `..` and links: it is the same one next time.
            return Went::Folder(fs::canonicalize(&folder).unwrap_or(folder));
        }
        if folder.exists() {
            self.note = "That is a file, not a folder.".into();
        } else if makes.as_ref() == Some(&folder) {
            match fs::create_dir_all(&folder) {
                Ok(()) => return Went::Folder(folder),
                Err(e) => self.note = format!("It couldn't be made: {e}"),
            }
        } else {
            self.note = "There is no such folder. Enter again makes it.".into();
            self.makes = Some(folder);
        }
        Went::On
    }

    /// The folder that `typed` names; relative ones are below the home folder, which is also what nothing means.
    fn meant(&self, typed: &str) -> PathBuf {
        match typed.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None if typed.is_empty() || typed == "~" => self.home.clone(),
            None => self.home.join(typed),
        }
    }

    /// As Tab does in a shell, with folders alone.
    fn complete(&mut self) {
        let (above, begun) = match self.typed.rsplit_once('/') {
            Some((above, begun)) => (format!("{above}/"), begun.to_owned()),
            None => (String::new(), self.typed.clone()),
        };
        let folder = match above.as_str() {
            "/" => PathBuf::from("/"),
            above => self.meant(above),
        };
        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
        let mut names: Vec<String> = entries
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| {
                name.starts_with(&begun) && (begun.starts_with('.') || !name.starts_with('.'))
            })
            .collect();
        names.sort();
        let Some(first) = names.first() else {
            self.note = "No folder begins like that.".into();
            return;
        };
        let common = names.iter().fold(first.as_str(), |common, name| {
            let same = common.char_indices().zip(name.chars());
            let end = same.take_while(|((_, a), b)| a == b).last();
            &common[..end.map_or(0, |((at, c), _)| at + c.len_utf8())]
        });
        self.typed = format!("{above}{common}");
        match names.len() {
            1 => self.typed.push('/'),
            _ => {
                self.note = names
                    .iter()
                    .take(12)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("  ")
            }
        }
    }

    /// As it is shown, a line each.
    fn lines(&self, name: &str) -> Vec<String> {
        let short = |folder: &Path| shared::short(folder, &self.home);
        let mark = |chosen: bool| {
            if chosen {
                "\u{1b}[1m› "
            } else {
                "\u{1b}[2m  "
            }
        };
        let mut lines = vec![
            format!("\u{1b}[1m{name}\u{1b}[0m: in which folder?"),
            String::new(),
        ];
        for (at, folder) in self.folders.iter().enumerate() {
            let plain: String = short(folder).chars().filter(|c| !c.is_control()).collect();
            lines.push(format!("{}{plain}\u{1b}[0m", mark(at == self.at)));
        }
        let typed = match (self.types(), self.typed.is_empty()) {
            (false, true) => "another folder".to_owned(),
            (true, true) => {
                "\u{1b}[7m \u{1b}[0m\u{1b}[2m type a folder; nothing is your home folder".to_owned()
            }
            (true, false) => format!("{}\u{1b}[7m \u{1b}[0m", self.typed),
            (false, false) => self.typed.clone(),
        };
        lines.push(format!("{}{typed}\u{1b}[0m", mark(self.types())));
        lines.push(String::new());
        let help = "Up and Down choose, Tab completes, Enter starts, Escape leaves.";
        lines.push(format!(
            "\u{1b}[2m{}\u{1b}[0m",
            if self.note.is_empty() {
                help
            } else {
                &self.note
            }
        ));
        lines
    }
}

/// Asks in this terminal. None: they left.
fn ask(found: &Found, asked: &mut Asked) -> Result<Option<PathBuf>, Box<dyn Error>> {
    let mut input = io::stdin().lock();
    if !input.is_terminal() {
        return Err("a terminal is needed to ask for the folder".into());
    }
    let was = tcgetattr(&input)?;
    let mut raw = was.clone();
    raw.make_raw();
    tcsetattr(&input, OptionalActions::Now, &raw)?;
    let mut name = found.agent.name.to_owned();
    if found.own {
        name += " (your own)";
    }
    let mut out = io::stdout().lock();
    let answer = (|| -> io::Result<Option<PathBuf>> {
        write!(out, "\u{1b}[?25l")?;
        loop {
            write!(out, "\u{1b}[H\u{1b}[2J{}", asked.lines(&name).join("\r\n"))?;
            out.flush()?;
            let mut keys = [0; 4096];
            let count = input.read(&mut keys)?;
            if count == 0 {
                return Ok(None);
            }
            match asked.key(&String::from_utf8_lossy(&keys[..count])) {
                Went::On => {}
                Went::Folder(folder) => return Ok(Some(folder)),
                Went::Away => return Ok(None),
            }
        }
    })();
    let _ = write!(out, "\u{1b}[H\u{1b}[2J\u{1b}[?25h");
    let _ = out.flush();
    tcsetattr(&input, OptionalActions::Now, &was)?;
    Ok(answer?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_is_asked_for_its_models_only_so_long() {
        let asked = |script: &str, limit: u64| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]);
            let began = Instant::now();
            let answer = said(&mut command, began + Duration::from_millis(limit));
            assert!(began.elapsed() < Duration::from_secs(4), "{script}");
            answer
        };
        assert_eq!(asked("echo a; echo b >&2", 3000).unwrap(), "a\n");
        assert_eq!(asked("echo a; exit 1", 3000), None);
        assert_eq!(asked("echo a; sleep 30", 200), None);
        // What it leaves running isn't waited for.
        assert_eq!(asked("sleep 30 & echo a", 3000).unwrap(), "a\n");
        // Nobody is there to type.
        assert_eq!(asked("read x; echo \"-$x-\"", 3000).unwrap(), "--\n");
    }

    #[test]
    fn a_folder_is_picked_completed_or_made() {
        let root = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(root.path()).unwrap();
        for folder in ["work/site", "work/server", "other", ".hidden"] {
            fs::create_dir_all(home.join(folder)).unwrap();
        }
        let new = || Asked::new(vec![home.join("other"), home.join("work")], home.clone());
        let is = |asked: &mut Asked, folder: &str| {
            assert_eq!(asked.key("\r"), Went::Folder(home.join(folder)));
        };
        is(&mut new(), "other");
        let mut asked = new();
        asked.key("\u{1b}[B");
        is(&mut asked, "work");
        asked.key("w");
        asked.key("\t");
        assert_eq!(asked.typed, "work/");
        asked.key("\t");
        assert_eq!(
            (asked.typed.as_str(), asked.note.as_str()),
            ("work/s", "server  site")
        );
        asked.key("i");
        asked.key("\t");
        is(&mut asked, "work/site");
        asked.key("\u{15}");
        asked.key("~/new/one");
        assert_eq!(asked.key("\r"), Went::On);
        assert!(!home.join("new").exists() && asked.note.contains("Enter again"));
        is(&mut asked, "new/one");
        assert!(home.join("new/one").is_dir());
        assert_eq!(asked.key("\u{1b}"), Went::Away);
        let mut empty = Asked::new(Vec::new(), home.clone());
        is(&mut empty, "");
    }
}
