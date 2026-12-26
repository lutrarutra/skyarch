//! A command of the agent's in a terminal of the person's own, typed there as they would type it.
//!
//! Such a window can be anything: an `ssh`, a root shell, an editor, half a line. So it is used only where all of
//! this is known, and refused with the reason otherwise: it is kitty's, which tells of itself on its socket;
//! which of kitty's panes it is; that this is the person's own bash or zsh on this computer, in no container and
//! with nothing it started still running, by `/proc`; that it is at its prompt, by the marks kitty's shell
//! integration puts there; and that nothing is typed yet.
//!
//! The last is what bash doesn't tell, so it is proven as the command is typed ([`type_in_bash`]): the shell itself
//! says where its line begins, as the cursor goes there with Ctrl+A. Enter is sent only when from there on the line
//! is the command and nothing else.
//!
//! zsh with skyarch's settings tells ([`Zle`]), and is asked again once the command is there ([`type_in_zsh`]). It
//! then runs that line itself, and only if it is still the same. Its grey suggestions are taken away for that. zsh
//! with other settings tells nothing, and isn't used.
//!
//! Nothing of what skyarch's own terminals promise holds here: the shell has the person's aliases, environment and
//! rights, and what a program there prints can also claim another end than it had. So each command asks.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};
use serde_json::Value;
use skyarch_hypr::Window;
use skyarch_tools::terminal::Ended;

use crate::kitty::{Asks, Kitty, command_line, is_bare};
use crate::processes;
use crate::software::{Over, Tell};
use crate::zle::{self, Zle};

/// The longest command typed: it is read back from the screen.
const LONGEST: usize = 1000;
const LOOK: Duration = Duration::from_millis(40);
/// How long the shell may take to show what it was sent.
const SHOWS_WITHIN: Duration = Duration::from_millis(1500);
/// How long Ctrl+A is given to move the cursor away from the end of something typed.
const MOVES_WITHIN: Duration = Duration::from_millis(150);
/// How often it is looked whether the command still runs.
const EVERY: Duration = Duration::from_millis(200);
/// How long after Ctrl+C what still runs is asked to end, is ended, and is given up on.
const ASKED: Duration = Duration::from_secs(2);
const KILLED: Duration = Duration::from_secs(4);
const GIVEN_UP: Duration = Duration::from_secs(7);
/// How long a line may wait for its rest before it is taken for one that isn't whole.
const UNFINISHED: Duration = Duration::from_millis(600);

const TO_START: &str = "\u{1}";
const TO_END: &str = "\u{5}";
const INTERRUPT: &str = "\u{3}";
const ENTER: &str = "\r";

const TYPED: &str = "something is typed there already, which is the user's";
const UNFINISHED_LINE: &str =
    "its shell waits for the rest of a longer command, or has a prompt of several lines";

const NO_ANSWER: &str = "its shell doesn't answer, so nothing was typed";

/// What a terminal tells at one moment.
#[derive(Debug, Clone)]
pub struct Look {
    /// kitty's description of the pane.
    pub pane: Value,
    /// Its text with the marks, the scrollback too, and where the cursor is.
    pub text: String,
}

/// A terminal that can be read and typed to.
trait Screen {
    fn look(&self) -> Result<Look, String>;
    fn send(&self, text: &str) -> Result<(), String>;
}

/// One pane of a kitty.
struct Pane<'a> {
    kitty: &'a Kitty,
    id: u64,
}

impl Screen for Pane<'_> {
    fn look(&self) -> Result<Look, String> {
        let pane = self
            .kitty
            .pane_with(self.id)?
            .ok_or("the terminal was closed")?;
        let text = self.kitty.marked_text(self.id)?;
        Ok(Look { pane, text })
    }

    fn send(&self, text: &str) -> Result<(), String> {
        self.kitty.paste(self.id, text)
    }
}

/// What a row begins with, by the shell's integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    None,
    /// The shell's prompt.
    Prompt,
    /// The rest of a prompt or of a command.
    More,
    /// What a command prints.
    Output,
}

/// The line the cursor is on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    /// What is before the cursor, the prompt included, and all of it.
    before: String,
    text: String,
    mark: Mark,
}

impl Line {
    fn of(look: &Look) -> Option<Line> {
        let size = |key: &str| usize::try_from(look.pane[key].as_u64()?).ok();
        let (height, width) = (size("lines")?, size("columns")?);
        let (plain, marks) = unmarked(&look.text)?;
        let (_, line) = command_line(&plain, height, width, true)?;
        if line.above || line.cut {
            return None;
        }
        // The row its line begins in.
        let rows: Vec<&str> = plain[..plain.rfind("\u{1b}[?25")?]
            .split_inclusive('\r')
            .collect();
        let (y, _) = cursor(&plain)?;
        let mut row = rows.len().checked_sub(height)? + y.checked_sub(1)?;
        while row > 0 && !rows.get(row)?.starts_with('\n') {
            row -= 1;
        }
        Some(Line {
            before: line.before?,
            text: line.text,
            mark: *marks.get(row)?,
        })
    }

    /// Whether it is this and nothing else, wherever the cursor is.
    fn is(&self, text: &str) -> bool {
        self.text.trim_end() == text.trim_end()
    }
}

/// Where the cursor is, by the codes at the end of the text.
fn cursor(text: &str) -> Option<(usize, usize)> {
    let codes = &text[text.rfind("\u{1b}[?25")?..];
    codes.split("\u{1b}[").find_map(|code| {
        let (y, x) = code.strip_suffix('H')?.split_once(';')?;
        Some((y.parse().ok()?, x.parse().ok()?))
    })
}

