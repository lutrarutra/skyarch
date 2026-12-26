//! kitty, read through its own remote-control protocol: kitty has no accessibility tree, but it
//! answers on a Unix socket (docs/architecture.md, Terminal: kitty).
//!
//! skyarch's kitty.conf has kitty listen on `$XDG_RUNTIME_DIR/kitty-<pid>`, remote control for that
//! socket only. A command is JSON between `ESC P @kitty-cmd` and `ESC \`, and so is the answer:
//! `{"ok": true, "data": …}` or `{"ok": false, "error": …}`. The daemon speaks it itself, without
//! the `kitty @` program.

use std::hash::{BuildHasher, RandomState};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use rustix::fs::{Mode, OFlags};
use rustix::termios::{LocalModes, tcgetattr};
use serde_json::{Value, json};
use skyarch_hypr::Window;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::processes::{self, Process, SHELLS, is_bare_shell};
use crate::zle::Zle;

/// How long kitty may take to answer one command.
const TIMEOUT: Duration = Duration::from_millis(500);
/// The protocol version we speak: kitty accepts commands from older clients.
const VERSION: [u32; 3] = [0, 35, 0];
const START: &[u8] = b"\x1bP@kitty-cmd";
const END: &[u8] = b"\x1b\\";
/// The longest answer read, in bytes: a screen of text is a few kilobytes, scrollback more.
const MAX_ANSWER: usize = 4 << 20;

/// What a kitty window shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terminal {
    /// The screen's text, without the blank lines at its end.
    pub screen: String,
    /// The shell's working directory.
    pub cwd: Option<String>,
    /// The program running in the foreground, if it isn't the shell: `nvim notes.md`.
    pub program: Option<String>,
}

/// A terminal and the command line its cursor is on, read together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    /// Its screen as programs write to it, though the person scrolled up in it.
    pub terminal: Terminal,
    pub line: CommandLine,
}

/// The line the cursor is on, whole though it wraps over several rows. At a shell's prompt the
/// lines it continues (after a `\` or an open quote) belong to it, and those below the cursor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandLine {
    pub text: String,
    /// What of it is before the cursor; `None` where the cursor's cell doesn't tell the character.
    pub before: Option<String>,
    /// It begins above the top of the screen, so its beginning isn't in `text`: a shell redraws
    /// only what fits, and what it leaves above isn't the line as it is.
    pub above: bool,
    /// Its end may not be drawn ([`end_is_cut`]).
    pub cut: bool,
}

/// What is in front in a pane, and gets its keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reader {
    /// By process ID.
    pub programs: Vec<u64>,
    /// It is the shell.
    pub shell: bool,
}

impl Reader {
    fn of(pane: &Value) -> Option<Reader> {
        let programs = pane["foreground_processes"].as_array()?;
        let programs: Vec<u64> = programs.iter().filter_map(|p| p["pid"].as_u64()).collect();
        (!programs.is_empty()).then(|| Reader {
            programs,
            shell: program(pane).is_none(),
        })
    }

    /// Whether one of `programs` is in front still.
    pub fn has(&self, programs: &[u64]) -> bool {
        self.programs.iter().any(|p| programs.contains(p))
    }
}

/// A window of a kitty that listens for remote control. One kitty may have several, and what isn't
/// told which one it is for goes to the one used last: so each is found by its title.
#[derive(Debug, Clone)]
pub struct Kitty {
    socket: PathBuf,
    title: String,
}

impl Kitty {
    /// The kitty that `window` is of, whatever class it was started with; `None` for another
    /// program's.
    pub fn for_window(window: &Window) -> Option<Kitty> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
        let socket = PathBuf::from(runtime).join(format!("kitty-{}", window.pid));
        socket.exists().then(|| Kitty {
            socket,
            title: window.title.clone(),
        })
    }

    /// The kitty that runs as process `pid`, whichever its windows; `None` for another program, or one that
    /// doesn't listen.
    pub fn of_process(pid: i64) -> Option<Kitty> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
        let socket = PathBuf::from(runtime).join(format!("kitty-{pid}"));
        socket.exists().then(|| Kitty {
            socket,
            title: String::new(),
        })
    }

    /// All its windows, and what the programs in them report.
    pub fn held(&self) -> Result<Vec<Held>, String> {
        let windows = self.windows()?;
        let list = windows.as_array().into_iter().flatten();
        Ok(list.filter_map(Held::of).collect())
    }

    /// Has pane `id` show in its window, on its tab. In a window without the focus kitty would ask for that too.
    pub fn bring(&self, id: u64) -> Result<(), String> {
        self.command("focus-window", json!({ "match": format!("id:{id}") }))?;
        Ok(())
    }

    /// What kitty tells of the pane that keys sent to this window reach.
    pub fn pane(&self) -> Result<Value, String> {
        pane_of(&self.windows()?, &self.title).cloned()
    }

    /// The pane of that number, in whatever window and tab; `None` where it was closed.
    pub fn pane_with(&self, id: u64) -> Result<Option<Value>, String> {
        let windows = self.windows()?;
        let tabs = windows.as_array().into_iter().flatten();
        let tabs = tabs.flat_map(|w| w["tabs"].as_array().into_iter().flatten());
        let mut panes = tabs.flat_map(|t| t["windows"].as_array().into_iter().flatten());
        Ok(panes.find(|pane| pane["id"] == id).cloned())
    }

    /// Whether kitty still runs, though it may not answer.
    pub fn is_there(&self) -> bool {
        UnixStream::connect(&self.socket).is_ok()
    }

    /// Whether what is typed in pane `id` goes to a password prompt ([`Kitty::asks`]).
    pub fn pane_asks(&self, id: u64) -> Asks {
        let pane = self.pane_with(id).ok().flatten();
        pane.map_or(Asks::No, |pane| pane_asks(&pane))
    }

    /// The text of pane `id` with what scrolled off, its escape codes, the marks of the shell's integration among
    /// them, and where the cursor is.
    pub fn marked_text(&self, id: u64) -> Result<String, String> {
        let text = self.command(
            "get-text",
            json!({
                "extent": "all",
                "ansi": true,
                "cursor": true,
                "wrap_markers": true,
                "match": format!("id:{id}"),
            }),
        )?;
        let text = text.as_str().ok_or("kitty tells no text")?;
        Ok(text.to_owned())
    }

    /// Sends `text` to pane `id`: as pasted, where its program tells that from keys, so that none of it is a key.
    /// Keys, which begin with a control character, go as they are.
    pub fn paste(&self, id: u64, text: &str) -> Result<(), String> {
        let keys = text.starts_with(char::is_control);
        self.command(
            "send-text",
            json!({
                "data": format!("text:{text}"),
                "match": format!("id:{id}"),
                "match_tab": null,
                "bracketed_paste": if keys { "disable" } else { "auto" },
            }),
        )?;
        Ok(())
    }

    fn windows(&self) -> Result<Value, String> {
        // `ls` answers with the windows as JSON text.
        let windows = self.command("ls", json!({}))?;
        serde_json::from_str(windows.as_str().unwrap_or("[]"))
            .map_err(|e| format!("kitty's window list: {e}"))
    }

    /// Whether what is typed there goes to a password prompt, as those of `sudo` and `ssh`: a program
    /// that reads a line without showing it. Told by the terminal itself, not by the program's name. A
    /// shell's own line editor shows what is typed by itself, and reads key by key, as a few programs
    /// that ask for passwords do ([`ASK`]). What isn't told is a prompt of another such program, on
    /// the other side of an `ssh`, or inside a program with a terminal of its own (`tmux`).
    pub fn asks(&self) -> Asks {
        let Ok(windows) = self.windows() else {
            return Asks::No;
        };
        asks_in(&windows, &self.title, pane_asks)
    }

    /// What reads the keys sent to this window now, where that can be told.
    pub fn reader(&self) -> Option<Reader> {
        Reader::of(&self.pane().ok()?)
    }

    /// The panes that keys sent to this window may reach as they are now: one, unless it can't be told
    /// which of kitty's windows this is.
    pub fn panes(&self) -> Result<Vec<Pane>, String> {
        let windows = self.windows()?;
        let found: Vec<&Value> = match pane_of(&windows, &self.title) {
            Ok(pane) => vec![pane],
            Err(_) => {
                let titled = |pane: &&Value| pane["title"] == self.title.as_str();
                let titled: Vec<&Value> = in_front(&windows).filter(titled).collect();
                match titled.is_empty() {
                    true => in_front(&windows).collect(),
                    false => titled,
                }
            }
        };
        let panes: Option<Vec<Pane>> = found.into_iter().map(Pane::of).collect();
        panes
            .filter(|panes| !panes.is_empty())
            .ok_or_else(|| "kitty lists no window".into())
    }

    /// The window's screen as the person sees it, its working directory and program. What a shell only suggests
    /// isn't in it.
    pub fn read(&self) -> Result<Terminal, String> {
        let pane = self.pane()?;
        let screen = self.command(
            "get-text",
            json!({ "extent": "screen", "match": matching(&pane) }),
        )?;
        let mut screen = screen.as_str().unwrap_or_default().trim_end().to_owned();
        if let Some(zle) = Zle::of(&pane).filter(|zle| zle.grey > 0) {
            // Where the person scrolled up it may not be there.
            let grey = self.marked_text(pane["id"].as_u64().unwrap_or_default());
            let grey = grey.ok().and_then(|text| grey_in(&text, &pane, &zle));
            if let Some(kept) = grey.and_then(|grey| screen.strip_suffix(&*grey)) {
                screen.truncate(kept.trim_end().len());
            }
        }
        Ok(Terminal {
            screen,
            cwd: pane["cwd"].as_str().map(str::to_owned),
            program: program(&pane),
        })
    }

    /// The window's screen and the command line its cursor is on.
    pub fn prompt(&self) -> Result<Prompt, String> {
        let window = &self.pane()?;
        let zle = Zle::of(window);
        let height = window["lines"].as_u64().ok_or("no height")?;
        let width = window["columns"].as_u64().ok_or("no width")?;
        // With what scrolled off the top, as the text of the screen alone is what the person has
        // scrolled to.
        let text = self.command(
            "get-text",
            json!({
                "extent": "all",
                "cursor": true,
                "wrap_markers": true,
                "match": matching(window),
            }),
        )?;
        let program = program(window);
        let (screen, line) = command_line_without(
            text.as_str().unwrap_or_default(),
            usize::try_from(height).unwrap_or(usize::MAX),
            usize::try_from(width).unwrap_or(usize::MAX),
            program.is_none(),
            zle.as_ref(),
        )
        .ok_or("kitty doesn't tell where its cursor is")?;
        Ok(Prompt {
            terminal: Terminal {
                screen,
                cwd: window["cwd"].as_str().map(str::to_owned),
                program,
            },
            line,
        })
    }

    /// Sends `text` to the window as if typed: any character, whatever the keyboard layout and
    /// whichever window has the keyboard focus.
    pub fn send_text(&self, text: &str) -> Result<(), String> {
        self.command(
            "send-text",
            json!({
                "data": format!("text:{text}"),
                "match": matching(&self.pane()?),
                "match_tab": null,
            }),
        )?;
        Ok(())
    }

    /// Sends one command and returns its answer's `data`.
    fn command(&self, cmd: &str, payload: Value) -> Result<Value, String> {
        let fail = |e: std::io::Error| format!("kitty at {}: {e}", self.socket.display());
        let mut stream = UnixStream::connect(&self.socket).map_err(fail)?;
        stream.set_read_timeout(Some(TIMEOUT)).map_err(fail)?;
        stream.set_write_timeout(Some(TIMEOUT)).map_err(fail)?;
        let message = json!({
            "cmd": cmd,
            "version": VERSION,
            "no_response": false,
            "payload": payload,
        });
        let mut frame = START.to_vec();
        frame.extend_from_slice(message.to_string().as_bytes());
        frame.extend_from_slice(END);
        stream.write_all(&frame).map_err(fail)?;
        let answer = read_frame(&mut stream).map_err(fail)?;
        let answer: Value =
            serde_json::from_slice(&answer).map_err(|e| format!("kitty's answer: {e}"))?;
        if answer["ok"].as_bool() == Some(true) {
            Ok(answer["data"].clone())
        } else {
            Err(format!(
                "kitty refused {cmd}: {}",
                answer["error"].as_str().unwrap_or("no reason given")
            ))
        }
    }
}

