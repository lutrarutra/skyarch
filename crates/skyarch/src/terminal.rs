//! `skyarch terminal SOCKET`: what runs in the window where the agent's commands are seen. `skyarchd` starts it
//! in the person's default terminal and tells it what to run ([`skyarch_tools::terminal`]).
//!
//! Each command gets a terminal of its own (a pty) between this one and itself. So all it prints is shown as it
//! comes and kept for the agent, the person can type to it, and nothing it leaves behind can write into the window
//! afterwards. When it ends, whatever it started ends too: this process adopts what its commands let go of
//! (`PR_SET_CHILD_SUBREAPER`), so nothing gets away by starting a session of its own.
//!
//! A command gets an environment made for it, without what the desktop's may hold, and one that only looks is held
//! to that by the kernel.

// Signals, `prctl` and `pre_exec`: system calls without a safe wrapper in std or rustix.
#![allow(unsafe_code)]

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, BufReader, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{Mode, OFlags};
use rustix::process::{Pid, Signal, WaitOptions, kill_process, waitpid};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{
    LocalModes, OptionalActions, Termios, Winsize, tcgetattr, tcgetwinsize, tcsetattr, tcsetwinsize,
};
use skyarch_confine::Confinement;
use skyarch_models::agents::Agent;
use skyarch_models::own::Passing;
use skyarch_models::terminal::{self as coding, Found, Stand, Telling};
use skyarch_tools::terminal::{
    Develop, Ended, Looks, News, Order, PASSED_ON, Run, Stands, line, next,
};

/// How often everything is looked at while nothing comes.
const LOOK: Duration = Duration::from_millis(50);
/// How often the daemon is told how a command goes on.
const TELL: Duration = Duration::from_millis(500);
/// How long a command has to end by itself once it is asked to.
const GRACE: Duration = Duration::from_secs(2);
/// How long what is left of it is looked for and ended.
const CLEARING: Duration = Duration::from_secs(2);
/// How long its last words are waited for.
const LAST_WORDS: Duration = Duration::from_millis(100);

/// What a command gets of this process's environment. Neither the display (a program with a window is for the
/// agent's `launch`) nor anything unknown, which may be a key.
const KEPT: [&str; 22] = [
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "LC_CTYPE",
    "LC_MESSAGES",
    "LC_TIME",
    "LC_NUMERIC",
    "TZ",
    "TERM",
    "TERMINFO",
    "COLORTERM",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "SSH_AUTH_SOCK",
];
/// Of those, what one that only looks gets.
const KEPT_LOOKING: [&str; 10] = [
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "LC_CTYPE",
    "LC_MESSAGES",
    "LC_TIME",
    "LC_NUMERIC",
    "TZ",
    "TERM",
    "TERMINFO",
];

/// Runs what the daemon says on `socket`, until the window is closed.
pub fn run(socket: &Path) -> io::Result<()> {
    let link = UnixStream::connect(socket)?;
    let orders = orders(link.try_clone()?);
    // SAFETY: neither call touches memory. The commands this starts set both signals back.
    unsafe {
        // Closing the window is noticed by its input ending, and what runs is ended first.
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
        libc::signal(libc::SIGTERM, libc::SIG_IGN);
        libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1);
    }
    let screen = Screen::take()?;
    screen.title("Commands of the agent");
    let mut terminal = Terminal {
        screen,
        link,
        orders,
        waiting: VecDeque::new(),
    };
    let mut hidden = false;
    let mut next = None;
    loop {
        let order = match next.take() {
            Some(order) => order,
            None => terminal.order()?,
        };
        match order {
            Next::Order(Order::Run(run)) => {
                terminal.screen.title(&title(run.terminal));
                if !hidden {
                    // Not before: the daemon looks which program this is as it connects. From here on no command
                    // can look into this process or take its connection.
                    // SAFETY: as above.
                    unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0) };
                    hidden = true;
                }
                let ended = terminal.carry_out(&run)?;
                // A daemon that is gone is noticed as the next order is waited for.
                let _ = terminal
                    .link
                    .write_all(line(&News::Ended(ended)).as_bytes());
            }
            Next::Order(Order::Develop(develop)) => {
                // SAFETY: as above.
                unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0) };
                let Some(ended) = terminal.develop(&develop)? else {
                    return Ok(());
                };
                let failed = ended.failed.clone();
                let _ = terminal
                    .link
                    .write_all(line(&News::Ended(ended)).as_bytes());
                let why = match failed {
                    Some(why) => format!("{} couldn't be started: {why}", develop.name),
                    None => format!("{} has ended", develop.name),
                };
                terminal.rest(&why)?;
                return Ok(());
            }
            Next::Order(Order::Stop) => {}
            Next::Order(Order::Close) | Next::Closed => return Ok(()),
            Next::Order(Order::Over(why)) => next = Some(terminal.rest(&why)?),
            Next::Gone => {
                terminal.rest("skyarch has stopped")?;
                return Ok(());
            }
        }
    }
}