/// `text` without its escape codes but those of the cursor at its end, and what each of its rows is marked with.
fn unmarked(text: &str) -> Option<(String, Vec<Mark>)> {
    let (body, codes) = text.split_at(text.rfind("\u{1b}[?25")?);
    let mut plain = String::with_capacity(body.len());
    let mut marks = vec![Mark::None];
    let mut rest = body;
    while let Some(at) = rest.find(['\u{1b}', '\r']) {
        plain.push_str(&rest[..at]);
        let code = &rest[at..];
        if let Some(after) = code.strip_prefix('\r') {
            plain.push('\r');
            marks.push(Mark::None);
            rest = after;
            continue;
        }
        if let Some(code) = code.strip_prefix("\u{1b}[") {
            let end = code.find(|c| ('\u{40}'..='\u{7e}').contains(&c))?;
            rest = &code[end + 1..];
            continue;
        }
        let (said, after) = code.strip_prefix("\u{1b}]")?.split_once("\u{1b}\\")?;
        let mark = match said.strip_prefix("133;") {
            Some(mark) if mark.starts_with('A') && mark.contains("k=s") => Mark::More,
            Some(mark) if mark.starts_with('A') => Mark::Prompt,
            Some(mark) if mark.starts_with('C') => Mark::Output,
            _ => Mark::None,
        };
        if mark != Mark::None {
            *marks.last_mut()? = mark;
        }
        rest = after;
    }
    plain.push_str(rest);
    // After the last row there is none.
    plain.push_str(codes);
    Some((plain, marks))
}

/// `text` without its escape codes but those of the cursor.
pub fn plain(text: &str) -> Option<String> {
    Some(unmarked(text)?.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Bash,
    Zsh,
}

/// The person's shell in a pane, by its process.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shell {
    pid: u64,
    kind: Kind,
    /// When it started: another process may have its number later.
    started: u64,
    folder: PathBuf,
}

impl Shell {
    /// The process `pid` if it is the person's own bash or zsh on this computer, in front of its terminal and with
    /// nothing it started still running.
    fn of(pid: u64) -> Result<Shell, String> {
        let at = |what: &str| format!("/proc/{pid}/{what}");
        let gone = "its shell can't be looked at";
        let me = rustix::process::getuid().as_raw();
        let owner = fs::metadata(format!("/proc/{pid}")).map_err(|_| gone)?;
        let status = fs::read_to_string(at("status")).map_err(|_| gone)?;
        let uids = status.lines().find_map(|l| l.strip_prefix("Uid:"));
        let uids = uids.ok_or(gone)?;
        let mine = |uid: &str| uid.parse() == Ok(me);
        if owner.uid() != me || !uids.split_whitespace().all(mine) {
            return Err("its shell runs as another user, such as the administrator".into());
        }
        let program = fs::read_link(at("exe")).map_err(|_| gone)?;
        let kind = match program.file_name().and_then(|name| name.to_str()) {
            Some("bash") => Kind::Bash,
            Some("zsh") => Kind::Zsh,
            Some(name) => {
                return Err(format!(
                    "{name} runs there, and only bash and zsh can be used so"
                ));
            }
            None => return Err(gone.into()),
        };
        for space in ["user", "mnt", "pid", "net"] {
            let of = |who: &str| fs::read_link(format!("/proc/{who}/ns/{space}")).ok();
            if of("self").is_none() || of("self") != of(&pid.to_string()) {
                return Err("its shell is in a container, or shut off in another way".into());
            }
        }
        let same = |a: &fs::Metadata, b: &fs::Metadata| (a.dev(), a.ino()) == (b.dev(), b.ino());
        let root = fs::metadata(at("root")).map_err(|_| gone)?;
        if !fs::metadata("/").is_ok_and(|own| same(&own, &root)) {
            return Err("its shell is in a container, or shut off in another way".into());
        }
        let stat = fs::read_to_string(at("stat")).map_err(|_| gone)?;
        let stat: Vec<&str> = (stat.rsplit_once(')').ok_or(gone)?.1)
            .split_whitespace()
            .collect();
        // Its process group is the one in front.
        if stat.get(2).is_none() || stat.get(2) != stat.get(5) {
            return Err("another program is in front there".into());
        }
        let started = processes::started(pid).ok_or(gone)?;
        if let Some(child) = processes::all().iter().find(|p| p.parent == pid) {
            return Err(format!("{} still runs there", child.name));
        }
        let folder = fs::read_link(at("cwd")).map_err(|_| gone)?;
        if !folder.is_dir() || folder.to_str().is_none() {
            return Err("its folder can't be told".into());
        }
        Ok(Shell {
            pid,
            kind,
            started,
            folder,
        })
    }
}

/// A terminal at its prompt, as the person was shown it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    pane: u64,
    shell: Shell,
    /// The line as it is: its prompt, if nothing is typed.
    line: String,
}

impl Ready {
    /// How the window of `kitty` is now, if a command can be typed there; why not, otherwise.
    pub fn of(kitty: &Kitty) -> Result<Ready, String> {
        let pane = kitty.pane()?;
        let id = pane["id"].as_u64().ok_or("kitty tells no pane")?;
        let look = Pane { kitty, id }.look()?;
        Ready::with(&look, Shell::of)
    }

    fn with(look: &Look, shell: impl Fn(u64) -> Result<Shell, String>) -> Result<Ready, String> {
        let pane = &look.pane;
        let id = pane["id"].as_u64().ok_or("kitty tells no pane")?;
        let first = pane["pid"].as_u64().ok_or("kitty tells no shell")?;
        in_front(pane, first)?;
        // Which it is is looked at first: a shell on another computer marks its prompts too.
        let shell = shell(first)?;
        if pane["at_prompt"] != true {
            return Err(
                "its shell doesn't say that it is at its prompt: it is busy, or kitty's shell integration is off"
                    .into(),
            );
        }
        let zle = match shell.kind {
            Kind::Bash => None,
            Kind::Zsh => Some(Zle::of(pane).ok_or(
                "zsh runs there with other settings than skyarch's, and doesn't tell whether something is typed",
            )?),
        };
        if let Some(zle) = &zle {
            if !zle.starts {
                return Err(UNFINISHED_LINE.into());
            }
            if zle.typed > 0 {
                return Err(TYPED.into());
            }
            if !zle.is_empty() {
                return Err("its shell doesn't take text now, as in vi's command mode".into());
            }
        }
        let line = Line::of(look).ok_or("its command line can't be read for certain")?;
        if zle.is_some() && !line.is(&line.before) {
            return Err(
                "more than its prompt is on its line, such as a menu or something at the right"
                    .into(),
            );
        }
        if line.mark != Mark::Prompt || line.text.contains('\n') {
            return Err(UNFINISHED_LINE.into());
        }
        if zle.is_none() && (!line.is(&line.before) || has_more(look, &line)) {
            return Err(TYPED.into());
        }
        Ok(Ready {
            pane: id,
            shell,
            line: line.before,
        })
    }