/// What closing a terminal would end.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ends {
    /// The programs its shells started, by process ID and name. What those started in turn isn't told:
    /// a build starts another one every moment.
    programs: Vec<(u64, String)>,
    /// The commands typed into its shells that run now.
    typed: Vec<Typed>,
    /// Something may run there besides them, or it can't be told what does.
    unsure: bool,
}

/// A command line, by its hash, as what is typed in a terminal isn't kept. The hash has another key each
/// time the daemon runs, and isn't told: a guess at the line can't be tried on it.
#[derive(Clone, PartialEq, Eq)]
struct Line(u64);

impl Line {
    fn of(line: &str) -> Line {
        static KEY: LazyLock<RandomState> = LazyLock::new(RandomState::new);
        Line(KEY.hash_one(line))
    }
}

impl std::fmt::Debug for Line {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("(a command line)")
    }
}

/// A command typed into a shell, which may start one program after another: a loop's `sleep` is a new
/// one each time, and between two of them there is none.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Typed {
    /// The shell, by its process ID.
    shell: u64,
    line: Line,
    /// The shell is busy with it itself, or between two programs: it is told of then. What it starts
    /// next isn't known.
    itself: bool,
    /// What it has started that runs now.
    programs: Vec<(u64, String)>,
    /// The program that the line begins with, which it starts once: another one of that name is the
    /// same command typed again.
    once: Option<String>,
}

impl Typed {
    /// The command that runs in `pane`, whose shell started `programs`, as its shell integration tells;
    /// `None` when it doesn't, or the shell is at its prompt.
    fn of(pane: &Value, shell: u64, programs: &[(u64, String)]) -> Option<Typed> {
        let line = pane["last_reported_cmdline"].as_str()?.trim();
        if pane["at_prompt"] != false || line.is_empty() {
            return None;
        }
        let first = line.split_whitespace().next()?;
        let first = first.rsplit('/').next().unwrap_or(first);
        let in_front = pane["foreground_processes"].as_array();
        let shell_in_front = in_front.is_some_and(|list| list.iter().any(|p| p["pid"] == shell));
        Some(Typed {
            shell,
            line: Line::of(line),
            itself: shell_in_front || programs.is_empty(),
            once: programs
                .iter()
                .any(|(_, name)| name == first)
                .then(|| first.to_owned()),
            programs: programs.to_vec(),
        })
    }

    /// Whether `now` is this command still.
    fn is(&self, now: &Typed) -> bool {
        self.shell == now.shell && self.line == now.line
    }

    /// Whether a program called `name` that it has started since is its next round of one that ran.
    fn repeats(&self, name: &str) -> bool {
        self.programs.iter().any(|(_, ran)| ran == name) && self.once.as_deref() != Some(name)
    }
}

/// How many programs are named to the person.
const NAMED: usize = 3;

impl Ends {
    /// Nothing, for certain.
    pub fn nothing(&self) -> bool {
        self.programs.is_empty() && !self.unsure && !self.busy()
    }

    /// Whether a shell is busy with a command itself.
    fn busy(&self) -> bool {
        self.typed.iter().any(|typed| typed.itself)
    }

    /// Whether who agreed to this agreed to ending what runs `now`: some of it, or nothing any more, or
    /// a command that ran then, between two programs or with another round of one they were told of.
    pub fn covers(&self, now: &Ends) -> bool {
        let same = |now: &Typed| self.typed.iter().find(|typed| typed.is(now));
        let named = self.named();
        let started = |program: &(u64, String)| {
            let by = now.typed.iter().filter(|t| t.programs.contains(program));
            named.iter().take(NAMED).any(|name| *name == program.1)
                && by.filter_map(same).any(|typed| typed.repeats(&program.1))
        };
        let agreed = |p: &(u64, String)| self.programs.contains(p) || started(p);
        now.nothing()
            || (now.programs.iter().all(agreed)
                && now.typed.iter().all(|t| !t.itself || same(t).is_some())
                && (self.unsure || !now.unsure))
    }

    /// The names of the programs, each once.
    fn named(&self) -> Vec<&str> {
        let mut names: Vec<&str> = Vec::new();
        for (_, name) in &self.programs {
            if !names.contains(&&**name) {
                names.push(name);
            }
        }
        names
    }

    /// What runs, in words.
    pub fn told(&self) -> String {
        let names = self.named();
        /// A command of a shell's, whose words aren't told: they are the terminal's.
        const COMMAND: &str = "a command typed into the shell";
        let mut told = match names[..] {
            [] if self.busy() => format!("{COMMAND} is running"),
            [] if self.unsure => return "it can't be told what is running".into(),
            [] => return "nothing is running".into(),
            [name] => format!("{name} is running"),
            _ => {
                let named = names[..names.len().min(NAMED)].join(", ");
                format!("these are running: {named}")
            }
        };
        if names.len() > NAMED {
            told += &format!(" and {} more", names.len() - NAMED);
        }
        if self.busy() && !names.is_empty() {
            told += &format!(", and {COMMAND}");
        }
        if self.unsure {
            told += ", and maybe more";
        }
        told
    }

