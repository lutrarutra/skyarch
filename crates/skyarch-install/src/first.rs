//! `skyarch-first-startd`: makes the person's account at the first start of a computer whose skyarch came ready-made
//! (docs/first-start.md).
//!
//! It runs as root, before the login screen, and only where `/etc/skyarch/first-start` is there and nobody has an
//! account. It listens on a socket that only the login screen's user can open, and takes one thing there: the answers of the
//! window that asks for them, with the password. It checks them, sets the computer up, makes the account, deletes the file, and
//! is gone.
//!
//! The computer may be switched off at any moment. The name of an account is noted before it is made, and it has its password
//! last, so an account of that name without a password is one that was broken off: it is made anew. One with a password is
//! complete, and only the file was left to delete.
//!
//! What it changes is below [`Place::root`], by the programs in [`Place::tools`]: tests have a folder and stand-ins, and
//! can't name the real ones.

mod text;

use std::fs::{self, File};
use std::io::{self, Read as _, Write as _};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::os::unix::net::{UnixDatagram, UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::answers::{self, Error, Keyboard};
use crate::password;

/// Where the window finds it, in the unit's `RuntimeDirectory`.
const SOCKET: &str = "/run/skyarch-first-start/socket";
/// Whose window it is.
const GREETER: &str = "greeter";

/// It is there until somebody has an account.
const ASKED: &str = "etc/skyarch/first-start";
/// The name of the account that is being made.
const NOTE: &str = "etc/skyarch/first-start.name";
/// Lets the group `wheel` become root, as on every skyarch computer.
const SUDOERS: &str = "etc/sudoers.d/10-wheel";
/// What programs that were broken off leave behind, and wait for.
const LOCKS: [&str; 6] = ["passwd", "shadow", "group", "gshadow", "subuid", "subgid"];

/// The longest line of answers.
const LONGEST: usize = 8 * 1024;
/// How long the window may take to say all of it.
const PATIENCE: Duration = Duration::from_secs(5);

const USAGE: &str = "\
Usage: skyarch-first-startd [--pretend SOCKET | text [WHY]]

Makes the account at a computer's first start, for the window that asks for it (docs/first-start.md).
systemd starts it (skyarch-first-start.service); it needs root.

  --pretend  takes the answers at SOCKET, checks them and does nothing with them: for building the window
  text       asks for the account in text, where the window can't come up. /usr/lib/skyarch/login starts it";

/// What the window asks for.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Answers {
    user: String,
    host: String,
    locale: String,
    keyboard: Keyboard,
    timezone: String,
}

/// The answer to the window.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default)]
struct Reply {
    made: bool,
    /// The page that has to be looked at again, as the window calls it; empty for none.
    page: String,
    why: String,
}

impl Reply {
    fn made() -> Reply {
        Reply {
            made: true,
            ..Reply::default()
        }
    }

    fn failed(page: &str, why: impl Into<String>) -> Reply {
        Reply {
            made: false,
            page: page.into(),
            why: why.into(),
        }
    }
}

impl From<Error> for Reply {
    fn from(error: Error) -> Reply {
        match error {
            Error::Locale(why) => Reply::failed("locale", why),
            Error::User(why) => Reply::failed("user", why),
            Error::Timezone(why) => Reply::failed("timezone", why),
            other => Reply::failed("", other.to_string()),
        }
    }
}

pub fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let ended = match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => here(),
        ["--pretend", socket] => pretend(Path::new(socket)),
        ["text", ref why @ ..] => return text::ask(Path::new(SOCKET), &why.join(" ")),
        ["--version"] => {
            println!("skyarch-first-startd {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match ended {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("skyarch-first-startd: {e}");
            ExitCode::FAILURE
        }
    }
}