    pub fn folder(&self) -> &PathBuf {
        &self.shell.folder
    }

    /// The process its commands are started by.
    pub fn shell(&self) -> u32 {
        u32::try_from(self.shell.pid).unwrap_or(u32::MAX)
    }
}

/// Whether only the shell `first` is in front in `pane`.
fn in_front(pane: &Value, first: u64) -> Result<(), String> {
    let programs = pane["foreground_processes"]
        .as_array()
        .filter(|programs| !programs.is_empty())
        .ok_or("what runs there can't be told")?;
    match programs
        .iter()
        .find(|p| p["pid"] != first || !is_bare(&p["cmdline"]))
    {
        None => Ok(()),
        Some(other) => {
            let name = other["cmdline"][0].as_str().unwrap_or("another program");
            let name: String = name
                .rsplit('/')
                .next()
                .unwrap_or(name)
                .chars()
                .take(40)
                .collect();
            Err(format!(
                "{name} runs there, and what is typed would go to that"
            ))
        }
    }
}

/// Whether more than the prompt is on `line`, as far as the last prompt tells: the command typed there is known, so
/// what stood before it is the prompt. It may be another by now, which says nothing.
fn has_more(look: &Look, line: &Line) -> bool {
    let last = look.pane["last_reported_cmdline"]
        .as_str()
        .unwrap_or("")
        .trim();
    if last.is_empty() {
        return false;
    }
    let Some(lines) = lines(&look.text) else {
        return false;
    };
    let prompts = lines.iter().rev().filter(|(mark, _)| *mark == Mark::Prompt);
    let prompt = prompts.skip(1).find_map(|(_, text)| {
        let prompt = text.trim_end().strip_suffix(last)?;
        (!prompt.trim().is_empty()).then_some(prompt)
    });
    prompt.is_some_and(|prompt| {
        (line.before.strip_prefix(prompt)).is_some_and(|more| !more.is_empty())
    })
}

/// The lines of a text, each whole though it wraps, with its mark.
fn lines(text: &str) -> Option<Vec<(Mark, String)>> {
    let (plain, marks) = unmarked(text)?;
    let mut lines: Vec<(Mark, String)> = Vec::new();
    let body = &plain[..plain.rfind("\u{1b}[?25")?];
    for (row, mark) in body.split_inclusive('\r').zip(marks) {
        let row = row.strip_suffix('\r').unwrap_or(row);
        match (row.strip_prefix('\n'), lines.last_mut()) {
            (None, Some((_, last))) => last.push_str(row),
            (rest, _) => lines.push((mark, rest.unwrap_or(row).to_owned())),
        }
    }
    Some(lines)
}

/// Why `command` can't be typed at a prompt so that it is known what runs, if so.
pub fn untypable(command: &str) -> Option<&'static str> {
    let command = command.trim();
    if command.chars().count() > LONGEST {
        Some("it is too long to be typed there")
    } else if command.contains(char::is_control) {
        Some("it has several lines or a tab, and only one plain line can be typed there")
    } else if command.contains('!') {
        // Bash would put a command of before in its place, and so would zsh with other settings.
        Some("it has a ! in it, which means an earlier command there")
    } else {
        None
    }
}

/// Waits until the line is as `wanted` says.
fn until(screen: &impl Screen, within: Duration, wanted: impl Fn(&Line) -> bool) -> bool {
    until_look(screen, within, |look| {
        Line::of(look).is_some_and(|line| wanted(&line))
    })
}

/// Waits until the terminal is as `wanted` says.
fn until_look(screen: &impl Screen, within: Duration, wanted: impl Fn(&Look) -> bool) -> bool {
    let end = Instant::now() + within;
    loop {
        if screen.look().is_ok_and(|look| wanted(&look)) {
            return true;
        }
        if Instant::now() > end {
            return false;
        }
        thread::sleep(LOOK);
    }
}

/// Types `command` at the prompt that `ready` tells of and sends Enter, if the line is that command and nothing
/// else. Nothing was run where this fails.
fn type_in(screen: &impl Screen, ready: &Ready, command: &str) -> Result<(), String> {
    match ready.shell.kind {
        Kind::Bash => type_in_bash(screen, ready, command),
        Kind::Zsh => type_in_zsh(screen, ready, command),
    }
}