    /// Made of these, for a test elsewhere.
    #[cfg(test)]
    pub fn test(programs: &[(u64, &str)], unsure: bool) -> Ends {
        let programs = programs.iter();
        Ends {
            programs: programs
                .map(|(pid, name)| (*pid, name.to_string()))
                .collect(),
            typed: Vec::new(),
            unsure,
        }
    }
}

/// What closing the terminal `window` would end. It is nothing only for certain: every tab and pane of
/// it is a shell that waits at its prompt and started nothing that still runs.
pub fn closing_ends(window: &Window) -> Ends {
    /// How often it looks again, and how long after, for the next program of a command that is between
    /// two: a loop is there for milliseconds, and the card can name only what is seen.
    const LOOKS: usize = 5;
    const APART: Duration = Duration::from_millis(20);
    let kitty = Kitty::for_window(window);
    // The processes last: what a shell started since kitty told of it counts too.
    let read = || {
        let kitty = kitty.as_ref()?;
        let windows = kitty.windows().ok()?;
        ends_in(&windows, &kitty.title, &processes::all())
    };
    let mut ends = read();
    for _ in 0..LOOKS {
        if !ends.as_ref().is_some_and(Ends::busy) {
            break;
        }
        std::thread::sleep(APART);
        ends = read();
    }
    ends.unwrap_or_else(|| Ends {
        programs: started_by(window.pid.unsigned_abs(), &processes::all()),
        typed: Vec::new(),
        unsure: true,
    })
}

/// [`closing_ends`] for the window titled `title` of kitty's `windows`; `None` when none is listed. One
/// that can't be told from the others may be any of them.
fn ends_in(windows: &Value, title: &str, processes: &[Process]) -> Option<Ends> {
    let list = windows.as_array()?;
    let titled = |window: &&Value| {
        let pane = in_use(&window["tabs"]).and_then(|tab| in_use(&tab["windows"]));
        pane.is_some_and(|pane| pane["title"] == title)
    };
    let titled: Vec<&Value> = list.iter().filter(titled).collect();
    let these = match titled[..] {
        [one] => vec![one],
        _ => list.iter().collect(),
    };
    let tabs = these
        .into_iter()
        .flat_map(|w| w["tabs"].as_array().into_iter().flatten());
    let panes: Vec<&Value> = tabs
        .flat_map(|t| t["windows"].as_array().into_iter().flatten())
        .collect();
    if panes.is_empty() {
        return None;
    }
    let mut ends = Ends::default();
    for pane in panes.iter().filter(|pane| !is_idle(pane, processes)) {
        // What kitty started there: a shell, or the program itself.
        let first = pane["pid"].as_u64();
        let first = first.and_then(|pid| processes.iter().find(|p| p.pid == pid));
        let programs = match first {
            Some(first) if first.shell => started_by(first.pid, processes),
            Some(first) => vec![(first.pid, first.name.clone())],
            None => Vec::new(),
        };
        let typed = first
            .filter(|first| first.shell)
            .and_then(|first| Typed::of(pane, first.pid, &programs));
        // The shell may not mark its prompts.
        ends.unsure |= programs.is_empty() && typed.is_none();
        ends.typed.extend(typed);
        ends.programs.extend(programs);
    }
    ends.programs.sort();
    ends.programs.dedup();
    Some(ends)
}

/// The programs that `pid`, a shell or a terminal, started and that still run, and those of the shells
/// among them.
fn started_by(pid: u64, processes: &[Process]) -> Vec<(u64, String)> {
    let mut shells = vec![pid];
    let mut programs = Vec::new();
    let mut at = 0;
    while let Some(&parent) = shells.get(at) {
        for process in processes.iter().filter(|p| p.parent == parent) {
            if !process.shell {
                programs.push((process.pid, process.name.clone()));
            } else if !shells.contains(&process.pid) {
                shells.push(process.pid);
            }
        }
        at += 1;
    }
    programs.sort();
    programs
}

/// Whether kitty's `cmdline` of a program is that of a shell that takes commands from the terminal.
pub fn is_bare(cmdline: &Value) -> bool {
    let words = cmdline.as_array().into_iter().flatten();
    let words: Vec<&str> = words
        .filter_map(Value::as_str)
        .enumerate()
        .map(|(i, w)| match i {
            0 => w.rsplit('/').next().unwrap_or(w),
            _ => w,
        })
        .collect();
    is_bare_shell(&words)
}

/// Whether a pane is a shell that waits at its prompt, as its shell integration tells, with nothing
/// started from it still running, in the background either.
fn is_idle(pane: &Value, processes: &[Process]) -> bool {
    let Some(shell) = pane["pid"].as_u64() else {
        return false;
    };
    let in_front = pane["foreground_processes"].as_array();
    let alone = in_front.is_some_and(|list| {
        !list.is_empty()
            && list
                .iter()
                .all(|process| process["pid"] == shell && is_bare(&process["cmdline"]))
    });
    pane["at_prompt"] == true
        && alone
        && processes.iter().any(|p| p.pid == shell)
        && !processes.iter().any(|p| p.parent == shell)
}

/// Whether a window asks for a password. Only for sure may a card leave out what is typed there: it
/// could be a command otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asks {
    No,
    /// It may, and what it is in words.
    Maybe(&'static str),
    Password,
}

/// A pane as it was when it was read, by which a password prompt in it is known again.
#[derive(Clone)]
pub struct Pane {
    pub id: u64,
    pub asks: Asks,
    /// The process ID and the command of each program in its foreground; none if not all are told.
    programs: Vec<(u64, Value)>,
    /// Its terminal, and how that took what is typed.
    terminal: Option<(PathBuf, LocalModes)>,
}

impl Pane {
    fn of(pane: &Value) -> Option<Pane> {
        let terminal = modes_of(pane);
        let asks = terminal
            .as_ref()
            .map_or(Asks::No, |(_, modes)| asks_with(*modes, pane));
        Pane::with(pane, asks, terminal)
    }

    fn with(pane: &Value, asks: Asks, terminal: Option<(PathBuf, LocalModes)>) -> Option<Pane> {
        let programs = pane["foreground_processes"]
            .as_array()
            .into_iter()
            .flatten();
        let programs = programs.map(|p| Some((p["pid"].as_u64()?, p["cmdline"].clone())));
        let mut programs: Vec<_> = programs.collect::<Option<_>>().unwrap_or_default();
        programs.sort_by_key(|(pid, _)| *pid);
        Some(Pane {
            id: pane["id"].as_u64()?,
            asks,
            programs,
            terminal,
        })
    }

    /// Whether the prompt that was here still waits in `now`: the same programs run there, and the
    /// terminal still hides what is typed. One program that asks twice can't be told from one that
    /// still waits.
    pub fn waits_still(&self, now: &Pane) -> bool {
        self.id == now.id
            && now.asks != Asks::No
            && !self.programs.is_empty()
            && self.programs == now.programs
    }

    /// Whether the terminal takes a whole line without showing it, whatever that is for.
    pub fn hides_a_line(&self) -> bool {
        self.terminal
            .as_ref()
            .is_some_and(|(_, modes)| hides_a_line(*modes))
    }

    /// Whether its terminal still takes what is typed as it did. Quicker than [`Kitty::panes`], for
    /// between two characters, and tells less.
    pub fn reads_alike(&self) -> bool {
        self.terminal
            .as_ref()
            .is_some_and(|(terminal, modes)| local_modes(terminal) == Some(*modes))
    }

    /// Pane `id` with these programs in its foreground, by their process IDs.
    #[cfg(test)]
    pub fn test(id: u64, asks: Asks, programs: &[(u64, &str)]) -> Pane {
        let list = programs.iter();
        let list = list.map(|(pid, line)| json!({ "pid": pid, "cmdline": [line] }));
        let list: Vec<Value> = list.collect();
        let pane = json!({ "id": id, "foreground_processes": list });
        Pane::with(&pane, asks, None).unwrap()
    }
}

fn hides_a_line(modes: LocalModes) -> bool {
    modes.contains(LocalModes::ICANON) && !modes.contains(LocalModes::ECHO)
}

/// Programs that read key by key, so that nothing but their name tells that they ask for a password,
/// by the words their command begins with; and whether they ask for nothing else.
const ASK: [(&str, bool); 8] = [
    ("pinentry-curses", true),
    ("pinentry-tty", true),
    ("systemd-ask-password", true),
    ("systemd-tty-ask-password-agent", true),
    ("npm login", false),
    ("npm adduser", false),
    // They ask whether to run a file that was opened, and "y" does it.
    ("kitten __shebang__", false),
    ("kitten __confirm_and_run_exe__", false),
];