/// The window's title, by which several are told apart.
fn title(number: u32) -> String {
    match number {
        0 | 1 => "Commands of the agent".into(),
        _ => format!("Commands of the agent {number}"),
    }
}

/// The daemon's orders, read off this thread.
fn orders(link: UnixStream) -> Receiver<Order> {
    let (to, orders) = mpsc::channel();
    thread::spawn(move || {
        let mut from = BufReader::new(link);
        while let Ok(Some(order)) = next(&mut from) {
            if to.send(order).is_err() {
                break;
            }
        }
    });
    orders
}

/// What comes next while nothing runs.
enum Next {
    Order(Order),
    /// The person closed the window.
    Closed,
    /// The daemon is gone.
    Gone,
}

/// How a command is to end before its end.
#[derive(Clone, Copy, PartialEq)]
enum End {
    Stop,
    TooLong,
    /// The window was closed, or the daemon has gone: nobody hears of it.
    Left,
}

struct Terminal {
    screen: Screen,
    link: UnixStream,
    orders: Receiver<Order>,
    /// What came while a command ran.
    waiting: VecDeque<Order>,
}

impl Terminal {
    /// Nothing more comes for now: says why, and stays to be read until the person closes the window, the daemon
    /// does, or it has another command.
    fn rest(&mut self, why: &str) -> io::Result<Next> {
        let screen = &mut self.screen;
        screen.title("Commands of the agent (over)");
        screen
            .write(format!("{DIM}{why}. Press Enter to close this window.{END}\r\n").as_bytes())?;
        loop {
            if let Ok(order @ (Order::Run(_) | Order::Close)) = self.orders.try_recv() {
                return Ok(Next::Order(order));
            }
            match screen.typed(Duration::from_millis(100))? {
                Some(typed) if !typed.iter().any(|key| b"\r\n\x04".contains(key)) => {}
                _ => return Ok(Next::Closed),
            }
        }
    }

    fn order(&mut self) -> io::Result<Next> {
        loop {
            if let Some(order) = self.waiting.pop_front() {
                return Ok(Next::Order(order));
            }
            match self.orders.try_recv() {
                Ok(order) => return Ok(Next::Order(order)),
                Err(TryRecvError::Disconnected) => return Ok(Next::Gone),
                Err(TryRecvError::Empty) => {}
            }
            // What is typed while nothing runs is for nobody.
            if self.screen.typed(LOOK)?.is_none() {
                return Ok(Next::Closed);
            }
        }
    }

    fn carry_out(&mut self, run: &Run) -> io::Result<Ended> {
        self.screen.begins(run)?;
        let started = Instant::now();
        let mut ended = Ended {
            number: run.number,
            ..Ended::default()
        };
        let (mut child, pty) = match start(run, self.screen.size()) {
            Ok(started) => started,
            Err(why) => {
                self.screen.ends(&format!("not started: {why}"), false)?;
                ended.failed = Some(why);
                return Ok(ended);
            }
        };
        let mut printed = Printed::default();
        let end = self.follow(run, &mut child, &pty, &mut printed, started)?;
        let status = match end {
            None => child.try_wait()?,
            Some(_) => self.ask_to_end(&mut child, &pty, &mut printed, run.looks.is_some())?,
        };
        if end.is_none() {
            self.last_words(&pty, &mut printed, run.looks.is_some())?;
        }
        // Closed first: what waits at it (sudo, for a password) ends with it, also where it is another user's.
        drop(pty);
        let status = clear(&mut child, status);
        ended.code = status.and_then(|s| s.code());
        ended.signal = status.and_then(|s| s.signal());
        ended.stopped = matches!(end, Some(End::Stop | End::Left));
        ended.too_long = end == Some(End::TooLong);
        ended.ms = started.elapsed().as_millis() as u64;
        self.screen.show_rest();
        self.screen.recover(&printed);
        let (said, well) = outcome(&ended);
        self.screen.ends(&said, well)?;
        (ended.output, ended.left_out) = printed.told();
        Ok(ended)
    }