/// [`type_in`] for zsh, which says itself what is typed.
fn type_in_zsh(screen: &impl Screen, ready: &Ready, command: &str) -> Result<(), String> {
    let prompt = &ready.line;
    let whole = format!("{prompt}{command}");
    let length = command.chars().count();
    let told = |look: &Look| Zle::of(&look.pane);
    let before = told(&screen.look()?).ok_or(NO_ANSWER)?;
    // It is asked first, as what it told last may be from before a key that is still on its way.
    screen.send(zle::LOOK)?;
    let answered = |look: &Look| told(look).filter(|zle| zle.looked == before.looked + 1);
    if !until_look(screen, SHOWS_WITHIN, |look| answered(look).is_some()) {
        return Err(NO_ANSWER.into());
    }
    let look = screen.look()?;
    let line = Line::of(&look).ok_or("its command line can't be read any more")?;
    if !answered(&look).is_some_and(|zle| zle.is_empty()) || !line.is(prompt) {
        return Err(TYPED.into());
    }
    screen.send(command)?;
    // By the number of characters nothing is in the line that doesn't show, and by the screen it is the command.
    let whole_there = |zle: &Zle| zle.typed == length && zle.after == 0;
    let arrived = until_look(screen, SHOWS_WITHIN, |look| {
        told(look).is_some_and(|zle| zle.typed >= length)
    });
    if arrived {
        screen.send(zle::LOOK)?;
    }
    let proven = arrived
        && until_look(screen, SHOWS_WITHIN, |look| {
            let zle = told(look).filter(|zle| zle.looked == before.looked + 2);
            zle.is_some_and(|zle| whole_there(&zle) && zle.grey == 0 && zle.inserts && zle.starts)
                && Line::of(look).is_some_and(|line| {
                    line.before == whole && line.is(&whole) && line.mark == Mark::Prompt
                })
        });
    let look = screen.look()?;
    if proven && in_front(&look.pane, ready.shell.pid).is_ok() {
        // Not Enter: what the person types in this moment isn't run with it. The shell says if it was something.
        screen.send(zle::RUN)?;
        let refused = |look: &Look| told(look).is_some_and(|zle| zle.looked > before.looked + 2);
        let ran = |look: &Look| told(look).is_none_or(|zle| zle.typed == 0);
        until_look(screen, SHOWS_WITHIN, |look| refused(look) || ran(look));
        return match refused(&screen.look()?) {
            true => Err("something was typed there at the same moment, so it wasn't run".into()),
            false => Ok(()),
        };
    }
    if arrived && told(&look).is_none_or(|zle| zle.typed == 0) {
        return Err(
            "not by you: a key of the user's entered or cleared it at the same moment, so look at what is there"
                .into(),
        );
    }
    let cleared = told(&look).is_some_and(|zle| whole_there(&zle) && zle.inserts)
        && screen.send(&"\u{7f}".repeat(length)).is_ok()
        && until_look(screen, SHOWS_WITHIN, |look| {
            told(look).is_some_and(|zle| zle.typed == 0)
        });
    Err(not_alone(cleared))
}

/// Why a command wasn't run that didn't show as the only thing on the line.
fn not_alone(cleared: bool) -> String {
    match cleared {
        true => "what was typed there wasn't shown as the command alone, so it was taken back".into(),
        false => "what was typed there wasn't shown as the command alone; it wasn't run, and may still stand there"
            .into(),
    }
}

/// [`type_in`] for bash, whose cursor tells.
fn type_in_bash(screen: &impl Screen, ready: &Ready, command: &str) -> Result<(), String> {
    let prompt = &ready.line;
    let whole = format!("{prompt}{command}");
    // Something typed is noticed before anything is added to it, where the cursor moves.
    screen.send(TO_START)?;
    thread::sleep(MOVES_WITHIN);
    let look = screen.look()?;
    let line = Line::of(&look).ok_or("its command line can't be read any more")?;
    if line.before != *prompt || !line.is(prompt) {
        if line.is(prompt) {
            screen.send(TO_END)?;
        } else if line.text.starts_with(prompt.trim_end()) {
            // The key was taken for a character.
            screen.send("\u{7f}")?;
        }
        return Err(TYPED.into());
    }
    screen.send(command)?;
    let shown = until(screen, SHOWS_WITHIN, |line| {
        line.before == whole && line.is(&whole)
    });
    // The shell shows where its line begins. Nothing is between that and the command.
    let proven = shown && {
        screen.send(TO_START)?;
        until(screen, SHOWS_WITHIN, |line| {
            line.before == *prompt && line.is(&whole) && line.mark == Mark::Prompt
        })
    };
    let look = screen.look()?;
    let still = look.pane["at_prompt"] == true && in_front(&look.pane, ready.shell.pid).is_ok();
    if proven && still {
        return screen.send(ENTER);
    }
    let cleared = still && take_back(screen, &whole, command);
    Err(not_alone(cleared))
}

/// Takes `command`, which was typed at the end of the line, away again.
fn take_back(screen: &impl Screen, whole: &str, command: &str) -> bool {
    let kept = &whole[..whole.len() - command.len()];
    let at_end = |line: &Line| line.before == whole && line.is(whole);
    screen.send(TO_END).is_ok()
        && until(screen, SHOWS_WITHIN, at_end)
        && screen
            .send(&"\u{7f}".repeat(command.chars().count()))
            .is_ok()
        && until(screen, SHOWS_WITHIN, |line| line.is(kept))
}

/// How it went.
#[derive(Debug)]
pub enum Went {
    /// Nothing was run, and why.
    Not(String),
    /// The person closed the terminal while it ran.
    Closed,
    Over(Came),
}

/// What came of a command.
#[derive(Debug, Default)]
pub struct Came {
    pub ended: Ended,
    /// The terminal says that it was this command that ended so, and not another typed after it.
    pub sure: bool,
    /// It was to end and didn't.
    pub runs_on: bool,
}

/// Runs `command` in the terminal of `kitty` as `ready` tells of it, and waits for its end.
pub fn run(
    kitty: &Kitty,
    ready: &Ready,
    command: &str,
    time: Duration,
    tell: Tell<'_>,
    over: Over<'_>,
) -> Went {
    let command = command.trim();
    let id = ready.pane;
    let pane = Pane { kitty, id };
    tell("Typing a command in your terminal".into());
    if let Err(why) = type_in(&pane, ready, command) {
        return Went::Not(why);
    }
    let whole = format!("{}{command}", ready.line);
    let started = Instant::now();
    let mut unfinished: Option<Instant> = None;
    let mut ending: Option<(Instant, bool)> = None;
    let mut signalled = 0;
    let mut came = Came::default();
    let mut said = "";
    loop {
        thread::sleep(if started.elapsed() < Duration::from_secs(1) {
            LOOK
        } else {
            EVERY
        });
        match kitty.pane_with(id) {
            Ok(None) => return Went::Closed,
            Err(_) if !kitty.is_there() => return Went::Closed,
            Err(_) => {}
            Ok(Some(now)) => {
                let back = now["at_prompt"] == true && in_front(&now, ready.shell.pid).is_ok();
                let look = back.then(|| pane.look().ok()).flatten();
                let line = look.as_ref().and_then(Line::of);
                if let Some((look, line)) = look.zip(line) {
                    if line.mark == Mark::Prompt && !line.is(&whole) {
                        finish(&mut came, &look, ready, command);
                        break;
                    }
                    if line.mark == Mark::More {
                        let since = *unfinished.get_or_insert_with(Instant::now);
                        if since.elapsed() > UNFINISHED && ending.is_none() {
                            let _ = pane.send(INTERRUPT);
                            return Went::Not(
                                "the shell took it for a part of a longer command, as with a quote that isn't \
                                 closed, and it was taken back"
                                    .into(),
                            );
                        }
                    }
                }
            }
        }
        let doing = match kitty.pane_asks(id) {
            Asks::No => "Running a command in your terminal",
            _ => "Waits for you to type a password in your terminal",
        };
        if doing != said {
            tell(doing.into());
            said = doing;
        }
        match ending {
            None => {
                let stopped = over();
                if stopped || started.elapsed() > time {
                    // Only a command that still runs is interrupted, not what the person types after it.
                    let _ = pane.send(INTERRUPT);
                    ending = Some((Instant::now(), stopped));
                }
            }
            Some((at, _)) => {
                let after = at.elapsed();
                if after > GIVEN_UP {
                    came.runs_on = true;
                    break;
                }
                let due = u8::from(after > ASKED) + u8::from(after > KILLED);
                if due > signalled {
                    signalled = due;
                    let signal = if due == 1 { Signal::TERM } else { Signal::KILL };
                    end_all(&ready.shell, signal);
                }
            }
        }
    }
    if let Some((_, stopped)) = ending {
        came.ended.stopped = stopped;
        came.ended.too_long = !stopped;
    }
    came.ended.ms = started.elapsed().as_millis() as u64;
    // What it left running is the agent's still.
    let started = processes::all();
    let started = started.iter().filter(|p| p.parent == ready.shell.pid);
    left().extend(started.filter_map(|p| Some((p.pid, processes::started(p.pid)?))));
    Went::Over(came)
}

