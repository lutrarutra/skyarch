//! `skyarch-login`: starts the login screen, watches it, and brings the text login where it doesn't come up.
//!
//! greetd runs `/usr/lib/skyarch/login`, a shell script, and that one runs this program. It starts Hyprland
//! and in it `skyarch-greeter`, which tells on its standard output when its first picture was on the screen, every two
//! seconds that it and Hyprland still answer, and when somebody's session may start. Whatever else
//! happens ends both and turns this process into the text login, `/usr/lib/skyarch/login text`. So the greeter that greetd
//! knows is one process all the time, and greetd never sees it end without a session, which it takes for an error.
//!
//! It links nothing but the C library, so that it runs where GTK or Hyprland can't. What it remembers is in [`Kept`].

mod journal;
mod kept;
mod terminal;

use std::fs;
use std::io::{self, Read as _, Write as _};
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::{FdFlags, fcntl_setfd};
use rustix::process::{Pid, PidfdFlags, Signal, kill_process_group, pidfd_open};

use crate::journal::say;
use crate::kept::{Kept, Now};

/// How the login screen is told apart from a text login that was chosen, on the kernel's command line.
const TEXT: &str = "skyarch.login=text";
/// How long a graphics driver that comes late is waited for: Hyprland would find no screen without it.
const DRIVER: Duration = Duration::from_secs(4);
/// What the two are given to end by themselves.
const GOODBYE: Duration = Duration::from_millis(1500);
/// After something ended: whether the whole computer is being shut down, which ends us next.
const SHUTDOWN: Duration = Duration::from_millis(400);

const LOGS: [&str; 2] = ["hyprland.log", "greeter.log"];

/// Where everything is. The flags are for the tests.
#[derive(Debug)]
struct Paths {
    state: PathBuf,
    compositor: PathBuf,
    config: PathBuf,
    greeter: PathBuf,
    text: PathBuf,
    screens: PathBuf,
    boot: PathBuf,
    kernel: PathBuf,
    /// The longest to the first picture, and without a sign of life after it.
    first: Duration,
    silence: Duration,
    /// After how long somebody who sees nothing has given up: from then on a computer that stops, as with an empty
    /// battery, says nothing against the login screen.
    settled: Duration,
}

impl Default for Paths {
    fn default() -> Paths {
        Paths {
            state: "/var/cache/skyarch-login".into(),
            compositor: "/usr/bin/Hyprland".into(),
            config: "/usr/share/skyarch/login/hyprland.lua".into(),
            greeter: "/usr/lib/skyarch/skyarch-greeter".into(),
            text: "/usr/lib/skyarch/login".into(),
            screens: "/sys/class/drm".into(),
            boot: "/proc/sys/kernel/random/boot_id".into(),
            kernel: "/proc/cmdline".into(),
            first: Duration::from_secs(10),
            silence: Duration::from_secs(10),
            settled: Duration::from_secs(120),
        }
    }
}

impl Paths {
    fn from(mut arguments: impl Iterator<Item = String>) -> Result<Paths, String> {
        let mut paths = Paths::default();
        while let Some(flag) = arguments.next() {
            let value = arguments.next().ok_or(format!("{flag} needs a value"))?;
            let time = || match value.parse() {
                Ok(milliseconds) => Ok(Duration::from_millis(milliseconds)),
                Err(_) => Err(format!("{value}: no number")),
            };
            match flag.as_str() {
                "--state" => paths.state = value.into(),
                "--compositor" => paths.compositor = value.into(),
                "--config" => paths.config = value.into(),
                "--greeter" => paths.greeter = value.into(),
                "--text" => paths.text = value.into(),
                "--screens" => paths.screens = value.into(),
                "--boot" => paths.boot = value.into(),
                "--kernel" => paths.kernel = value.into(),
                "--first-ms" => paths.first = time()?,
                "--silence-ms" => paths.silence = time()?,
                "--settled-ms" => paths.settled = time()?,
                _ => return Err(format!("{flag}: no such flag")),
            }
        }
        Ok(paths)
    }
}

/// How the login screen ended.
#[derive(Debug, PartialEq, Eq)]
enum End {
    /// Somebody's session starts as soon as this process is gone.
    Session,
    /// The first account was made (docs/first-start.md): now the login screen.
    Login,
    /// The person wants the text login.
    Asked,
    /// greetd or systemd ends us.
    Told,
    Failed(String),
    /// It was waited for in vain: a second time would be as long.
    Hung(String),
}