/// Whether the window titled `title` asks for a password, by what `asks` says of a pane. When it
/// can't be told which of `windows` it is, one that asks is enough for a maybe.
fn asks_in(windows: &Value, title: &str, asks: impl Fn(&Value) -> Asks) -> Asks {
    match pane_of(windows, title) {
        Ok(pane) => asks(pane),
        Err(_) if in_front(windows).any(|pane| asks(pane) != Asks::No) => Asks::Maybe(
            "a kitty window that can't be told from its others, one of which asks for a password",
        ),
        Err(_) => Asks::No,
    }
}

/// Whether the program in a pane reads what is typed without showing it, and for a password.
fn pane_asks(pane: &Value) -> Asks {
    modes_of(pane).map_or(Asks::No, |(_, modes)| asks_with(modes, pane))
}

/// A pane's terminal, and how it takes what is typed now.
fn modes_of(pane: &Value) -> Option<(PathBuf, LocalModes)> {
    let terminal = pane["pid"].as_u64().and_then(terminal_of)?;
    let modes = local_modes(&terminal)?;
    Some((terminal, modes))
}

fn local_modes(terminal: &Path) -> Option<LocalModes> {
    let flags = OFlags::RDONLY | OFlags::NOCTTY | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let terminal = rustix::fs::open(terminal, flags, Mode::empty()).ok()?;
    Some(tcgetattr(terminal).ok()?.local_modes)
}

/// The same, with the terminal in these `modes`.
fn asks_with(modes: LocalModes, pane: &Value) -> Asks {
    if modes.contains(LocalModes::ECHO) {
        return Asks::No;
    }
    let programs: Vec<Vec<&str>> = pane["foreground_processes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|process| {
            let line = process["cmdline"].as_array().into_iter().flatten();
            // A program may have given itself another name, in one piece.
            let words = line.filter_map(Value::as_str).flat_map(|w| w.split(' '));
            let words = words.map(|w| w.rsplit('/').next().unwrap_or(w));
            words.skip_while(|w| *w == "node").collect()
        })
        .collect();
    let named = ASK.iter().find(|(name, _)| {
        let name: Vec<&str> = name.split(' ').collect();
        programs.iter().any(|words| words.starts_with(&name))
    });
    match named {
        Some((_, true)) => Asks::Password,
        Some((_, false)) => Asks::Maybe("a prompt in kitty that hides what is typed"),
        // Reading key by key, as every line editor does.
        None if !modes.contains(LocalModes::ICANON) => Asks::No,
        // A shell that runs no script may read a password (`read -s`), or a command without echo.
        None if programs.iter().any(|words| is_bare_shell(words)) => {
            Asks::Maybe("a shell in kitty that hides what is typed")
        }
        None => Asks::Password,
    }
}

/// The terminal that the process `pid`, the first in a pane, reads from: `/dev/pts/3`.
fn terminal_of(pid: u64) -> Option<PathBuf> {
    let terminal = std::fs::read_link(format!("/proc/{pid}/fd/0")).ok()?;
    terminal.starts_with("/dev/pts").then_some(terminal)
}

/// One of kitty's windows on the desktop, for what the programs in it tell of themselves (`coders.rs`). Its title is only
/// there to find it among Hyprland's, and goes with it: hence no `Debug`.
pub struct Held {
    /// kitty's number for it.
    pub id: u64,
    /// It has the keyboard.
    pub focused: bool,
    pub title: String,
    pub panes: Vec<Told>,
}

/// A pane, and what its programs reported ([`Report`]). Of the words that come with it nothing is taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Told {
    pub id: u64,
    /// The process that kitty started in it.
    pub root: u64,
    /// What has the terminal now, by process ID.
    pub programs: Vec<u64>,
    /// It is the one that shows and gets the keys, once its window has the focus.
    pub front: bool,
    pub reports: Vec<Report>,
}

/// What a program says of itself, by the Program Status Protocol (OSC 7501).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// `claude-code`; empty where it doesn't say.
    pub app: String,
    /// Empty for the program itself, else a part of its work, such as a subagent.
    pub id: String,
    /// `idle`, `working`, `blocked`, `done` or `error`.
    pub state: String,
}

impl Held {
    fn of(window: &Value) -> Option<Held> {
        let front = in_use(&window["tabs"]).and_then(|tab| in_use(&tab["windows"]));
        let tabs = window["tabs"].as_array()?.iter();
        let panes = tabs.flat_map(|tab| tab["windows"].as_array().into_iter().flatten());
        Some(Held {
            id: window["id"].as_u64()?,
            focused: window["is_focused"] == true,
            title: front
                .map_or("", |pane| pane["title"].as_str().unwrap_or_default())
                .to_owned(),
            panes: panes.filter_map(|pane| Told::of(pane, front)).collect(),
        })
    }
}

impl Told {
    fn of(pane: &Value, front: Option<&Value>) -> Option<Told> {
        let list = |key: &str| pane[key].as_array().into_iter().flatten();
        let word = |from: &Value, key: &str| from[key].as_str().unwrap_or_default().to_owned();
        Some(Told {
            id: pane["id"].as_u64()?,
            root: pane["pid"].as_u64()?,
            programs: list("foreground_processes")
                .filter_map(|program| program["pid"].as_u64())
                .collect(),
            front: front.is_some_and(|front| front["id"] == pane["id"]),
            reports: list("program_status")
                .map(|report| Report {
                    app: word(report, "app"),
                    id: word(report, "id"),
                    state: word(report, "state"),
                })
                .collect(),
        })
    }
}

/// Reads one `ESC P @kitty-cmd … ESC \` frame and returns what is between the markers.
fn read_frame(stream: &mut impl Read) -> std::io::Result<Vec<u8>> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        buffer.extend_from_slice(&chunk[..n]);
        if let Some(body) = unframe(&buffer) {
            return Ok(body.to_vec());
        }
        if buffer.len() > MAX_ANSWER {
            return Err(std::io::Error::other("answer too long"));
        }
    }
}

/// The body of a complete frame in `buffer`, if it holds one.
fn unframe(buffer: &[u8]) -> Option<&[u8]> {
    let start = find(buffer, START)? + START.len();
    let end = start + find(&buffer[start..], END)?;
    Some(&buffer[start..end])
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// How a command says which pane it is for.
fn matching(pane: &Value) -> String {
    format!("id:{}", pane["id"])
}

/// The item of kitty's `list` in use: the focused one, else the active one, else the first.
fn in_use(list: &Value) -> Option<&Value> {
    let list = list.as_array()?;
    list.iter()
        .find(|item| item["is_focused"] == true)
        .or_else(|| list.iter().find(|item| item["is_active"] == true))
        .or(list.first())
}

/// The pane in use of each window in `ls`'s answer.
fn in_front(windows: &Value) -> impl Iterator<Item = &Value> {
    let list = windows.as_array().into_iter().flatten();
    list.filter_map(|window| in_use(&in_use(&window["tabs"])?["windows"]))
}

/// The pane in use of the tab in use of the window titled `title`, in `ls`'s answer. Of several
/// windows the title must tell which one it is: a window's title is that of its pane in use.
fn pane_of<'a>(windows: &'a Value, title: &str) -> Result<&'a Value, String> {
    let list = windows.as_array().map(Vec::as_slice).unwrap_or_default();
    let mut panes = in_front(windows).filter(|pane| list.len() == 1 || pane["title"] == title);
    match (panes.next(), panes.next()) {
        (Some(pane), None) => Ok(pane),
        _ if list.len() > 1 => Err(format!(
            "this kitty has {} windows, and which one this is can't be told",
            list.len()
        )),
        _ => Err("kitty lists no window".into()),
    }
}

/// The foreground program, unless it is the shell itself.
fn program(window: &Value) -> Option<String> {
    let processes = window["foreground_processes"].as_array()?;
    let last = processes.last()?;
    let words: Vec<&str> = last["cmdline"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let name = words.first()?.rsplit('/').next()?.trim_start_matches('-');
    if SHELLS.contains(&name) {
        return None;
    }
    let mut line = std::iter::once(name)
        .chain(words.iter().skip(1).copied())
        .collect::<Vec<_>>()
        .join(" ");
    if line.chars().count() > 120 {
        line = line.chars().take(120).collect::<String>() + "…";
    }
    Some(line)
}

/// A row of the terminal, and whether its line ends there rather than wrap into the next.
struct Row<'a> {
    text: &'a str,
    ends: bool,
}

/// The screen's text, and the line the cursor is on, from kitty's `text`: the scrollback and the
/// screen of `height` rows and `width` columns, each row ended with a carriage return and each line
/// with a newline after it, then escape codes for the cursor. `shell` says that a shell is at its
/// prompt there.
pub fn command_line(
    text: &str,
    height: usize,
    width: usize,
    shell: bool,
) -> Option<(String, CommandLine)> {
    command_line_without(text, height, width, shell, None)
}