/// Signals all that `shell` started. It had started nothing when the command was typed.
fn end_all(shell: &Shell, signal: Signal) {
    if processes::started(shell.pid) != Some(shell.started) {
        return;
    }
    let of = |pid: u64| i64::try_from(pid).unwrap_or_default();
    for process in processes::all() {
        if processes::descends(of(process.pid), of(shell.pid))
            && let Some(pid) = i32::try_from(process.pid).ok().and_then(Pid::from_raw)
        {
            let _ = kill_process(pid, signal);
        }
    }
}

/// Notes what `look`, at the prompt after it, tells of `command`.
fn finish(came: &mut Came, look: &Look, ready: &Ready, command: &str) {
    came.sure = look.pane["last_reported_cmdline"].as_str().map(str::trim) == Some(command);
    if came.sure {
        let code = look.pane["last_cmd_exit_status"].as_i64();
        came.ended.code = code.and_then(|code| i32::try_from(code).ok());
    }
    let (output, cut) = output(&look.text, &ready.line, command).unwrap_or((String::new(), true));
    came.ended.output = output;
    came.ended.left_out = u64::from(cut);
}

/// What `command` printed after it was typed at `prompt`: what is between it and the prompt there now. kitty's own
/// "last output" is that of the command before, for one that prints nothing. And whether some of it isn't there.
fn output(text: &str, prompt: &str, command: &str) -> Option<(String, bool)> {
    let whole = format!("{prompt}{command}");
    let lines = lines(text)?;
    // The rows below the last prompt are empty.
    let now = lines.iter().rposition(|(mark, _)| *mark == Mark::Prompt)?;
    let typed = lines[..now]
        .iter()
        .rposition(|(_, line)| line.trim_end() == whole.trim_end());
    let from = match typed {
        Some(at) => at + 1,
        // It cleared the screen, or printed more than is kept.
        None => lines[..now]
            .iter()
            .rposition(|(mark, _)| *mark == Mark::Output)
            .unwrap_or(0),
    };
    let mut told: Vec<&str> = lines[from..now].iter().map(|(_, line)| &**line).collect();
    // A last line that wasn't ended has the prompt behind it.
    let last = lines[now].1.trim_end().strip_suffix(prompt.trim_end());
    told.extend(last.filter(|last| !last.is_empty()));
    // The empty line that skyarch's zsh puts before its prompt, and the blanks it fills a last line with that
    // wasn't ended.
    if told.last().is_some_and(|last| last.trim().is_empty()) {
        told.pop();
    }
    if let Some(last) = told.last_mut() {
        *last = last.trim_end_matches(' ');
    }
    Some((told.join("\n"), typed.is_none()))
}

/// What commands of the agent's left running in terminals of the person's, by process and when it started.
fn left() -> MutexGuard<'static, Vec<(u64, u64)>> {
    static LEFT: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());
    LEFT.lock().unwrap_or_else(|e| e.into_inner())
}

/// The processes that commands of the agent's left running there.
pub fn left_running() -> Vec<u32> {
    let mut left = left();
    left.retain(|(pid, started)| processes::started(*pid) == Some(*started));
    left.iter()
        .filter_map(|(pid, _)| u32::try_from(*pid).ok())
        .collect()
}