    /// Passes on what is typed and what is printed until the command ends (`None`), or has to.
    fn follow(
        &mut self,
        run: &Run,
        child: &mut Child,
        pty: &Pty,
        printed: &mut Printed,
        started: Instant,
    ) -> io::Result<Option<End>> {
        let mut told = Instant::now();
        let mut last = None;
        loop {
            self.screen.fit(pty);
            if pty.has_output(&self.screen.input)?
                && let Some(part) = pty.read()
            {
                printed.add(&part);
                self.screen.show(&part, run.looks.is_some());
            }
            match self.screen.typed(Duration::ZERO) {
                Ok(Some(typed)) => pty.type_in(&typed),
                _ => return Ok(Some(End::Left)),
            }
            match self.orders.try_recv() {
                Ok(Order::Stop) => return Ok(Some(End::Stop)),
                Ok(order @ (Order::Close | Order::Over(_))) => {
                    self.waiting.push_back(order);
                    return Ok(Some(End::Stop));
                }
                // One at a time: the daemon waits for this one.
                Ok(order @ (Order::Run(_) | Order::Develop(_))) => self.waiting.push_back(order),
                Err(TryRecvError::Disconnected) => return Ok(Some(End::Left)),
                Err(TryRecvError::Empty) => {}
            }
            if started.elapsed() >= Duration::from_secs(run.seconds) {
                return Ok(Some(End::TooLong));
            }
            if has_ended(child)? {
                return Ok(None);
            }
            if told.elapsed() >= TELL {
                told = Instant::now();
                let now = (printed.last(), pty.hides());
                if last.as_ref() != Some(&now) {
                    let news = News::Goes {
                        last: now.0.clone(),
                        password: now.1,
                    };
                    if self.link.write_all(line(&news).as_bytes()).is_err() {
                        return Ok(Some(End::Left));
                    }
                    last = Some(now);
                }
            }
        }
    }

    /// Runs a developer agent for the person, as they would in a terminal, and tells the daemon how it stands for as
    /// long as there is one. It ends by itself or with the window, which is `None`.
    fn develop(&mut self, develop: &Develop) -> io::Result<Option<Ended>> {
        let failed = |why: String| {
            Ok(Some(Ended {
                failed: Some(why),
                ..Ended::default()
            }))
        };
        let Some(agent) = Agent::find(&develop.agent) else {
            return failed(format!("no agent {}", develop.agent));
        };
        let found = Found {
            agent,
            program: PathBuf::from(&develop.program),
            own: develop.own,
        };
        let hears = Hears::new().ok();
        let begins = |telling: bool, size: Option<Winsize>| {
            let telling = hears.as_ref().filter(|_| telling);
            let telling = telling.map(|hears| Telling {
                skyarch: &hears.skyarch,
                socket: &hears.socket,
                folder: hears.folder.path(),
            });
            let mut command = crate::coding::developer(&found, &develop.task, None, telling, false)
                .map_err(|e| io::Error::other(e.to_string()))?;
            command
                .current_dir(&develop.folder)
                .env("PWD", &develop.folder);
            if develop.icons {
                command.env(skyarch_draw::guide::GIVEN, "1");
            }
            spawn(&mut command, size)
        };
        let started = Instant::now();
        let (mut child, mut pty) = match begins(true, self.screen.size()) {
            Ok(began) => began,
            Err(e) => return failed(e.to_string()),
        };
        let mut stand = Standing::new(coding::tells_all(agent), Instant::now());
        let mut again = develop.own;
        loop {
            self.screen.fit(&pty);
            if pty.has_output(&self.screen.input)?
                && let Some(part) = pty.read()
            {
                self.screen.write(&part)?;
                stand.shows(Instant::now());
            }
            match self.screen.typed(Duration::ZERO) {
                Ok(Some(typed)) => pty.type_in(&typed),
                // It is told that its terminal is gone, as by any other.
                _ => return Ok(None),
            }
            while let Some(told) = hears.as_ref().and_then(Hears::next) {
                stand.says(told);
            }
            if let Some(now) = stand.news(Instant::now()) {
                // It goes on without a daemon.
                let _ = self.link.write_all(line(&News::Stands(now)).as_bytes());
            }
            if let Some(status) = child.try_wait()? {
                self.last_words(&pty, &mut Printed::default(), false)?;
                // An older one of the person's may not know what it is to tell by.
                let soon = started.elapsed() < Duration::from_secs(5);
                if again && soon && !status.success() && !stand.said {
                    again = false;
                    (child, pty) = match begins(false, self.screen.size()) {
                        Ok(began) => began,
                        Err(e) => return failed(e.to_string()),
                    };
                    stand = Standing::new(false, Instant::now());
                    continue;
                }
                self.screen.write(LEAVES)?;
                return Ok(Some(Ended {
                    code: status.code(),
                    signal: status.signal(),
                    ms: started.elapsed().as_millis() as u64,
                    ..Ended::default()
                }));
            }
        }
    }

    /// Asks the command to end as closing a terminal and Ctrl+C would, and gives it a moment for that.
    fn ask_to_end(
        &mut self,
        child: &mut Child,
        pty: &Pty,
        printed: &mut Printed,
        plain: bool,
    ) -> io::Result<Option<ExitStatus>> {
        // Its session's process group is its own number.
        if let Some(group) = pid(child.id()) {
            let _ = rustix::process::kill_process_group(group, Signal::TERM);
        }
        if let Ok(front) = rustix::termios::tcgetpgrp(&pty.master) {
            let _ = rustix::process::kill_process_group(front, Signal::INT);
            let _ = rustix::process::kill_process_group(front, Signal::TERM);
        }
        let until = Instant::now() + GRACE;
        while Instant::now() < until {
            if pty.has_output(&self.screen.input)?
                && let Some(part) = pty.read()
            {
                printed.add(&part);
                self.screen.show(&part, plain);
            }
            if has_ended(child)? {
                break;
            }
        }
        child.try_wait()
    }