/// On this computer.
fn here() -> Result<(), String> {
    // Tests have places of their own.
    if cfg!(test) {
        return Err("not in a test".into());
    }
    if !rustix::process::geteuid().is_root() {
        return Err("needs root (or --pretend, to try the window)".into());
    }
    let place = Place {
        root: "/".into(),
        tools: "/usr/bin".into(),
    };
    if !place.recover()? {
        eprintln!("skyarch-first-startd: this computer isn't waiting for its first account");
        ready();
        return Ok(());
    }
    let words = |e: io::Error| format!("{SOCKET}: {e}");
    let _ = fs::remove_file(SOCKET);
    let listener = UnixListener::bind(SOCKET).map_err(words)?;
    let group = fs::read_to_string("/etc/group").unwrap_or_default();
    let group = group_number(&group, GREETER).ok_or(format!("there is no group {GREETER}"))?;
    std::os::unix::fs::chown(SOCKET, None, Some(group)).map_err(words)?;
    fs::set_permissions(SOCKET, fs::Permissions::from_mode(0o660)).map_err(words)?;
    ready();
    serve(&listener, &place.at("etc"), |answers, password| {
        place.make(answers, password)
    });
    Ok(())
}

fn pretend(socket: &Path) -> Result<(), String> {
    let _ = fs::remove_file(socket);
    let listener = UnixListener::bind(socket).map_err(|e| format!("{}: {e}", socket.display()))?;
    eprintln!("skyarch-first-startd: pretending at {}", socket.display());
    serve(&listener, Path::new("/etc"), |answers, _| {
        std::thread::sleep(Duration::from_secs(2));
        eprintln!("skyarch-first-startd: would make {answers:?}");
        Ok(())
    });
    Ok(())
}

/// Tells systemd that the socket is there: the login screen is started after this.
fn ready() {
    if let Some(systemd) = std::env::var_os("NOTIFY_SOCKET") {
        let told = UnixDatagram::unbound().and_then(|to| to.send_to(b"READY=1", systemd));
        if let Err(e) = told {
            eprintln!("skyarch-first-startd: telling systemd: {e}");
        }
    }
}

/// Answers one window after the other, until an account was made.
fn serve(listener: &UnixListener, etc: &Path, make: impl Fn(&Answers, &str) -> Result<(), String>) {
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let reply = hear(&stream, etc, &make).unwrap_or_else(|reply| reply);
        if !reply.made {
            eprintln!("skyarch-first-startd: {} {}", reply.page, reply.why);
        }
        // Whoever asked may be gone. What was made is made.
        if let Ok(reply) = serde_json::to_vec(&reply) {
            let _ = stream.write_all(&reply);
        }
        if reply.made {
            return;
        }
    }
}

/// The answers in one line, then the password as the installer gets it (`password.rs`), then nothing more.
fn hear(
    mut stream: &UnixStream,
    etc: &Path,
    make: impl Fn(&Answers, &str) -> Result<(), String>,
) -> Result<Reply, Reply> {
    let broken = |why: String| Reply::failed("", why);
    stream
        .set_read_timeout(Some(PATIENCE))
        .map_err(|e| broken(e.to_string()))?;
    let mut line = Vec::new();
    // One at a time: what comes after the line is the password, and no buffer may keep it.
    loop {
        let mut byte = [0];
        match stream.read(&mut byte) {
            Ok(1) if byte == *b"\n" => break,
            Ok(1) if line.len() < LONGEST => line.push(byte[0]),
            Ok(_) => return Err(broken("the answers aren't as expected".into())),
            Err(e) => return Err(broken(format!("the answers didn't arrive: {e}"))),
        }
    }
    let answers: Answers =
        serde_json::from_slice(&line).map_err(|e| broken(format!("the answers: {e}")))?;
    let rest = stream.try_clone().map_err(|e| broken(e.to_string()))?;
    let secrets = password::read(OwnedFd::from(rest), PATIENCE)
        .map_err(|e| broken(format!("the password: {e}")))?;
    answers::check_locale(&answers.locale, &answers.keyboard)?;
    answers::check_timezone(&answers.timezone)?;
    answers::check_user(&answers.user, &answers.host, etc)?;
    answers::check_password(&secrets.password)?;
    make(&answers, &secrets.password).map_err(broken)?;
    Ok(Reply::made())
}