/// What zsh, by what `zle` tells of it, suggests on its line, as `text` has it with its escape codes.
fn grey_in(text: &str, pane: &Value, zle: &Zle) -> Option<String> {
    let size = |key: &str| usize::try_from(pane[key].as_u64()?).ok();
    let (height, width) = (size("lines")?, size("columns")?);
    let plain = crate::theirs::plain(text)?;
    let all = command_line(&plain, height, width, true)?.0;
    let kept = command_line_without(&plain, height, width, true, Some(zle))?.0;
    // It is the last there is, or it stays.
    let grey = all.strip_prefix(&*kept)?;
    (!grey.is_empty()).then(|| grey.to_owned())
}

/// [`command_line`] without what the shell suggests behind what is typed, as `zle` tells.
fn command_line_without(
    text: &str,
    height: usize,
    width: usize,
    shell: bool,
    zle: Option<&Zle>,
) -> Option<(String, CommandLine)> {
    let (text, codes) = text.split_at(text.rfind("\x1b[?25")?);
    let (y, x) = codes.split("\x1b[").find_map(|code| {
        let (y, x) = code.strip_suffix('H')?.split_once(';')?;
        Some((y.parse::<usize>().ok()?, x.parse::<usize>().ok()?))
    })?;
    let mut rows: Vec<Row<'_>> = Vec::new();
    for row in text.split_inclusive('\r') {
        // The newline of the row before.
        let row = match (row.strip_prefix('\n'), rows.last_mut()) {
            (Some(rest), Some(last)) => {
                last.ends = true;
                rest
            }
            _ => row,
        };
        rows.push(Row {
            text: row.strip_suffix('\r')?,
            ends: false,
        });
    }
    let top = rows.len().checked_sub(height)?;
    let cursor = top + y.checked_sub(1)?;
    let starts = |row: usize| {
        (0..row)
            .rev()
            .take_while(|r| !rows[*r].ends)
            .last()
            .unwrap_or(row)
    };
    let ends = |row: usize| {
        (row..rows.len())
            .find(|r| rows[*r].ends)
            .unwrap_or(rows.len() - 1)
    };
    let text_of = |from: usize, to: usize| -> String {
        let mut text = String::new();
        for row in &rows[from..=to] {
            text += row.text;
            if row.ends {
                text.push('\n');
            }
        }
        text.trim_end().to_owned()
    };
    rows.get(cursor)?;
    let mut from = starts(cursor);
    let before = {
        let row = rows[cursor].text;
        let cells = x.checked_sub(1)?;
        first_cells(row, cells).map(|here| {
            let mut before: String = rows[from..cursor].iter().map(|r| r.text).collect();
            before += here;
            before
        })
    };
    let mut to = ends(cursor);
    if shell {
        while from > 0 {
            let earlier = starts(from - 1);
            if !continues(&text_of(from, to)) && !text_of(earlier, from - 1).ends_with('\\') {
                break;
            }
            from = earlier;
        }
        to = (to..rows.len())
            .rev()
            .find(|r| !rows[*r].text.trim().is_empty())
            .map_or(to, |last| last.max(to));
    }
    let alone = |row: &usize| starts(*row) == *row && ends(*row) == *row;
    let mut shown = from.max(top)..=to;
    let grey = zle.filter(|zle| shell && zle.grey > 0);
    // `first` is the row that the text of `all` begins with.
    let without_grey = |all: String, first: usize| -> Option<String> {
        let Some(zle) = grey else { return Some(all) };
        let here = first_cells(rows[cursor].text, x.checked_sub(1)?)?;
        let mut at = here.len();
        for row in &rows[first..cursor] {
            at += row.text.len() + usize::from(row.ends);
        }
        // Blanks at the end aren't in the text.
        let (typed, rest) = all.split_at_checked(at)?;
        let end =
            |text: &str, count: usize| text.char_indices().nth(count).map_or(text.len(), |c| c.0);
        let (after, rest) = rest.split_at(end(rest, zle.after));
        let rest = &rest[end(rest, zle.grey)..];
        Some(format!("{typed}{after}{rest}").trim_end().to_owned())
    };
    let first = from.max(top);
    let whole = text_of(first, to);
    let line = CommandLine {
        text: without_grey(whole.clone(), first).unwrap_or(whole),
        before,
        above: from < top,
        cut: shell && shown.any(|row| alone(&row) && end_is_cut(rows[row].text, width)),
    };
    let screen = text_of(top, rows.len() - 1);
    Some((without_grey(screen.clone(), top).unwrap_or(screen), line))
}

/// Whether a shell may have left out the end of a line that it drew in this one `row` of `width` cells, as
/// bash does with `horizontal-scroll-mode`: it puts `>` where the row is full, and `<` first where the
/// beginning is left out too. It counts bytes, so with an `ä` in it a row is full before its last cell, and
/// what stood there may be left after the `>`. A whole line that is as long and ends in `>` looks the same.
fn end_is_cut(row: &str, width: usize) -> bool {
    let row = row.trim_end();
    row.len() >= width && (row.ends_with('>') || row.starts_with('<'))
}

/// What of `row` is in its first `cells` cells, where wide characters take two; `None` where that ends
/// inside of one, or can't be told.
fn first_cells(row: &str, cells: usize) -> Option<&str> {
    if row.is_ascii() {
        return Some(&row[..cells.min(row.len())]);
    }
    let mut taken = 0;
    for (at, shown) in row.grapheme_indices(true) {
        if taken == cells {
            return Some(&row[..at]);
        }
        if taken > cells || shown.contains(char::is_control) {
            return None;
        }
        taken += shown.width();
    }
    (taken <= cells).then_some(row)
}