    /// Shows what was printed right before the end.
    fn last_words(&mut self, pty: &Pty, printed: &mut Printed, plain: bool) -> io::Result<()> {
        let until = Instant::now() + LAST_WORDS;
        while Instant::now() < until {
            match pty.ready()?.then(|| pty.read()).flatten() {
                Some(part) => {
                    printed.add(&part);
                    self.screen.show(&part, plain);
                }
                None => break,
            }
        }
        Ok(())
    }
}

/// Sets back what a program that ended badly may have left on: the other screen, the mouse, pasting, a hidden
/// pointer, and how keys are told.
const LEAVES: &[u8] =
    b"\x1b[?1049l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[<u\x1b[?25h\x1b[0m\r\n";

/// Where a developer agent says how it stands: a socket in a folder in memory, which is gone with this.
struct Hears {
    listener: UnixListener,
    socket: PathBuf,
    folder: Passing,
    skyarch: PathBuf,
}

impl Hears {
    fn new() -> io::Result<Hears> {
        let folder = Passing::new("coding").map_err(|e| io::Error::other(e.to_string()))?;
        let socket = folder.path().join("tell");
        let listener = UnixListener::bind(&socket)?;
        listener.set_nonblocking(true)?;
        Ok(Hears {
            listener,
            socket,
            folder,
            skyarch: std::env::current_exe()?,
        })
    }

    fn next(&self) -> Option<Stand> {
        let (mut stream, _) = self.listener.accept().ok()?;
        stream.set_nonblocking(false).ok()?;
        stream
            .set_read_timeout(Some(Duration::from_millis(200)))
            .ok()?;
        let mut said = [0; 16];
        let count = stream.read(&mut said).ok()?;
        Stand::find(std::str::from_utf8(&said[..count]).ok()?)
    }
}

/// How a developer agent stands: by what it says, and where it doesn't say all, by whether anything still changes
/// in its terminal. All of them show that they are at work by something that moves.
struct Standing {
    /// Whether it says all of it, once it has said anything.
    tells_all: bool,
    said: bool,
    now: Stands,
    /// What the daemon was told last.
    told: Option<Stands>,
    /// When something was last shown, and since when that goes on without a pause.
    shown: Instant,
    since: Instant,
}

impl Standing {
    /// So long nothing changes while it is at work.
    const QUIET: Duration = Duration::from_secs(20);
    /// So long something does before that is more than what the person types.
    const BUSY: Duration = Duration::from_secs(5);
    const PAUSE: Duration = Duration::from_millis(1500);

    fn new(tells_all: bool, at: Instant) -> Standing {
        Standing {
            tells_all,
            said: false,
            now: Stands::Works,
            told: None,
            shown: at,
            since: at,
        }
    }

    fn shows(&mut self, at: Instant) {
        if at.duration_since(self.shown) > Self::PAUSE {
            self.since = at;
        }
        self.shown = at;
    }

    fn says(&mut self, stand: Stand) {
        self.said = true;
        self.now = match stand {
            Stand::Works => Stands::Works,
            Stand::Finished => Stands::Finished,
            Stand::Waits => Stands::Waits,
            Stand::Failed => Stands::Failed,
        };
        // What it shows from here on counts.
        self.since = self.shown;
    }

    /// How it stands `at` that time, if that is new.
    fn news(&mut self, at: Instant) -> Option<Stands> {
        if !(self.tells_all && self.said) {
            let quiet = at.duration_since(self.shown) >= Self::QUIET;
            let busy = self.shown.duration_since(self.since) >= Self::BUSY;
            if self.now == Stands::Works && quiet {
                self.now = Stands::Quiet;
            } else if self.now != Stands::Works && busy && !quiet {
                self.now = Stands::Works;
            }
        }
        (self.told != Some(self.now)).then(|| {
            self.told = Some(self.now);
            self.now
        })
    }
}

/// How it went, in words, and whether well.
fn outcome(ended: &Ended) -> (String, bool) {
    let took = match ended.ms {
        ms @ 0..60_000 => format!("{}.{} s", ms / 1000, ms % 1000 / 100),
        ms => format!("{} min {} s", ms / 60_000, ms % 60_000 / 1000),
    };
    match (ended.stopped, ended.too_long, ended.code, ended.signal) {
        (true, ..) => (format!("stopped after {took}"), false),
        (_, true, ..) => (format!("ended at its time limit, {took}"), false),
        (_, _, Some(0), _) => (format!("done in {took}"), true),
        (_, _, Some(code), _) => (format!("exit code {code}, {took}"), false),
        (_, _, _, Some(signal)) => (format!("ended by signal {signal}, {took}"), false),
        _ => (format!("ended, {took}"), false),
    }
}