/// A computer, or a folder that stands for one.
#[derive(Debug)]
struct Place {
    root: PathBuf,
    /// Where the programs are that change it.
    tools: PathBuf,
}

impl Place {
    fn at(&self, path: &str) -> PathBuf {
        self.root.join(path)
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.at(path)).unwrap_or_default()
    }

    /// Whether the account is to be made: it was asked for, and nobody has one. An account that was broken off
    /// is nobody's.
    fn is_asked(&self) -> bool {
        self.at(ASKED).exists() && self.somebody().is_none()
    }

    /// Somebody with an account, but for one that was broken off.
    fn somebody(&self) -> Option<String> {
        let begun = self.begun();
        let accounts = self.read("etc/passwd");
        answers::people(&accounts)
            .find(|name| begun.as_deref() != Some(name) || self.has_password(name))
            .map(str::to_owned)
    }

    /// The account that was begun, if one was.
    fn begun(&self) -> Option<String> {
        let name = self.read(NOTE).trim().to_owned();
        answers::is_user_name(&name).then_some(name)
    }

    fn has_password(&self, name: &str) -> bool {
        self.read("etc/shadow").lines().any(|line| {
            let mut fields = line.split(':');
            fields.next() == Some(name) && fields.next().is_some_and(|hash| hash.starts_with('$'))
        })
    }

    /// Takes up what the last start left. False when there is nothing to make.
    fn recover(&self) -> Result<bool, String> {
        if !self.at(ASKED).exists() {
            return Ok(false);
        }
        if let Some(begun) = self.begun() {
            // Nothing else changes accounts this early: whoever held these is gone.
            for lock in LOCKS {
                let _ = fs::remove_file(self.at(&format!("etc/{lock}.lock")));
            }
            if self.somebody().as_ref() == Some(&begun) {
                self.finish()?;
            }
        }
        Ok(self.is_asked())
    }

    /// Sets the computer up and makes the account. The answers are checked.
    fn make(&self, answers: &Answers, password: &str) -> Result<(), String> {
        if !self.is_asked() {
            return Err("This computer has an account already. Restart it to log in.".into());
        }
        // Before anything is changed.
        let hash = password::hash(password).map_err(|e| format!("The password: {e}"))?;
        // With another one the password would be typed differently at the login.
        let Keyboard { layout, variant } = &answers.keyboard;
        let options = if layout.contains(',') {
            "grp:alt_shift_toggle"
        } else {
            ""
        };
        self.run(
            "localectl",
            &["set-x11-keymap", layout, "", variant, options],
        )
        .map_err(|e| format!("The keyboard can't be set. {e}"))?;
        // None of these is worth staying without an account: all are in the settings.
        for (what, done) in [
            (
                "the name",
                self.run("hostnamectl", &["set-hostname", &answers.host]),
            ),
            (
                "the time zone",
                self.run("timedatectl", &["set-timezone", &answers.timezone]),
            ),
            ("the clock", self.run("timedatectl", &["set-ntp", "true"])),
            ("the language", self.set_language(&answers.locale)),
        ] {
            if let Err(e) = done {
                eprintln!("skyarch-first-startd: {what} stays as it was: {e}");
            }
        }
        let account = |e: String| format!("The account can't be made. {e}");
        self.let_wheel_be_root()
            .and_then(|()| self.make_account(&answers.user, &hash))
            .map_err(account)?;
        // From here on it can't fail for the person: the next start would delete the file.
        if let Err(e) = self.finish() {
            eprintln!("skyarch-first-startd: {e}");
        }
        Ok(())
    }

    fn set_language(&self, locale: &str) -> Result<(), String> {
        const LIST: &str = "etc/locale.gen";
        if let Some(list) = with_language(&self.read(LIST), locale) {
            self.write(LIST, &list, 0o644)?;
        }
        self.run("locale-gen", &[])?;
        self.run("localectl", &["set-locale", &format!("LANG={locale}")])
    }

    /// As on every skyarch computer, where nobody has seen to it yet.
    fn let_wheel_be_root(&self) -> Result<(), String> {
        let folder = self.at("etc/sudoers.d");
        if !folder.is_dir() || self.at(SUDOERS).exists() {
            return Ok(());
        }
        self.write(SUDOERS, "%wheel ALL=(ALL:ALL) ALL\n", 0o440)
    }

    fn make_account(&self, name: &str, hash: &str) -> Result<(), String> {
        // One that was broken off, whatever there is of it.
        if let Some(begun) = self.begun()
            && answers::people(&self.read("etc/passwd")).any(|is| is == begun)
        {
            self.run("userdel", &["--remove", "--force", &begun])?;
        }
        self.write(NOTE, &format!("{name}\n"), 0o600)?;
        self.run("useradd", &["--create-home", "--groups", "wheel", name])?;
        rustix::fs::sync();
        // It has its hash through a pipe: a command line can be read by everybody.
        let line = zeroize::Zeroizing::new(format!("{name}:{hash}\n"));
        self.run_with("chpasswd", &["--encrypted"], line.as_bytes())?;
        if self.somebody().as_deref() != Some(name) {
            return Err("It isn't there after all.".into());
        }
        rustix::fs::sync();
        Ok(())
    }

    /// The account is there: nobody is asked again.
    fn finish(&self) -> Result<(), String> {
        for file in [ASKED, NOTE] {
            match fs::remove_file(self.at(file)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    return Err(format!("/{file}: {e}"));
                }
                _ => {}
            }
        }
        rustix::fs::sync();
        Ok(())
    }

    /// Whole or not at all, also when the computer is switched off.
    fn write(&self, path: &str, text: &str, mode: u32) -> Result<(), String> {
        let to = self.at(path);
        let new = self.at(&format!("{path}.new"));
        let written = || -> io::Result<()> {
            let _ = fs::remove_file(&new);
            let mut file = File::options()
                .write(true)
                .create_new(true)
                .mode(mode)
                .open(&new)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            fs::rename(&new, &to)
        };
        written().map_err(|e| format!("/{path}: {e}"))
    }

    fn run(&self, program: &str, arguments: &[&str]) -> Result<(), String> {
        self.run_with(program, arguments, &[])
    }

    fn run_with(&self, program: &str, arguments: &[&str], input: &[u8]) -> Result<(), String> {
        let failed = |e: &dyn std::fmt::Display| format!("{program}: {e}");
        let mut child = Command::new(self.tools.join(program))
            .args(arguments)
            .env_clear()
            .env("PATH", "/usr/bin")
            .env("LANG", "C.UTF-8")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| failed(&e))?;
        // One that doesn't read ends without it, and says so itself.
        if let Some(mut to) = child.stdin.take() {
            let _ = to.write_all(input);
        }
        let ended = child.wait_with_output().map_err(|e| failed(&e))?;
        if ended.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&ended.stderr);
        let said = said.trim();
        Err(if said.is_empty() {
            failed(&ended.status)
        } else {
            failed(&said)
        })
    }
}

/// locale-gen's list with `locale` switched on; None if it is already.
fn with_language(list: &str, locale: &str) -> Option<String> {
    let is = |line: &str| {
        let mut columns = line.split_whitespace();
        columns.next() == Some(locale) && columns.next() == Some("UTF-8")
    };
    if list.lines().any(is) {
        return None;
    }
    let mut found = false;
    let mut new = String::new();
    for line in list.lines() {
        match line.strip_prefix('#') {
            Some(off) if !found && is(off) => {
                found = true;
                new.push_str(off);
            }
            _ => new.push_str(line),
        }
        new.push('\n');
    }
    if !found {
        new.push_str(&format!("{locale} UTF-8\n"));
    }
    Some(new)
}

/// A group's number, from `/etc/group`.
fn group_number(list: &str, name: &str) -> Option<u32> {
    list.lines().find_map(|line| {
        let mut fields = line.split(':');
        (fields.next() == Some(name)).then(|| fields.nth(1)?.parse().ok())?
    })
}

#[cfg(test)]
mod tests;