/// Whether a shell's line goes on from the one above: it begins with the shell's second prompt,
/// `>`, which zsh puts what is open before (`quote> `, `for cmdsubst> `).
fn continues(line: &str) -> bool {
    const OPEN: [&str; 20] = [
        "quote", "dquote", "bquote", "cmdsubst", "heredoc", "pipe", "for", "while", "until",
        "repeat", "select", "if", "then", "else", "elif", "case", "function", "cursh", "subsh",
        "cmdand",
    ];
    line.split_once('>').is_some_and(|(open, rest)| {
        (rest.is_empty() || rest.starts_with(' '))
            && open.split(' ').all(|w| w.is_empty() || OPEN.contains(&w))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What kitty 0.51 answers for a bash in 20 columns.
    fn line(text: &str, height: usize) -> CommandLine {
        command_line(text, height, 20, true).unwrap().1
    }

    /// A pane with these programs in its foreground.
    fn runs(lines: &[&[&str]]) -> Value {
        let list: Vec<Value> = lines.iter().map(|l| json!({ "cmdline": l })).collect();
        json!({ "foreground_processes": list })
    }

    #[test]
    fn what_programs_report_is_read_without_their_words() {
        let window = json!({ "id": 3, "is_focused": true, "tabs": [
            { "is_active": false, "windows": [{ "id": 1, "pid": 10, "is_active": true, "title": "one" }] },
            { "is_active": true, "windows": [
                { "id": 4, "pid": 20, "is_active": false, "title": "two" },
                { "id": 5, "pid": 30, "is_active": true, "title": "secret plans",
                  "foreground_processes": [{ "pid": 31, "cmdline": ["claude", "hunter2"] }],
                  "env": { "TOKEN": "hunter2" },
                  "program_status": [
                    { "app": "claude-code", "id": "", "state": "blocked", "kind": "permission", "msg": "hunter2",
                      "title": "hunter2" },
                    { "app": "claude-code", "id": "a1", "state": "working" }] }] }] });
        let held = Held::of(&window).unwrap();
        assert_eq!(
            (held.id, held.focused, &*held.title),
            (3, true, "secret plans")
        );
        let front: Vec<(u64, bool)> = held.panes.iter().map(|p| (p.id, p.front)).collect();
        assert_eq!(front, [(1, false), (4, false), (5, true)]);
        let pane = &held.panes[2];
        assert_eq!((pane.root, &*pane.programs), (30, &[31][..]));
        assert_eq!(
            (&*pane.reports[0].state, &*pane.reports[1].id),
            ("blocked", "a1")
        );
        assert!(!format!("{:?}", held.panes).contains("hunter2"));
        // One from before kitty 0.51 has no reports.
        assert!(held.panes[0].reports.is_empty());
    }

    #[test]
    fn a_line_read_without_showing_it_is_a_password() {
        let line = LocalModes::ICANON | LocalModes::ISIG;
        let sudo = runs(&[&["sudo", "ls"]]);
        assert_eq!(asks_with(line, &sudo), Asks::Password);
        assert_eq!(asks_with(line | LocalModes::ECHO, &sudo), Asks::No);
        // A shell's line editor, vim, or an ssh that hands every key on.
        assert_eq!(asks_with(LocalModes::ISIG, &sudo), Asks::No);
        assert!(terminal_of(u64::MAX).is_none());
    }

    #[test]
    fn a_prompt_is_known_again_by_its_pane_and_programs() {
        let pane = |id: u64, lines: &[(u64, &str)]| Pane::test(id, Asks::Password, lines);
        let was = pane(1, &[(42, "python3"), (41, "timeout")]);
        assert!(was.waits_still(&pane(1, &[(41, "timeout"), (42, "python3")])));
        assert!(!was.waits_still(&pane(2, &[(41, "timeout"), (42, "python3")])));
        assert!(!was.waits_still(&pane(1, &[(43, "python3"), (41, "timeout")])));
        // An older kitty that tells no process IDs, or not all.
        let mut untold = runs(&[&["sudo"]]);
        untold["id"] = json!(1);
        let untold = Pane::with(&untold, Asks::Password, None).unwrap();
        assert!(!untold.waits_still(&untold));
        assert!(Pane::of(&json!({ "foreground_processes": [] })).is_none());
    }

    #[test]
    fn a_terminal_that_shows_what_is_typed_again_is_noticed() {
        use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
        use rustix::termios::{OptionalActions, tcsetattr};
        let pty = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        grantpt(&pty).unwrap();
        unlockpt(&pty).unwrap();
        let name = ptsname(&pty, Vec::new()).unwrap();
        let terminal = PathBuf::from(name.to_str().unwrap());
        let set = |change: fn(&mut LocalModes)| {
            let mut modes = tcgetattr(&pty).unwrap();
            change(&mut modes.local_modes);
            tcsetattr(&pty, OptionalActions::Now, &modes).unwrap();
        };
        set(|modes| modes.remove(LocalModes::ECHO));
        let mut pane = Pane::test(1, Asks::Password, &[(42, "sudo")]);
        assert!(!pane.reads_alike(), "its terminal isn't known");
        pane.terminal = Some((terminal.clone(), local_modes(&terminal).unwrap()));
        assert!(pane.reads_alike() && pane.hides_a_line());
        // A shell's line editor shows nothing by the terminal's doing either, but reads key by key.
        set(|modes| modes.remove(LocalModes::ICANON));
        assert!(!pane.reads_alike());
        // As it is for npm, or a shell's own line: what is typed there may be shown after all.
        pane.terminal = Some((terminal.clone(), local_modes(&terminal).unwrap()));
        assert!(pane.reads_alike() && !pane.hides_a_line());
        drop(pty);
        assert!(!pane.reads_alike());
    }

    #[test]
    fn what_gets_the_keys_is_told() {
        let front = |programs: &[(u64, &str)]| {
            let list = programs.iter();
            let list: Vec<Value> = list
                .map(|(pid, name)| json!({ "pid": pid, "cmdline": [name] }))
                .collect();
            Reader::of(&json!({ "foreground_processes": list }))
        };
        let less = front(&[(41, "git"), (42, "less")]).unwrap();
        assert!(!less.shell && less.has(&[7, 42]) && !less.has(&[7]));
        assert!(front(&[(40, "-zsh")]).unwrap().shell);
        assert_eq!(front(&[]), None);
    }

    #[test]
    fn a_shell_without_echo_may_take_a_command() {
        let asks = |lines: &[&[&str]]| asks_with(LocalModes::ICANON, &runs(lines));
        for shell in [&["-zsh"][..], &["/bin/dash"], &["bash", "--norc"]] {
            assert!(matches!(asks(&[shell]), Asks::Maybe(_)), "{shell:?}");
        }
        assert!(matches!(asks(&[&["cat"], &["sh"]]), Asks::Maybe(_)));
        // A script's `read -s`.
        assert_eq!(asks(&[&["bash", "/tmp/install.sh"]]), Asks::Password);
        assert_eq!(asks(&[&["sh", "-c", "read -s x"]]), Asks::Password);
    }

    #[test]
    fn a_program_that_asks_for_passwords_is_known_by_name() {
        let asks = |line: &[&str]| asks_with(LocalModes::ISIG, &runs(&[&["zsh"], line]));
        assert_eq!(
            asks(&["/usr/bin/pinentry-curses", "--display"]),
            Asks::Password
        );
        assert_eq!(asks(&["systemd-ask-password", "Password:"]), Asks::Password);
        // It asks for the user's name as well.
        assert!(matches!(asks(&["npm login"]), Asks::Maybe(_)));
        assert!(matches!(
            asks(&["node", "/usr/bin/npm", "login"]),
            Asks::Maybe(_)
        ));
        assert_eq!(asks(&["npm", "run", "dev"]), Asks::No);
        assert_eq!(asks(&["vim", "pinentry-curses"]), Asks::No);
        let shown = asks_with(LocalModes::ECHO, &runs(&[&["pinentry-curses"]]));
        assert_eq!(shown, Asks::No);
    }

    #[test]
    fn a_window_that_cant_be_told_from_one_that_asks_only_may() {
        let pane = |id: u32, title: &str, active: bool| json!({ "id": id, "is_active": active, "title": title });
        let window = |panes: Value| json!({ "tabs": [{ "is_active": true, "windows": panes }] });
        let windows = json!([
            window(json!([pane(1, "~", false), pane(2, "~", true)])),
            window(json!([pane(3, "~", true)])),
            window(json!([pane(4, "sudo", true)])),
        ]);
        let asks = |title: &str, asking: u32| {
            asks_in(&windows, title, |pane| match pane["id"] == asking {
                true => Asks::Password,
                false => Asks::No,
            })
        };
        // Its own prompt is one for sure, and another window's doesn't count once it is known.
        assert_eq!(asks("sudo", 4), Asks::Password);
        assert_eq!(asks("sudo", 2), Asks::No);
        // A shell beside it isn't the prompt, whatever its title is.
        for title in ["~", "changed since"] {
            assert!(matches!(asks(title, 4), Asks::Maybe(_)));
            assert!(matches!(asks(title, 3), Asks::Maybe(_)));
            // Not one behind another tab.
            assert_eq!(asks(title, 1), Asks::No);
        }
    }

    #[test]
    fn the_cursors_line_is_read_whole() {
        let text = "$ echo hi\r\nhi\r\n$ ls x\r\n\r\n\r\n\r\x1b[?25h\x1b[3;7H\x1b[?12h";
        let (screen, short) = command_line(text, 6, 20, true).unwrap();
        assert_eq!(screen, "$ echo hi\nhi\n$ ls x");
        assert_eq!(short.text, "$ ls x");
        assert_eq!(short.before.as_deref(), Some("$ ls x"));
        assert!(!short.above);
        // One that wraps, and one whose last row is just full.
        let text = "$ echo hi\r\nhi\r\n$ echo aaaaaaaaaa bb\rbbbbbbbb cccccccccc \rdddd\r\n\r\n\r\n\r\
                    \x1b[?25h\x1b[5;5H\x1b[?12h";
        let wrapped = line(text, 8);
        assert_eq!(wrapped.text, "$ echo aaaaaaaaaa bbbbbbbbbb cccccccccc dddd");
        assert_eq!(wrapped.before.as_ref(), Some(&wrapped.text));
        let text = "$ echo aaaaaaaaaaaaa\r \r\n\r\n\r\x1b[?25h\x1b[2;1H\x1b[?12h";
        assert_eq!(
            line(text, 4).before.as_deref(),
            Some("$ echo aaaaaaaaaaaaa")
        );
        // The cursor moved to its beginning: all of it still runs.
        let text = "$ echo aaaaaaaaaa bb\rbbbbbbbb\r\n\r\x1b[?25h\x1b[1;3H\x1b[?12h";
        let left = line(text, 3);
        assert_eq!(left.text, "$ echo aaaaaaaaaa bbbbbbbbbb");
        assert_eq!(left.before.as_deref(), Some("$ "));
        // Wide characters take two cells.
        let at = |x: usize| {
            let text = format!("$ echo 日本 é\r\n\r\x1b[?25h\x1b[1;{x}H\x1b[?12h");
            assert_eq!(line(&text, 2).text, "$ echo 日本 é");
            line(&text, 2).before
        };
        assert_eq!(at(14).as_deref(), Some("$ echo 日本 é"));
        assert_eq!(at(10).as_deref(), Some("$ echo 日"));
        assert_eq!(at(9), None);
        // A prompt that isn't plain, and another at the right.
        let text = "~/日本 \u{e0b0} ❯ ls -la      87%\r\n\r\x1b[?25h\x1b[1;18H\x1b[?12h";
        let prompt = line(text, 2);
        assert_eq!(prompt.before.as_deref(), Some("~/日本 \u{e0b0} ❯ ls -la"));
    }

    #[test]
    fn a_command_of_several_lines_is_read_whole() {
        let text = "$ ls\r\na\r\n$ echo one \\\r\n> two \"a\r\n> b\r\n\r\n\r\
                    \x1b[?25h\x1b[5;4H\x1b[?12h";
        assert_eq!(line(text, 7).text, "$ echo one \\\n> two \"a\n> b");
        // With the cursor moved up in it.
        let up = text.replace("[5;4H", "[4;4H");
        assert_eq!(line(&up, 7).text, "$ echo one \\\n> two \"a\n> b");
        // Another program's lines are its own.
        let asks = "one\r\n> two\r\nGo on? [y/N] y\r\n\r\x1b[?25h\x1b[3;15H\x1b[?12h";
        assert_eq!(
            command_line(asks, 4, 20, false).unwrap().1.text,
            "Go on? [y/N] y"
        );
        assert!(continues("> two") && continues("for quote> x") && continues(">"));
        assert!(!continues("$ echo > x") && !continues("~> ls") && !continues(">>> print()"));
    }

    /// The line of a zsh in 20 columns, with what it suggests behind what is typed.
    #[test]
    fn a_suggestion_isnt_on_the_command_line() {
        let zle = |typed, after, grey| Zle {
            typed,
            after,
            grey,
            inserts: true,
            starts: true,
            looked: 0,
        };
        let read = |text: &str, zle: Zle| {
            let (screen, line) = command_line_without(text, 4, 20, true, Some(&zle)).unwrap();
            (screen, line.text)
        };
        let both = |text: &str| (format!("out\n{text}"), text.to_owned());
        let at = |x: usize| format!("\x1b[?25h\x1b[2;{x}H\x1b[5 q");
        // `git status`, of which `git st` is typed.
        let text = format!("out\r\n~ > git status\r\n\r\n\r{}", at(11));
        assert_eq!(read(&text, zle(6, 0, 4)), both("~ > git st"));
        assert_eq!(read(&text, zle(10, 4, 0)), both("~ > git status"));
        // The cursor is further left.
        let left = format!("out\r\n~ > git status\r\n\r\n\r{}", at(8));
        assert_eq!(read(&left, zle(6, 3, 4)), both("~ > git st"));
        // Over two rows, with a list of files below, which stays.
        let long = format!(
            "out\r\n~ > git status --sho\rrt --branch\r\na  b\r{}",
            at(11)
        );
        assert_eq!(read(&long, zle(6, 0, 21)), both("~ > git st\na  b"));
        // More than there is.
        assert_eq!(read(&text, zle(6, 0, 400)), both("~ > git st"));
        // What a program shows is its own.
        let program = command_line_without(&text, 4, 20, false, Some(&zle(6, 0, 4))).unwrap();
        assert_eq!(program.1.text, "~ > git status");
    }

    /// What a bash 5.2 draws in 40 columns with `horizontal-scroll-mode`.
    #[test]
    fn a_line_whose_end_isnt_drawn_is_known() {
        let cut = |rows: &str, y: usize| {
            let text = format!("{rows}\x1b[?25h\x1b[{y};3H\x1b[?12h");
            let height = rows.matches('\r').count();
            command_line(&text, height, 40, true).unwrap().1.cut
        };
        // With rows below it, and in the last one.
        let home = "$ echo one two three four five six seve>";
        assert!(cut(&format!("{home}\r\n\r"), 1) && cut(&format!("{home}\r"), 1));
        assert!(cut("< three four five six seven eight nine >\r", 1));
        // Counted in bytes.
        for row in [
            "$ echo äöü äöü äöü äöü äö>",
            "$ echo 漢字漢字漢字漢字漢字\u{fffd}>",
            "<\u{fffd}字 漢字漢字 漢字 漢字字 漢字",
        ] {
            assert!(cut(&format!("{row}\r\n\r"), 1), "{row}");
        }
        // It stays so above the line that goes on after an open quote.
        let quote = "$ echo \"one two three four five six sev>\r\n> more \"\r\n\r";
        assert!(cut(quote, 2));
        // Its end shows, or it is short, or goes on in the next row.
        for rows in [
            "<ht nine ten eleven twelve\r\n\r",
            "$ cat a >\r\n\r",
            "$ xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx>\ry\r\n\r",
            "$ xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\rxx >\r\n\r",
        ] {
            assert!(!cut(rows, 1), "{rows}");
        }
        // Another program's line is its own.
        let text = format!("{home}\r\x1b[?25h\x1b[1;3H\x1b[?12h");
        assert!(!command_line(&text, 1, 40, false).unwrap().1.cut);
    }

    #[test]
    fn a_line_taller_than_the_screen_says_so() {
        let text = "$ ls\r\n$ echo w00 w01 w02 w\r03 w04 w05 w06 w07 w\r08 w09 w10\r\
                    \x1b[?25h\x1b[2;12H\x1b[?12h";
        let tall = line(text, 2);
        assert!(tall.above);
        assert_eq!(tall.text, "03 w04 w05 w06 w07 w08 w09 w10");
        assert!(!line(&text.replace("[2;", "[3;"), 3).above);
        // No cursor: nothing is claimed.
        assert!(command_line("$ ls\r", 1, 20, true).is_none());
        assert!(command_line("$ ls\r\x1b[?25h\x1b[9;1H", 1, 20, true).is_none());
    }

    #[test]
    fn frames() {
        let frame = b"junk\x1bP@kitty-cmd{\"ok\": true}\x1b\\more";
        assert_eq!(unframe(frame), Some(&b"{\"ok\": true}"[..]));
        assert_eq!(unframe(b"\x1bP@kitty-cmd{\"ok\""), None);
    }

    fn process(pid: u64, parent: u64, name: &str) -> Process {
        Process {
            pid,
            parent,
            name: name.into(),
            shell: SHELLS.contains(&name),
        }
    }

    #[test]
    fn a_window_is_idle_only_when_every_pane_waits_at_its_prompt() {
        let kitty = process(1, 0, "kitty");
        let shells = [
            kitty.clone(),
            process(10, 1, "zsh"),
            process(20, 1, "bash"),
            process(30, 1, "fish"),
        ];
        let pane = |pid: u64, title: &str, line: &[&str]| {
            json!({ "pid": pid, "title": title, "at_prompt": true,
                    "foreground_processes": [{ "pid": pid, "cmdline": line }] })
        };
        let one = |panes: Vec<Value>| json!([{ "tabs": [{ "windows": panes }] }]);
        let idle = || {
            json!([{ "tabs": [
                { "windows": [pane(10, "~", &["/usr/bin/zsh"]), pane(20, "b", &["/bin/bash", "--posix"])] },
                { "windows": [pane(30, "c", &["-fish"])] },
            ] }])
        };
        let ends = |windows: &Value, more: &[Process]| {
            let all: Vec<Process> = shells.iter().chain(more).cloned().collect();
            ends_in(windows, "~", &all).unwrap()
        };
        let idle_ends = Ends::default();
        assert!(idle_ends.nothing());
        assert_eq!(ends(&idle(), &[]), idle_ends);
        // A program in a pane of another tab; what it started itself comes and goes.
        let mut windows = idle();
        windows[0]["tabs"][1]["windows"][0]["at_prompt"] = json!(false);
        windows[0]["tabs"][1]["windows"][0]["foreground_processes"] =
            json!([{ "pid": 40, "cmdline": ["sudo", "pacman", "-Syu"] }]);
        let update = [process(40, 30, "sudo"), process(41, 40, "pacman")];
        assert_eq!(ends(&windows, &update), Ends::test(&[(40, "sudo")], false));
        // An ssh whose far shell is at its prompt, and a job in the background.
        windows = idle();
        windows[0]["tabs"][1]["windows"][0]["foreground_processes"] =
            json!([{ "pid": 40, "cmdline": ["ssh", "host"] }]);
        assert_eq!(
            ends(&windows, &[process(40, 30, "ssh")]),
            Ends::test(&[(40, "ssh")], false)
        );
        let rsync = Ends::test(&[(50, "rsync")], false);
        assert_eq!(ends(&idle(), &[process(50, 20, "rsync")]), rsync);
        // In a shell started from the shell, and a script, whose steps aren't told.
        let nested = [process(50, 70, "rsync"), process(70, 20, "bash")];
        assert_eq!(ends(&idle(), &nested), rsync);
        let mut script = [process(50, 70, "rsync"), process(70, 20, "bash")];
        script[1].shell = false;
        assert_eq!(ends(&idle(), &script), Ends::test(&[(70, "bash")], false));
        // The program is what the window was opened with.
        let vim = one(vec![pane(60, "~", &["vim"])]);
        assert_eq!(
            ends(&vim, &[process(60, 1, "vim")]),
            Ends::test(&[(60, "vim")], false)
        );
        let untold = Ends::test(&[], true);
        // What isn't told counts as running, by no name: no prompt marked, a script, no process list.
        for (key, value) in [
            ("at_prompt", json!(null)),
            ("at_prompt", json!(false)),
            ("foreground_processes", json!([])),
            (
                "foreground_processes",
                json!([{ "pid": 10, "cmdline": ["zsh", "x.sh"] }]),
            ),
            ("pid", json!(null)),
        ] {
            let mut windows = one(vec![pane(10, "~", &["zsh"])]);
            assert_eq!(ends(&windows, &[]), idle_ends);
            windows[0]["tabs"][0]["windows"][0][key] = value;
            assert_eq!(ends(&windows, &[]), untold, "{key}");
        }
        assert_eq!(ends_in(&idle(), "~", &[]), Some(untold.clone()));
        assert_eq!(ends_in(&json!([]), "~", &shells), None);
        // Two windows: the one meant counts, and any when that can't be told.
        let mut two = one(vec![pane(10, "~", &["zsh"])]);
        let mut busy = one(vec![pane(20, "b", &["bash"])]);
        busy[0]["tabs"][0]["windows"][0]["at_prompt"] = json!(false);
        two.as_array_mut().unwrap().push(busy[0].clone());
        assert_eq!(ends(&two, &[]), idle_ends);
        two[1]["tabs"][0]["windows"][0]["title"] = json!("~");
        assert_eq!(ends(&two, &[]), untold);
    }

    #[test]
    fn a_loop_typed_into_the_shell_is_one_command_all_along() {
        let shell = process(10, 1, "bash");
        let now = |line: &str, in_front: (u64, &str), more: &[Process]| {
            let pane = json!({ "pid": 10, "title": "~", "at_prompt": false,
                "last_reported_cmdline": line,
                "foreground_processes": [{ "pid": in_front.0, "cmdline": [in_front.1] }] });
            let all: Vec<Process> = [std::slice::from_ref(&shell), more].concat();
            ends_in(&json!([{ "tabs": [{ "windows": [pane] }] }]), "~", &all).unwrap()
        };
        let line = "poll() { while true; do sleep 2; done; }; poll";
        let sleeping = |pid| now(line, (pid, "sleep"), &[process(pid, 10, "sleep")]);
        let between = now(line, (10, "bash"), &[]);
        assert_eq!(sleeping(40).told(), "sleep is running");
        assert_eq!(between.told(), "a command typed into the shell is running");
        // Not idle at any moment, and the same whenever it is looked at.
        assert!(!between.nothing() && !sleeping(40).nothing());
        for is in [sleeping(40), sleeping(41), between.clone(), Ends::default()] {
            assert!(sleeping(40).covers(&is), "{is:?}");
        }
        // Between two with none seen, it holds only while still none runs.
        assert!(between.covers(&between) && between.covers(&Ends::default()));
        assert!(!between.covers(&sleeping(40)));
        // Another program than the one told of, also of the same command.
        let asks = "read -p go; sudo pacman -Syu";
        let waits = now(asks, (10, "bash"), &[]);
        assert_eq!(waits.told(), "a command typed into the shell is running");
        assert!(!waits.covers(&now(asks, (50, "sudo"), &[process(50, 10, "sudo")])));
        let make = [process(50, 10, "make")];
        assert!(!sleeping(40).covers(&now(line, (50, "make"), &make)));
        // One that wasn't named on the card ends with it, but its next round wasn't told of.
        let five = |last| {
            let more = [(20, "a"), (21, "b"), (22, "c"), (last, "d")];
            let more = more.map(|(pid, name)| process(pid, 10, name));
            now(line, (last, "d"), &more)
        };
        assert_eq!(five(23).told(), "these are running: a, b, c and 1 more");
        assert!(five(23).covers(&five(23)) && !five(23).covers(&five(24)));
        // The line isn't told, nor its hash.
        assert!(!format!("{waits:?}").contains("pacman"));
        assert!(format!("{waits:?}").contains("line: (a command line)"));
        // Another command, whatever it runs, and one that isn't known.
        for other in [
            now("while true; do sleep 9; done", (10, "bash"), &[]),
            now("sleepy", (43, "sleep"), &[process(43, 10, "sleep")]),
            now("vim notes", (44, "vim"), &[process(44, 10, "vim")]),
            now("", (10, "bash"), &[]),
        ] {
            assert!(!sleeping(40).covers(&other), "{other:?}");
            assert!(!between.covers(&other), "{other:?}");
        }
        assert_eq!(now("", (10, "bash"), &[]), Ends::test(&[], true));
        // A program typed by its name and typed again is another one.
        let build = |pid| {
            now(
                "/usr/bin/make -j4",
                (pid, "make"),
                &[process(pid, 10, "make")],
            )
        };
        assert!(build(60).covers(&build(60)) && !build(60).covers(&build(61)));
        // Beside a program in the background, both are told.
        let rsync = process(70, 10, "rsync");
        let both = now(line, (10, "bash"), std::slice::from_ref(&rsync));
        assert_eq!(
            both.told(),
            "rsync is running, and a command typed into the shell"
        );
        // Who agreed to the program in the background alone didn't agree to the loop.
        assert!(!Ends::test(&[(70, "rsync")], false).covers(&both));
        let sleeps = |pid| {
            now(
                line,
                (pid, "sleep"),
                &[rsync.clone(), process(pid, 10, "sleep")],
            )
        };
        assert!(both.covers(&both) && !both.covers(&sleeps(45)));
        assert!(sleeps(45).covers(&sleeps(46)) && sleeps(45).covers(&both));
    }

    #[test]
    fn an_approved_end_covers_what_is_left_of_it() {
        let ends = Ends::test;
        let build = ends(&[(40, "make"), (41, "tee")], false);
        for less in [build.clone(), ends(&[(40, "make")], false), Ends::default()] {
            assert!(build.covers(&less), "{less:?}");
        }
        for other in [
            ends(&[(40, "make"), (52, "vim")], false),
            // Started again.
            ends(&[(52, "make")], false),
            ends(&[], true),
            ends(&[(40, "make")], true),
        ] {
            assert!(!build.covers(&other), "{other:?}");
        }
        let untold = ends(&[], true);
        assert!(untold.covers(&untold) && untold.covers(&Ends::default()));
        assert!(!untold.covers(&ends(&[(40, "make")], true)));
        // In words.
        assert_eq!(untold.told(), "it can't be told what is running");
        assert_eq!(
            ends(&[(1, "vim"), (2, "vim")], false).told(),
            "vim is running"
        );
        assert_eq!(build.told(), "these are running: make, tee");
        assert_eq!(
            ends(&[(1, "a"), (2, "b"), (3, "c"), (4, "d")], true).told(),
            "these are running: a, b, c and 1 more, and maybe more"
        );
    }

    #[test]
    fn the_pane_in_use_and_its_program() {
        let mut ls = json!([
            { "is_focused": false, "tabs": [
                { "is_active": false, "windows": [{ "cwd": "/tmp", "title": "notes" }] },
                { "is_active": true, "windows": [
                    { "is_active": false, "cwd": "/etc", "title": "etc" },
                    { "is_active": true, "cwd": "/home/u/src", "title": "notes",
                      "foreground_processes": [{ "cmdline": ["/usr/bin/nvim", "notes.md"] }] }
                ] }
            ] }
        ]);
        // The only window, whatever its title is by now.
        let pane = pane_of(&ls, "~/src").unwrap();
        assert_eq!(pane["cwd"], "/home/u/src");
        assert_eq!(program(pane).as_deref(), Some("nvim notes.md"));
        let shell = json!({ "foreground_processes": [{ "cmdline": ["-zsh"] }] });
        assert_eq!(program(&shell), None);

        // A second window of the same kitty, which the person uses now: it isn't the agent's.
        let other = json!({ "is_focused": true, "tabs": [
            { "is_focused": true, "windows": [{ "is_focused": true, "cwd": "/", "title": "top" }] }
        ] });
        ls.as_array_mut().unwrap().push(other);
        assert_eq!(pane_of(&ls, "notes").unwrap()["cwd"], "/home/u/src");
        assert_eq!(pane_of(&ls, "top").unwrap()["cwd"], "/");
        // A title of neither, or of both: no guess.
        let unknown = pane_of(&ls, "etc").unwrap_err();
        assert!(unknown.contains("2 windows"), "{unknown}");
        ls[1]["tabs"][0]["windows"][0]["title"] = json!("notes");
        assert!(pane_of(&ls, "notes").is_err());
        assert!(pane_of(&json!([]), "notes").is_err());
    }
}