/// Whether `child` has ended, which stays to be asked of it.
fn has_ended(child: &mut Child) -> io::Result<bool> {
    // std keeps the status.
    Ok(child.try_wait()?.is_some())
}

fn pid(number: u32) -> Option<Pid> {
    i32::try_from(number).ok().and_then(Pid::from_raw)
}

/// Ends all that is left of a command, and gives how the command itself ended.
fn clear(child: &mut Child, mut status: Option<ExitStatus>) -> Option<ExitStatus> {
    let until = Instant::now() + CLEARING;
    loop {
        if status.is_none() {
            status = child.try_wait().ok().flatten();
        }
        let left = descendants(std::process::id());
        for process in &left {
            let _ = kill_process(*process, Signal::KILL);
        }
        for process in left {
            // The command itself is waited for above, or its end would be lost.
            if Some(process) != pid(child.id()) || status.is_some() {
                let _ = waitpid(Some(process), WaitOptions::NOHANG);
            }
        }
        if (status.is_some() && descendants(std::process::id()).is_empty())
            || Instant::now() >= until
        {
            return status;
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// The processes that `of` started, and those started by them. What lets go of its parent becomes this
/// process's child.
fn descendants(of: u32) -> Vec<Pid> {
    let parents: Vec<(u32, u32)> = std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let process: u32 = entry.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(entry.path().join("stat")).ok()?;
            let rest = &stat[stat.rfind(')')? + 1..];
            Some((process, rest.split_whitespace().nth(1)?.parse().ok()?))
        })
        .collect();
    let mut found = vec![of];
    let mut at = 0;
    while at < found.len() {
        let parent = found[at];
        let children = parents.iter().filter(|(_, p)| *p == parent);
        found.extend(children.map(|(process, _)| *process));
        at += 1;
    }
    found.into_iter().skip(1).filter_map(pid).collect()
}

/// Starts `run` in a terminal of its own, of this size.
fn start(run: &Run, size: Option<Winsize>) -> Result<(Child, Pty), String> {
    let mut command = Command::new("/usr/bin/bash");
    command
        .args(["--noprofile", "--norc", "-c", &run.script])
        .current_dir(&run.folder)
        .env_clear()
        .envs(environment(run.looks.is_some()));
    if let Some(looks) = &run.looks {
        let confined = confinement(looks).and_then(|c| c.on(&mut command));
        confined.map_err(|e| e.to_string())?;
    }
    spawn(&mut command, size).map_err(|e| e.to_string())
}

/// Starts `command` in a session and a terminal of its own, of this size.
fn spawn(command: &mut Command, size: Option<Winsize>) -> io::Result<(Child, Pty)> {
    let pty = Pty::open(size)?;
    let inside = pty.inside()?;
    let stdio = || inside.try_clone().map(Stdio::from);
    command.stdin(stdio()?).stdout(stdio()?).stderr(stdio()?);
    // SAFETY: between fork and exec only system calls are made, whose errors don't allocate.
    unsafe {
        command.pre_exec(|| {
            rustix::process::setsid()?;
            rustix::process::ioctl_tiocsctty(rustix::stdio::stdin())?;
            for signal in [libc::SIGHUP, libc::SIGTERM, libc::SIGPIPE] {
                libc::signal(signal, libc::SIG_DFL);
            }
            // The daemon's connection and this window's terminal among them.
            let flags = libc::CLOSE_RANGE_CLOEXEC as libc::c_int;
            if libc::close_range(3, libc::c_uint::MAX, flags) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = command.spawn()?;
    Ok((child, pty))
}

/// What the kernel lets a command do that only looks: see [`Looks`].
fn confinement(looks: &Looks) -> skyarch_confine::Result<Confinement> {
    let mut confinement = Confinement::new()?
        .run("/usr")?
        .read("/etc")?
        .read(&looks.folder)?;
    if looks.system {
        for path in ["/proc", "/sys", "/var/lib/pacman"] {
            confinement = confinement.read_if_there(path)?;
        }
    }
    Ok(confinement)
}

/// What a command is started with.
fn environment(looking: bool) -> Vec<(String, String)> {
    let kept: &[&str] = if looking { &KEPT_LOOKING } else { &KEPT };
    let mut environment: Vec<(String, String)> = kept
        .iter()
        .filter_map(|name| Some(((*name).to_owned(), std::env::var(name).ok()?)))
        .collect();
    let mut set = |name: &str, value: &str| environment.push((name.to_owned(), value.to_owned()));
    // Nobody sits there to leave a pager.
    for pager in ["PAGER", "GIT_PAGER", "MANPAGER", "SYSTEMD_PAGER"] {
        set(pager, "cat");
    }
    if looking {
        set("PATH", "/usr/bin");
        // Neither the person's settings nor anybody's: those can name programs to run.
        set("HOME", "/var/empty");
        set("GIT_CONFIG_GLOBAL", "/dev/null");
        set("GIT_CONFIG_NOSYSTEM", "1");
        set("GIT_OPTIONAL_LOCKS", "0");
        return environment;
    }
    let path = std::env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin".into());
    let own = std::env::var("HOME").map(PathBuf::from).into_iter();
    let own = own.flat_map(|home| [home.join(".local/bin"), home.join(".cargo/bin")]);
    let missing =
        own.filter(|dir| dir.is_dir() && !std::env::split_paths(&path).any(|d| d == *dir));
    let path = std::env::join_paths(std::env::split_paths(&path).chain(missing));
    if let Some(path) = path.ok().and_then(|p| p.into_string().ok()) {
        set("PATH", &path);
    }
    environment
}

/// The terminal between the window's and a command.
struct Pty {
    master: OwnedFd,
}

impl Pty {
    fn open(size: Option<Winsize>) -> io::Result<Pty> {
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC)?;
        grantpt(&master)?;
        unlockpt(&master)?;
        if let Some(size) = size {
            tcsetwinsize(&master, size)?;
        }
        rustix::io::ioctl_fionbio(&master, true)?;
        Ok(Pty { master })
    }

    /// The command's side of it.
    fn inside(&self) -> io::Result<File> {
        let name = ptsname(&self.master, Vec::new())?;
        let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC;
        Ok(rustix::fs::open(name.as_c_str(), flags, Mode::empty())?.into())
    }

    /// Waits a moment for output, or for something typed at `input`, and says whether there is output.
    fn has_output(&self, input: &impl AsFd) -> io::Result<bool> {
        let mut ends = [
            PollFd::new(&self.master, PollFlags::IN),
            PollFd::new(input, PollFlags::IN),
        ];
        wait(&mut ends, LOOK)?;
        let there = ends[0].revents();
        if there.contains(PollFlags::HUP) && !there.contains(PollFlags::IN) {
            // All of it has closed its terminal and goes on: poll would no longer wait.
            thread::sleep(LOOK);
        }
        Ok(there.contains(PollFlags::IN))
    }

    fn ready(&self) -> io::Result<bool> {
        let mut ends = [PollFd::new(&self.master, PollFlags::IN)];
        wait(&mut ends, Duration::from_millis(20))?;
        Ok(ends[0].revents().contains(PollFlags::IN))
    }

    fn read(&self) -> Option<Vec<u8>> {
        let mut part = vec![0; 16 * 1024];
        let count = rustix::io::read(&self.master, &mut part[..]).ok()?;
        part.truncate(count);
        (count > 0).then_some(part)
    }

    /// Gives the command what was typed. What it doesn't take is lost, as in any terminal whose program reads
    /// nothing.
    fn type_in(&self, typed: &[u8]) {
        if !typed.is_empty() {
            let _ = rustix::io::write(&self.master, typed);
        }
    }

    /// Whether what is typed isn't shown while a line is awaited: a password is asked for.
    fn hides(&self) -> bool {
        tcgetattr(&self.master).is_ok_and(|modes| {
            let modes = modes.local_modes;
            modes.contains(LocalModes::ICANON) && !modes.contains(LocalModes::ECHO)
        })
    }
}

fn wait(ends: &mut [PollFd<'_>], within: Duration) -> io::Result<()> {
    let within = Timespec {
        tv_sec: within.as_secs() as i64,
        tv_nsec: i64::from(within.subsec_nanos()),
    };
    match poll(ends, Some(&within)) {
        Ok(_) | Err(rustix::io::Errno::INTR) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// What a command printed: the end of it, and how much there was.
#[derive(Default)]
struct Printed {
    end: Vec<u8>,
    before: u64,
}

impl Printed {
    fn add(&mut self, part: &[u8]) {
        self.end.extend_from_slice(part);
        if self.end.len() > 2 * PASSED_ON {
            self.cut();
        }
    }

    fn cut(&mut self) {
        let over = self.end.len().saturating_sub(PASSED_ON);
        self.end.drain(..over);
        self.before += over as u64;
    }

    fn told(mut self) -> (String, u64) {
        self.cut();
        (String::from_utf8_lossy(&self.end).into_owned(), self.before)
    }

    /// The last line with something on it, as text.
    fn last(&self) -> String {
        const LONGEST: usize = 200;
        let from = self.end.len().saturating_sub(2000);
        let text = plain(&String::from_utf8_lossy(&self.end[from..]), false);
        let line = text
            .split(['\n', '\r'])
            .rfind(|line| !line.trim().is_empty());
        line.unwrap_or_default()
            .trim()
            .chars()
            .take(LONGEST)
            .collect()
    }

    /// Whether the last of these sequences turned `mode` on.
    fn left_on(&self, mode: &str) -> bool {
        let text = String::from_utf8_lossy(&self.end);
        let on = text.rfind(&format!("\u{1b}[?{mode}h"));
        on > text.rfind(&format!("\u{1b}[?{mode}l"))
    }
}

/// `text` without what does more in a terminal than write: a file's content could else move the cursor over
/// what was shown before, or fill the clipboard. With `colours` those stay.
fn plain(text: &str, colours: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        match c {
            '\u{1b}' => match rest.next() {
                Some('[') => {
                    let mut sequence = String::new();
                    let end = rest.by_ref().find(|c| {
                        sequence.push(*c);
                        ('@'..='~').contains(c)
                    });
                    let digits = |c: char| c.is_ascii_digit() || ";:m".contains(c);
                    if colours && end == Some('m') && sequence.chars().all(digits) {
                        out += "\u{1b}[";
                        out += &sequence;
                    }
                }
                // Strings, which end with a bell or an escape of their own.
                Some(']' | 'P' | '_' | '^' | 'X') => {
                    let end = rest.by_ref().find(|c| matches!(c, '\u{7}' | '\u{1b}'));
                    if end == Some('\u{1b}') {
                        rest.next();
                    }
                }
                _ => {}
            },
            '\n' | '\r' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// The window's terminal.
struct Screen {
    input: File,
    was: Option<Termios>,
    /// The start of a line that isn't shown yet.
    held: Vec<u8>,
}

const DIM: &str = "\u{1b}[2m";
const BOLD: &str = "\u{1b}[1m";
const RED: &str = "\u{1b}[31m";
const GREEN: &str = "\u{1b}[32m";
const END: &str = "\u{1b}[0m";

impl Screen {
    /// Takes its input as it is typed, and shows none of it by itself.
    fn take() -> io::Result<Screen> {
        let input = File::from(rustix::stdio::stdin().try_clone_to_owned()?);
        let was = tcgetattr(&input).ok();
        if let Some(was) = &was {
            let mut raw = was.clone();
            raw.make_raw();
            tcsetattr(&input, OptionalActions::Now, &raw)?;
        }
        Ok(Screen {
            input,
            was,
            held: Vec::new(),
        })
    }

    fn size(&self) -> Option<Winsize> {
        tcgetwinsize(&self.input).ok()
    }

    /// Has the command's terminal as large as the window.
    fn fit(&self, pty: &Pty) {
        let same = |a: &Winsize, b: &Winsize| a.ws_row == b.ws_row && a.ws_col == b.ws_col;
        if let (Some(size), Ok(was)) = (self.size(), tcgetwinsize(&pty.master))
            && !same(&size, &was)
        {
            let _ = tcsetwinsize(&pty.master, size);
        }
    }

    /// What is typed within a time; `None` once the window is gone.
    fn typed(&mut self, within: Duration) -> io::Result<Option<Vec<u8>>> {
        let mut ends = [PollFd::new(&self.input, PollFlags::IN)];
        wait(&mut ends, within)?;
        let there = ends[0].revents();
        if there.contains(PollFlags::IN) {
            let mut typed = vec![0; 4096];
            return Ok(match self.input.read(&mut typed) {
                Ok(0) | Err(_) => None,
                Ok(count) => {
                    typed.truncate(count);
                    Some(typed)
                }
            });
        }
        let gone = there.intersects(PollFlags::HUP | PollFlags::ERR | PollFlags::NVAL);
        Ok((!gone).then(Vec::new))
    }

    fn write(&self, bytes: &[u8]) -> io::Result<()> {
        let mut out = io::stdout().lock();
        out.write_all(bytes)?;
        out.flush()
    }

    /// Shows what a command printed: as it is, or, of one that only looks, as text, a whole line at a time. A
    /// window that is gone is noticed by its input.
    fn show(&mut self, part: &[u8], as_text: bool) {
        if !as_text {
            let _ = self.write(part);
            return;
        }
        self.held.extend_from_slice(part);
        let whole = self
            .held
            .iter()
            .rposition(|b| *b == b'\n')
            .map_or(0, |at| at + 1);
        if whole > 0 || self.held.len() > PASSED_ON {
            // One without end is shown in parts.
            let at = if whole > 0 { whole } else { self.held.len() };
            let rest = self.held.split_off(at);
            let lines = std::mem::replace(&mut self.held, rest);
            let _ = self.write(plain(&String::from_utf8_lossy(&lines), true).as_bytes());
        }
    }

    /// Shows the last line of that, which may have no end.
    fn show_rest(&mut self) {
        let rest = std::mem::take(&mut self.held);
        let _ = self.write(plain(&String::from_utf8_lossy(&rest), true).as_bytes());
    }

    fn title(&self, title: &str) {
        let _ = self.write(format!("\u{1b}]2;{title}\u{7}").as_bytes());
    }

    fn begins(&self, run: &Run) -> io::Result<()> {
        // It has no control characters but these, as the daemon refuses others.
        let mut lines = run.shown.lines();
        let mut text = String::new();
        if !run.note.is_empty() {
            text += &format!("{DIM}{}{END}\r\n", run.note);
        }
        text += &format!(
            "{BOLD}{GREEN}{}{END} {BOLD}$ {}{END}\r\n",
            run.folder_shown,
            lines.next().unwrap_or_default()
        );
        for line in lines {
            text += &format!("{BOLD}> {line}{END}\r\n");
        }
        self.write(text.as_bytes())
    }

    fn ends(&self, said: &str, well: bool) -> io::Result<()> {
        let colour = if well { DIM } else { RED };
        // On a line of its own: the mark goes to the end of a line that isn't finished, and so onto the next.
        let columns = self
            .size()
            .map_or(80, |size| usize::from(size.ws_col.max(1)));
        let fresh = format!("{}\r\u{1b}[K", " ".repeat(columns));
        // The window may be gone, and the daemon is told all the same.
        let _ = self.write(format!("{END}{fresh}{colour}{said}{END}\r\n\r\n").as_bytes());
        Ok(())
    }

    /// Puts right what a program left as it was ended: its own screen, a hidden cursor, the mouse.
    fn recover(&self, printed: &Printed) {
        let mut text = String::new();
        for screen in ["1049", "1047", "47"] {
            if printed.left_on(screen) {
                text += &format!("\u{1b}[?{screen}l");
                break;
            }
        }
        for mode in ["1000", "1002", "1003", "1006", "2004", "1", "1004"] {
            if printed.left_on(mode) {
                text += &format!("\u{1b}[?{mode}l");
            }
        }
        text += "\u{1b}[?25h\u{1b}[0m";
        let _ = self.write(text.as_bytes());
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        if let Some(was) = &self.was {
            let _ = tcsetattr(&self.input, OptionalActions::Now, was);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_that_says_little_is_told_by_its_terminal() {
        let began = Instant::now();
        let at = |seconds: f64| began + Duration::from_secs_f64(seconds);
        let mut stand = Standing::new(false, began);
        assert_eq!(stand.news(at(0.0)), Some(Stands::Works));
        // It draws while it works.
        for step in 0..100 {
            stand.shows(at(f64::from(step) * 0.5));
            assert_eq!(stand.news(at(f64::from(step) * 0.5)), None);
        }
        assert_eq!(stand.news(at(60.0)), None);
        assert_eq!(stand.news(at(70.0)), Some(Stands::Quiet));
        // The person types a word: it isn't at work for that.
        stand.shows(at(80.0));
        stand.shows(at(81.0));
        assert_eq!(stand.news(at(81.0)), None);
        for step in 0..12 {
            stand.shows(at(90.0 + f64::from(step) * 0.5));
        }
        assert_eq!(stand.news(at(95.5)), Some(Stands::Works));
        stand.says(Stand::Finished);
        assert_eq!(stand.news(at(96.0)), Some(Stands::Finished));
        assert_eq!(stand.news(at(130.0)), None, "it said so itself");
    }

    #[test]
    fn an_agent_that_says_all_is_believed() {
        let began = Instant::now();
        let at = |seconds: u64| began + Duration::from_secs(seconds);
        let mut stand = Standing::new(true, began);
        stand.news(began);
        // Before its first word it may wait for a sign-in.
        assert_eq!(stand.news(at(30)), Some(Stands::Quiet));
        stand.says(Stand::Works);
        assert_eq!(stand.news(at(31)), Some(Stands::Works));
        assert_eq!(stand.news(at(300)), None, "a long command shows nothing");
        stand.says(Stand::Waits);
        assert_eq!(stand.news(at(301)), Some(Stands::Waits));
    }

    #[test]
    fn a_files_text_cant_do_more_than_be_read() {
        let evil = "a\u{1b}[2J\u{1b}[1;1H\u{1b}]52;c;Y3VybA==\u{7}b\u{1b}[31mred\u{1b}[0m\u{8}\u{1b}P@kitty-cmd{}\u{1b}\\c\n";
        assert_eq!(plain(evil, true), "ab\u{1b}[31mred\u{1b}[0mc\n");
        assert_eq!(plain(evil, false), "abredc\n");
        // Not a colour, though it ends as one.
        assert_eq!(plain("\u{1b}[>4;1mx\u{1b}[?1mx", true), "xx");
        assert_eq!(plain("cut off \u{1b}[3", true), "cut off ");
    }

    #[test]
    fn a_program_that_was_ended_leaves_its_screen() {
        let mut printed = Printed::default();
        printed.add(b"\x1b[?1049h\x1b[?1000h drawn \x1b[?1000l");
        assert!(printed.left_on("1049") && !printed.left_on("1000") && !printed.left_on("1006"));
    }

    #[test]
    fn the_end_of_the_output_is_kept() {
        let mut printed = Printed::default();
        for _ in 0..40 {
            printed.add(&[b'x'; 10_000]);
        }
        printed.add(b"\nlast\n");
        assert_eq!(printed.last(), "last");
        let (text, before) = printed.told();
        assert_eq!(text.len(), PASSED_ON);
        assert_eq!(before, 400_006 - PASSED_ON as u64);
        assert!(text.ends_with("last\n"));
    }
}