/// The kitty that `window` is of; why it isn't used, for another terminal.
pub fn kitty_of(window: &Window) -> Result<Kitty, String> {
    Kitty::for_window(window).ok_or_else(|| {
        "only a kitty window with skyarch's settings tells for certain what runs in it".into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;

    const PROMPT: &str = "[me@mac work]$ ";
    const WIDTH: usize = 40;
    const HEIGHT: usize = 12;

    /// How a shell takes keys.
    #[derive(Clone, Copy, PartialEq)]
    enum Keys {
        Emacs,
        /// vi's, after Escape: letters are commands.
        Vi,
        /// Ctrl+A is put in as a character.
        Plain,
        /// Each quote gets its second.
        Pairs,
    }

    /// A terminal with a shell's line editor.
    struct Fake {
        keys: Keys,
        prompt: String,
        /// The lines above, each with its mark.
        above: Vec<(&'static str, String)>,
        line: RefCell<Vec<char>>,
        at: RefCell<usize>,
        ran: RefCell<Vec<String>>,
        /// Typed by the person as soon as the command is there.
        meddles: &'static str,
        pane: Value,
    }

    impl Fake {
        fn new(keys: Keys, typed: &str) -> Fake {
            Fake {
                keys,
                prompt: PROMPT.into(),
                above: Vec::new(),
                line: RefCell::new(typed.chars().collect()),
                at: RefCell::new(typed.chars().count()),
                ran: RefCell::default(),
                meddles: "",
                pane: json!({
                    "id": 1, "pid": 70, "lines": HEIGHT, "columns": WIDTH, "at_prompt": true,
                    "last_reported_cmdline": "",
                    "foreground_processes": [{ "pid": 70, "cmdline": ["/usr/bin/bash", "--posix"] }],
                }),
            }
        }

        fn typed(&self) -> String {
            self.line.borrow().iter().collect()
        }

        fn put(&self, c: char) {
            self.line.borrow_mut().insert(*self.at.borrow(), c);
            *self.at.borrow_mut() += 1;
        }
    }

    /// The rows of these lines, as kitty gives them, with the cursor in the last line after `before`.
    fn text(lines: &[(&str, String)], before: usize) -> String {
        let mut rows: Vec<String> = Vec::new();
        let mut cursor = (0, 0);
        for (i, (mark, line)) in lines.iter().enumerate() {
            let chars: Vec<char> = line.chars().collect();
            if i + 1 == lines.len() {
                cursor = (rows.len() + 1 + before / WIDTH, before % WIDTH + 1);
            }
            let parts: Vec<&[char]> = match chars.is_empty() {
                true => vec![&[]],
                false => chars.chunks(WIDTH).collect(),
            };
            for (n, part) in parts.iter().enumerate() {
                let start = match n {
                    0 => format!("\n\u{1b}[m{mark}"),
                    _ => String::new(),
                };
                rows.push(start + &part.iter().collect::<String>());
            }
        }
        while rows.len() < HEIGHT {
            rows.push("\n".into());
        }
        let top = rows.len() - HEIGHT;
        let body: String = rows.iter().map(|row| format!("{row}\r")).collect();
        let body = body.trim_start_matches('\n');
        format!(
            "{body}\u{1b}[?25h\u{1b}[{};{}H\u{1b}[5 q",
            cursor.0 - top,
            cursor.1
        )
    }

    const A: &str = "\u{1b}]133;A\u{1b}\\";
    const MORE: &str = "\u{1b}]133;A;k=s\u{1b}\\";
    const C: &str = "\u{1b}]133;C\u{1b}\\";

    impl Screen for Fake {
        fn look(&self) -> Result<Look, String> {
            let mut lines = self.above.clone();
            lines.push((A, format!("{}{}", self.prompt, self.typed())));
            let before = self.prompt.chars().count() + *self.at.borrow();
            Ok(Look {
                pane: self.pane.clone(),
                text: text(&lines, before),
            })
        }

        fn send(&self, text: &str) -> Result<(), String> {
            for c in text.chars() {
                let end = self.line.borrow().len();
                match (c, self.keys) {
                    ('\r', _) => {
                        self.ran.borrow_mut().push(self.typed());
                        self.line.borrow_mut().clear();
                        *self.at.borrow_mut() = 0;
                    }
                    ('\u{1}', Keys::Plain) => self.put('^'),
                    ('\u{1}' | '\u{5}', Keys::Vi) => {}
                    ('\u{1}', _) => *self.at.borrow_mut() = 0,
                    ('\u{5}', _) => *self.at.borrow_mut() = end,
                    ('\u{7f}', _) => {
                        let at = *self.at.borrow();
                        if at > 0 {
                            self.line.borrow_mut().remove(at - 1);
                            *self.at.borrow_mut() = at - 1;
                        }
                    }
                    ('"', Keys::Pairs) => {
                        self.put('"');
                        self.put('"');
                        *self.at.borrow_mut() -= 1;
                    }
                    ('x', Keys::Vi) => {
                        self.line.borrow_mut().pop();
                    }
                    (_, Keys::Vi) => {}
                    (c, _) => self.put(c),
                }
            }
            if text.chars().count() > 1 && !text.starts_with('\u{7f}') {
                self.meddles.chars().for_each(|c| self.put(c));
            }
            Ok(())
        }
    }

    fn shell(pid: u64) -> Result<Shell, String> {
        Ok(Shell {
            pid,
            kind: Kind::Bash,
            started: 5,
            folder: "/home/me/work".into(),
        })
    }

    fn ready(fake: &Fake) -> Result<Ready, String> {
        Ready::with(&fake.look().unwrap(), shell)
    }

    /// zsh with skyarch's settings, as `config/zsh/agent.zsh` has it answer.
    struct Zsh {
        fake: Fake,
        /// Suggested behind the line.
        grey: RefCell<&'static str>,
        /// Whether a suggestion comes again after it was taken away.
        greys_again: bool,
        keymap: &'static str,
        seen: RefCell<String>,
        looked: RefCell<u64>,
        /// Typed by the person between the last look and the key that runs it.
        late: &'static str,
        /// It has other settings, so what is sent as a key is put in.
        silent: bool,
    }

    impl Zsh {
        fn new(typed: &str) -> Zsh {
            let mut fake = Fake::new(Keys::Emacs, typed);
            fake.prompt = "~/work main ❯ ".into();
            fake.pane["foreground_processes"][0]["cmdline"] = json!(["zsh"]);
            Zsh {
                fake,
                grey: RefCell::new(""),
                greys_again: false,
                keymap: "main",
                seen: RefCell::default(),
                looked: RefCell::new(0),
                late: "",
                silent: false,
            }
        }

        fn ready(&self) -> Result<Ready, String> {
            Ready::with(&self.look().unwrap(), |pid| {
                Ok(Shell {
                    kind: Kind::Zsh,
                    ..shell(pid)?
                })
            })
        }

        fn types(&self, command: &str) -> Result<(), String> {
            type_in(self, &self.ready()?, command)
        }
    }

    impl Screen for Zsh {
        fn look(&self) -> Result<Look, String> {
            let fake = &self.fake;
            let (typed, at) = (fake.typed(), *fake.at.borrow());
            let line = format!("{}{typed}{}", fake.prompt, self.grey.borrow());
            let mut lines = fake.above.clone();
            lines.push((A, line));
            let mut pane = fake.pane.clone();
            if !self.silent {
                let length = typed.chars().count();
                pane["user_vars"]["skyarch_zle"] = json!(format!(
                    "70 {length} {} {} {} start {} ",
                    length - at,
                    self.grey.borrow().chars().count(),
                    self.keymap,
                    self.looked.borrow()
                ));
            }
            Ok(Look {
                pane,
                text: text(&lines, fake.prompt.chars().count() + at),
            })
        }

        fn send(&self, text: &str) -> Result<(), String> {
            match text {
                zle::LOOK => {
                    *self.grey.borrow_mut() = match self.greys_again && self.fake.typed() != "" {
                        true => " --all",
                        false => "",
                    };
                    *self.seen.borrow_mut() = self.fake.typed();
                    *self.looked.borrow_mut() += 1;
                    Ok(())
                }
                zle::RUN => {
                    self.late.chars().for_each(|c| self.fake.put(c));
                    match self.fake.typed() == *self.seen.borrow() {
                        true => self.fake.send(ENTER),
                        false => {
                            *self.looked.borrow_mut() += 1;
                            Ok(())
                        }
                    }
                }
                _ => {
                    if !text.starts_with('\u{7f}') {
                        *self.grey.borrow_mut() = " --all";
                    }
                    self.fake.send(text)
                }
            }
        }
    }

    #[test]
    fn a_command_is_typed_in_zsh_without_its_suggestion() {
        for command in ["ls", "echo \"schön\"", "echo a long one; ".repeat(9).trim()] {
            let zsh = Zsh::new("");
            assert_eq!(zsh.types(command), Ok(()));
            assert_eq!(*zsh.fake.ran.borrow(), [command]);
        }
        // One that doesn't go away.
        let mut zsh = Zsh::new("");
        zsh.greys_again = true;
        assert!(zsh.types("git log").unwrap_err().contains("taken back"));
        assert!(zsh.fake.ran.borrow().is_empty());
        assert_eq!(zsh.fake.typed(), "");
    }

    #[test]
    fn zsh_says_that_something_is_typed() {
        // A blank shows nowhere.
        for typed in ["rm -rf ", " "] {
            let zsh = Zsh::new(typed);
            assert_eq!(zsh.types("notes").unwrap_err(), TYPED);
            assert_eq!(zsh.fake.typed(), typed);
        }
        let mut vi = Zsh::new("");
        vi.keymap = "vicmd";
        assert!(vi.ready().unwrap_err().contains("vi's command mode"));
        // A prompt at the right, or a menu.
        let zsh = Zsh::new("");
        *zsh.grey.borrow_mut() = "      12:30";
        assert!(zsh.ready().unwrap_err().contains("at the right"));
        // Typed after they approved.
        let zsh = Zsh::new("");
        let ready = zsh.ready().unwrap();
        zsh.fake.put('x');
        assert_eq!(type_in(&zsh, &ready, "ls"), Err(TYPED.into()));
        assert_eq!(zsh.fake.typed(), "x");
    }

    #[test]
    fn zsh_runs_only_the_line_it_was_asked_about() {
        let mut zsh = Zsh::new("");
        zsh.late = " -rf ~";
        assert!(
            zsh.types("rm notes")
                .unwrap_err()
                .contains("at the same moment")
        );
        assert!(zsh.fake.ran.borrow().is_empty());
        let mut zsh = Zsh::new("");
        zsh.fake.meddles = " -rf ~";
        assert!(zsh.types("rm notes").is_err());
        assert!(zsh.fake.ran.borrow().is_empty());
    }

    #[test]
    fn zsh_with_other_settings_isnt_used() {
        let mut zsh = Zsh::new("");
        zsh.silent = true;
        assert!(zsh.ready().unwrap_err().contains("other settings"));
    }

    fn types(fake: &Fake, command: &str) -> Result<(), String> {
        type_in(fake, &ready(fake).unwrap(), command)
    }

    #[test]
    fn a_command_is_typed_at_an_empty_prompt() {
        for command in [
            "ls",
            "git status --short",
            "echo a long one; ".repeat(9).trim(),
        ] {
            let fake = Fake::new(Keys::Emacs, "");
            assert_eq!(types(&fake, command), Ok(()));
            assert_eq!(*fake.ran.borrow(), [command]);
        }
    }

    #[test]
    fn nothing_is_added_to_what_the_person_typed() {
        for typed in ["rm -rf ", "sudo", "x"] {
            let fake = Fake::new(Keys::Emacs, typed);
            assert_eq!(types(&fake, "notes"), Err(TYPED.into()), "{typed}");
            assert_eq!(fake.typed(), typed);
            assert!(fake.ran.borrow().is_empty());
            assert_eq!(*fake.at.borrow(), typed.len(), "the cursor is where it was");
        }
    }

    #[test]
    fn a_shell_that_takes_keys_otherwise_runs_nothing() {
        for (keys, typed) in [
            (Keys::Vi, ""),
            (Keys::Vi, "rm x"),
            (Keys::Plain, ""),
            (Keys::Plain, "rm "),
            (Keys::Pairs, ""),
        ] {
            let fake = Fake::new(keys, typed);
            assert!(types(&fake, "echo \"a\"").is_err());
            assert!(fake.ran.borrow().is_empty());
            if keys == Keys::Plain {
                assert_eq!(fake.typed(), typed);
            }
        }
    }

    #[test]
    fn what_the_person_types_meanwhile_isnt_run_with_it() {
        let mut fake = Fake::new(Keys::Emacs, "");
        fake.meddles = " -rf ~";
        assert!(types(&fake, "rm notes").is_err());
        assert!(fake.ran.borrow().is_empty());
    }

    #[test]
    fn a_prompt_is_ready_only_as_it_should_be() {
        let fake = Fake::new(Keys::Emacs, "");
        let was = ready(&fake).unwrap();
        assert_eq!(was.line, PROMPT);
        // Another program is in front.
        for (cmdline, says) in [
            (json!(["ssh", "server"]), "ssh runs there"),
            (json!(["sudo", "-s"]), "sudo runs there"),
            (
                json!(["podman", "exec", "-it", "x", "bash"]),
                "podman runs there",
            ),
            (json!(["/usr/bin/nvim", "secret.txt"]), "nvim runs there"),
            (json!(["bash", "build.sh"]), "bash runs there"),
            (json!(["tmux"]), "tmux runs there"),
        ] {
            let mut fake = Fake::new(Keys::Emacs, "");
            fake.pane["foreground_processes"][0] = json!({ "pid": 71, "cmdline": cmdline });
            let why = ready(&fake).unwrap_err();
            assert!(why.starts_with(says), "{why}");
            assert!(!why.contains("secret"), "{why}");
        }
        // A shell started in the shell has another process.
        let mut inner = Fake::new(Keys::Emacs, "");
        inner.pane["foreground_processes"][0]["pid"] = json!(71);
        assert!(ready(&inner).is_err());
        for (key, value) in [
            ("at_prompt", json!(false)),
            ("at_prompt", json!(null)),
            ("foreground_processes", json!([])),
            ("foreground_processes", json!(null)),
        ] {
            let mut fake = Fake::new(Keys::Emacs, "");
            fake.pane[key] = value;
            assert!(ready(&fake).is_err(), "{key}");
        }
        // The shell's process decides, whatever is shown.
        let look = fake.look().unwrap();
        assert!(Ready::with(&look, |_| Err("another user".into())).is_err());
    }

    #[test]
    fn a_line_that_goes_on_isnt_an_empty_prompt() {
        let lines = [(A, format!("{PROMPT}rm \"a")), (MORE, "> ".to_owned())];
        let look = Look {
            pane: Fake::new(Keys::Emacs, "").pane,
            text: text(&lines, 2),
        };
        assert_eq!(Ready::with(&look, shell).unwrap_err(), UNFINISHED_LINE);
        // With another second prompt too.
        let lines = [(A, format!("{PROMPT}rm \"a")), (MORE, "~ ".to_owned())];
        let text = text(&lines, 2);
        let look = Look { text, ..look };
        assert_eq!(Ready::with(&look, shell).unwrap_err(), UNFINISHED_LINE);
    }

    #[test]
    fn what_is_typed_is_known_by_the_prompt_before() {
        let mut fake = Fake::new(Keys::Emacs, "rm");
        assert!(ready(&fake).is_ok(), "it can't be told yet");
        fake.above = vec![(A, format!("{PROMPT}ls -la")), (C, "notes".into())];
        fake.pane["last_reported_cmdline"] = json!("ls -la");
        assert_eq!(ready(&fake).unwrap_err(), TYPED);
        fake.line.borrow_mut().clear();
        *fake.at.borrow_mut() = 0;
        assert!(ready(&fake).is_ok());
    }

    #[test]
    fn a_change_while_they_were_asked_is_seen() {
        let was = ready(&Fake::new(Keys::Emacs, "")).unwrap();
        let same = ready(&Fake::new(Keys::Emacs, "")).unwrap();
        assert_eq!(was, same);
        assert_ne!(was, ready(&Fake::new(Keys::Emacs, "r")).unwrap());
        let look = Fake::new(Keys::Emacs, "").look().unwrap();
        let with = |change: fn(&mut Shell)| {
            Ready::with(&look, |pid| {
                let mut shell = shell(pid)?;
                change(&mut shell);
                Ok(shell)
            })
            .unwrap()
        };
        assert_ne!(was, with(|shell| shell.folder = "/home/me".into()));
        assert_ne!(
            was,
            with(|shell| shell.started = 6),
            "another shell has the number"
        );
        let mut other = Fake::new(Keys::Emacs, "");
        other.pane["id"] = json!(2);
        assert_ne!(was, ready(&other).unwrap(), "another tab");
    }

    #[test]
    fn what_a_command_printed_is_between_it_and_the_next_prompt() {
        let told = |lines: &[(&str, String)]| output(&text(lines, 0), PROMPT, "make").unwrap();
        let typed = (A, format!("{PROMPT}make"));
        let prompt = (A, PROMPT.to_owned());
        let before = [(A, format!("{PROMPT}ls")), (C, "old".to_owned())];
        let all = |more: &[(&'static str, String)]| [&before, more].concat();
        assert_eq!(
            told(&all(&[
                typed.clone(),
                (C, "a".into()),
                ("", "b".into()),
                prompt.clone()
            ])),
            ("a\nb".into(), false)
        );
        // Nothing isn't what the one before printed.
        assert_eq!(
            told(&all(&[typed.clone(), prompt.clone()])),
            (String::new(), false)
        );
        // A last line without its end, and a prompt that a program printed.
        assert_eq!(
            told(&all(&[
                typed.clone(),
                (A, "faked$ rm".into()),
                (A, format!("abc{PROMPT}")),
            ])),
            ("faked$ rm\nabc".into(), false)
        );
        // An empty line before the prompt, and blanks after a last line without its end.
        assert_eq!(
            told(&all(&[
                typed.clone(),
                (C, format!("a{}", " ".repeat(30))),
                ("", String::new()),
                prompt.clone(),
            ])),
            ("a".into(), false)
        );
        // It cleared the screen.
        assert_eq!(told(&[prompt]), (String::new(), true));
    }

    #[test]
    fn only_one_plain_line_is_typed() {
        assert_eq!(untypable("git log | head -3 "), None);
        for command in [
            "a\nb",
            "a\tb",
            "echo hi!",
            "a\u{1b}b",
            &"x".repeat(LONGEST + 1),
        ] {
            assert!(untypable(command).is_some(), "{command:?}");
        }
    }

    #[test]
    fn a_process_that_isnt_a_shell_at_its_prompt_isnt_one() {
        // This test, a process of the administrator's, and none.
        assert!(Shell::of(u64::from(std::process::id())).is_err());
        assert!(Shell::of(1).unwrap_err().contains("another user"));
        assert!(Shell::of(u64::from(u32::MAX)).is_err());
        // A bash that isn't in front of a terminal.
        let mut child = std::process::Command::new("bash")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        thread::sleep(Duration::from_millis(200));
        let shell = Shell::of(u64::from(child.id()));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(shell.is_err());
    }
}