/// What this process does after a window that didn't fail.
#[derive(Debug, PartialEq, Eq)]
enum Next {
    Gone,
    /// It turns into the login from its beginning.
    Login,
}

fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1).peekable();
    match arguments.peek().map(String::as_str) {
        // Whether this program can run at all: the script asks before it hands over.
        Some("--check") => return ExitCode::SUCCESS,
        Some("--version" | "-V") => {
            println!("skyarch-login {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("--help" | "-h") => {
            println!(
                "skyarch-login: skyarch's login screen, for greetd, which runs /usr/lib/skyarch/login.\n\n\
                 The text login instead, from now on:  sudo touch /etc/greetd/text-login\n\
                 For one start:  {TEXT} on the kernel's command line, or F1 on the login screen"
            );
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    let paths = match Paths::from(arguments) {
        Ok(paths) => paths,
        Err(e) => {
            say(&e);
            Paths::default()
        }
    };
    // A bug of ours is no reason to leave somebody without a login.
    let end = std::panic::catch_unwind(|| run(&paths)).unwrap_or_else(|_| {
        Err("the program that watches over the login screen crashed".to_owned())
    });
    match end {
        Ok(Next::Gone) => ExitCode::SUCCESS,
        Ok(Next::Login) => login(&paths, &[]),
        Err(why) => login(&paths, &["text", why.trim()]),
    }
}

/// Everything until a session starts, or the words for the text login: why it is there.
fn run(paths: &Paths) -> Result<Next, String> {
    let kernel = fs::read_to_string(&paths.kernel).unwrap_or_default();
    if kernel.split_ascii_whitespace().any(|word| word == TEXT) {
        return Err(String::new());
    }
    let signals = signals().map_err(|e| format!("Its signals can't be told: {e}"))?;
    let now = Now {
        boot: fs::read_to_string(&paths.boot).map_or_else(|_| "?".into(), |id| id.trim().into()),
        version: kept::version(&[&paths.compositor, &paths.config, &paths.greeter]),
    };
    // Without a place to remember that it was tried, a computer that stops at it would try for ever.
    let mut kept = Kept::open(&paths.state, &kernel, now)
        .map_err(|e| format!("It can't write to {}: {e}.", paths.state.display()))?;
    kept.may_start()?;
    if !screen(&paths.screens) {
        say("no screen is connected: the text login");
        return Err(String::new());
    }
    let cannot = |e: io::Error| format!("It can't write to {}: {e}.", paths.state.display());
    kept.begin().map_err(cannot)?;
    for log in LOGS {
        let _ = fs::remove_file(paths.state.join(log));
    }

    let mut end = show(paths, &signals, &mut kept);
    // Where the driver wasn't ready yet, a second later it is.
    if let End::Failed(why) = &end
        && !told(&signals, SHUTDOWN)
    {
        say(&format!("{why} It is started once more."));
        std::thread::sleep(Duration::from_secs(1));
        end = show(paths, &signals, &mut kept);
    }
    if matches!(end, End::Failed(_) | End::Hung(_)) && told(&signals, SHUTDOWN) {
        end = End::Told;
    }
    match end {
        End::Session => Ok(Next::Gone),
        End::Login => Ok(Next::Login),
        End::Told => {
            kept.undone().unwrap_or_else(|e| say(&e.to_string()));
            Ok(Next::Gone)
        }
        End::Asked => Err(String::new()),
        End::Failed(why) | End::Hung(why) => {
            say(&why);
            let next = kept.failed().unwrap_or_else(|e| e.to_string());
            Err(format!("{why} {next}"))
        }
    }
}

/// Turns this process into the script that started it: with `text` and why, into the text login.
fn login(paths: &Paths, arguments: &[&str]) -> ExitCode {
    terminal::give_back();
    let error = Command::new(&paths.text).args(arguments).exec();
    say(&format!("{}: {error}", paths.text.display()));
    // The script is what started us, so this doesn't happen. greetd starts anew after it.
    ExitCode::FAILURE
}

/// One start of Hyprland and the greeter, to its end.
fn show(paths: &Paths, signals: &OwnedFd, kept: &mut Kept) -> End {
    let mut both = match Both::start(paths) {
        Ok(both) => both,
        Err(e) => return End::Failed(e),
    };
    let end = both.watch(paths, signals, kept);
    // Before the two are gone: who ends us may not wait for that, and it would look like a computer that stopped.
    let written = match end {
        // A login that worked says more than one that failed before.
        End::Session | End::Login => kept.worked(),
        End::Told | End::Asked => kept.undone(),
        End::Failed(_) | End::Hung(_) => Ok(()),
    };
    written.unwrap_or_else(|e| say(&e.to_string()));
    both.stop();
    end
}

/// The two programs.
#[derive(Debug)]
struct Both {
    compositor: Child,
    greeter: Child,
}

impl Both {
    fn start(paths: &Paths) -> Result<Both, String> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").ok_or("There is no XDG_RUNTIME_DIR.")?;
        let name = format!("skyarch-login-{}", std::process::id());
        let socket = Path::new(&runtime).join(&name);
        let _ = fs::remove_file(&socket);
        // Made here and handed over, so that the greeter can come up beside Hyprland and connects when that is ready.
        let listener = UnixListener::bind(&socket).map_err(|e| format!("Its socket: {e}."))?;
        fcntl_setfd(&listener, FdFlags::empty()).map_err(|e| format!("Its socket: {e}."))?;
        // Both tries, where there are two: the first says more.
        let log = |name: &str| {
            let file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(paths.state.join(name));
            file.map_or_else(|_| Stdio::null(), Stdio::from)
        };
        let program = |path: &Path| {
            let mut command = Command::new(path);
            command
                .stdin(Stdio::null())
                .env("HOME", &paths.state)
                .env("XDG_CACHE_HOME", paths.state.join("cache"))
                .env("XDG_CONFIG_HOME", paths.state.join("config"))
                .env("XDG_DATA_HOME", paths.state.join("data"))
                .process_group(0);
            command
        };
        let missing =
            |path: &Path, e: io::Error| format!("{} can't be started: {e}.", path.display());
        let mut compositor = program(&paths.compositor)
            .arg("--config")
            .arg(&paths.config)
            .args(["--socket", &name, "--wayland-fd"])
            .arg(listener.as_raw_fd().to_string())
            // Only the greeter speaks to greetd.
            .env_remove("GREETD_SOCK")
            .env("HYPRLAND_NO_SD_NOTIFY", "1")
            .env("HYPRLAND_NO_SD_VARS", "1")
            .env("HYPRLAND_NO_SD_TARGET", "1")
            .stdout(log(LOGS[0]))
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| missing(&paths.compositor, e))?;
        drop(listener);
        let greeter = program(&paths.greeter)
            .arg("--state")
            .arg(&paths.state)
            .env("WAYLAND_DISPLAY", &name)
            .env("GDK_BACKEND", "wayland")
            // GTK would start the portals and wait for them: there are no settings and no apps here that need them.
            .env("GDK_DEBUG", "no-portals")
            .env("GSETTINGS_BACKEND", "memory")
            .stdout(Stdio::piped())
            .stderr(log(LOGS[1]))
            .spawn();
        match greeter {
            Ok(greeter) => Ok(Both {
                compositor,
                greeter,
            }),
            Err(e) => {
                end(&mut compositor);
                Err(missing(&paths.greeter, e))
            }
        }
    }

    fn watch(&mut self, paths: &Paths, signals: &OwnedFd, kept: &mut Kept) -> End {
        let failed = |why: &str| End::Failed(why.to_owned());
        let handle = |child: &Child| {
            let pid = Pid::from_child(child);
            pidfd_open(pid, PidfdFlags::empty())
        };
        let (Ok(compositor), Ok(greeter)) = (handle(&self.compositor), handle(&self.greeter))
        else {
            return failed("It can't be watched.");
        };
        let Some(words) = self.greeter.stdout.take() else {
            return failed("It can't be heard.");
        };
        // This clock stands still while the computer sleeps.
        let (mut heard, mut shown) = (Instant::now(), false);
        let (begun, mut settled) = (heard, false);
        let mut line = Vec::new();
        loop {
            let limit = if shown { paths.silence } else { paths.first };
            let Some(left) = limit.checked_sub(heard.elapsed()) else {
                return End::Hung(if shown {
                    "It stopped answering.".to_owned()
                } else {
                    "It drew nothing.".to_owned()
                });
            };
            let mut fds = [
                PollFd::new(signals, PollFlags::IN),
                PollFd::new(&words, PollFlags::IN),
                PollFd::new(&greeter, PollFlags::IN),
                PollFd::new(&compositor, PollFlags::IN),
            ];
            let left = Timespec::try_from(left).ok();
            match poll(&mut fds, left.as_ref()) {
                Ok(_) | Err(rustix::io::Errno::INTR) => {}
                Err(e) => return End::Failed(format!("It can't be watched: {e}.")),
            }
            let [told, said, greeter_gone, compositor_gone] =
                fds.map(|fd| !fd.revents().is_empty());
            if told {
                return End::Told;
            }
            // Before who is gone: the last word may be that a session starts.
            if said {
                let mut some = [0; 256];
                let got = rustix::io::read(words.as_fd(), &mut some).unwrap_or(0);
                for &byte in &some[..got] {
                    if byte != b'\n' {
                        line.push(byte);
                        continue;
                    }
                    match line.as_slice() {
                        b"shown" => {
                            if let Some(wrong) = refused() {
                                return End::Hung(wrong);
                            }
                            (heard, shown) = (Instant::now(), true);
                        }
                        b"alive" => {
                            heard = Instant::now();
                            if !settled && begun.elapsed() >= paths.settled {
                                settled = true;
                                kept.undone().unwrap_or_else(|e| say(&e.to_string()));
                            }
                        }
                        b"session" => return End::Session,
                        b"login" => return End::Login,
                        b"text" => return End::Asked,
                        _ => {}
                    }
                    line.clear();
                }
                if got > 0 {
                    continue;
                }
            }
            if compositor_gone {
                return failed("Hyprland ended.");
            }
            // Its output ends a moment before it does.
            if greeter_gone || said {
                return failed("The login screen ended.");
            }
        }
    }

    /// The greeter first: it has nothing to draw on without Hyprland, and would say so.
    fn stop(mut self) {
        end(&mut self.greeter);
        end(&mut self.compositor);
    }
}

/// What Hyprland doesn't take of its configuration. It goes on without, with a key of its own for a terminal: before a login
/// that would be a way in for everybody.
fn refused() -> Option<String> {
    let folder = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("hypr");
    let mut all: Vec<_> = fs::read_dir(folder).ok()?.flatten().collect();
    all.sort_by_key(|entry| entry.metadata().and_then(|is| is.modified()).ok());
    // One that is gone doesn't answer.
    let errors = all.iter().rev().find_map(|entry| {
        let mut stream = UnixStream::connect(entry.path().join(".socket.sock")).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(1))).ok()?;
        stream.write_all(b"configerrors").ok()?;
        let mut errors = String::new();
        stream.read_to_string(&mut errors).ok()?;
        Some(errors)
    })?;
    let errors = errors.trim();
    if errors.is_empty() {
        return None;
    }
    say(errors);
    Some("Its configuration has a mistake.".to_owned())
}

/// Ends a program and what it started: asked first, then not.
fn end(child: &mut Child) {
    let group = Pid::from_child(child);
    let _ = kill_process_group(group, Signal::TERM);
    let asked = Instant::now();
    while asked.elapsed() < GOODBYE {
        if !matches!(child.try_wait(), Ok(None)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = kill_process_group(group, Signal::KILL);
    let _ = child.wait();
}

/// Whether there is a screen to draw on. A driver is given time to come; where the kernel tells of no screens at all,
/// Hyprland finds out.
fn screen(folder: &Path) -> bool {
    let begun = Instant::now();
    loop {
        let (mut cards, mut render, mut outputs, mut connected) = (false, false, false, false);
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            render |= name.starts_with("renderD");
            cards |= name.starts_with("card");
            if let Ok(status) = fs::read_to_string(entry.path().join("status")) {
                outputs = true;
                // "unknown" is one, too: the kernel's plain picture before the driver.
                connected |= status.trim() != "disconnected";
            }
        }
        if connected && render {
            return true;
        }
        if begun.elapsed() >= DRIVER {
            return connected || !(cards && outputs);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The signals that end us, to be waited for with the rest. Programs we start get them as usual.
#[allow(unsafe_code)]
fn signals() -> io::Result<OwnedFd> {
    use std::os::fd::FromRawFd;
    // SAFETY: plain calls into the C library with a set of its own making; the descriptor is new and ours.
    unsafe {
        let mut set = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut set, signal);
        }
        if libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()) != 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = libc::signalfd(-1, &set, libc::SFD_CLOEXEC);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(OwnedFd::from_raw_fd(fd))
    }
}

/// Whether one of them comes within `wait`. It stays there to be found again.
fn told(signals: &OwnedFd, wait: Duration) -> bool {
    let mut fds = [PollFd::new(signals, PollFlags::IN)];
    let wait = Timespec::try_from(wait).ok();
    matches!(poll(&mut fds, wait.as_ref()), Ok(n) if n > 0)
}
