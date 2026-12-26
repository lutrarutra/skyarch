//! The same in text, where the window can't come up: a name and a password, and the rest as it is. It runs on the
//! console as the login screen's user, and asks the service like the window does.

use std::fs;
use std::io::{self, BufRead as _, Read as _, Write as _};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, ExitCode};

use rustix::termios::{LocalModes, OptionalActions, tcgetattr, tcsetattr};
use zeroize::Zeroizing;

use super::{Answers, Reply};
use crate::answers::Keyboard;

/// What greetd starts, which knows what comes next.
const LOGIN: &str = "/usr/lib/skyarch/login";
/// How often the window was tried in vain (`skyarch-login`): asked for by hand, it is tried again.
const TRIES: &str = "/var/cache/skyarch-login/tries";

/// Asks until there is an account, or the window is to be tried again; then goes on with the login.
pub fn ask(socket: &Path, why: &str) -> ExitCode {
    println!("\n  Welcome to skyarch\n");
    // When it is tried again by itself doesn't matter where it can be asked for.
    let why = why
        .split("It is tried again")
        .next()
        .unwrap_or_default()
        .trim();
    if !why.is_empty() {
        println!("  The window for the first start didn't come up. {why}\n");
    }
    println!("  Press Enter to try the window again, or make your account here:");
    println!("  type a name for it, in small letters, and press Enter.\n");
    loop {
        let name = match line("  Name: ") {
            Ok(Some(name)) if !name.is_empty() => name,
            Ok(Some(_)) => {
                let _ = fs::remove_file(TRIES);
                break;
            }
            // The console is gone. greetd starts anew.
            Ok(None) | Err(_) => return ExitCode::FAILURE,
        };
        let (Ok(password), Ok(again)) = (secret("  Password: "), secret("  The same again: "))
        else {
            return ExitCode::FAILURE;
        };
        if password != again {
            println!("\n  The two aren't the same.\n");
            continue;
        }
        println!("\n  One moment…");
        match send(socket, &answers(name), &password) {
            Ok(reply) if reply.made => break,
            Ok(reply) => println!("\n  {}\n", reply.why),
            Err(e) => println!("\n  It doesn't answer: {e}\n"),
        }
    }
    let error = Command::new(LOGIN).exec();
    eprintln!("{LOGIN}: {error}");
    ExitCode::FAILURE
}

/// A name, and the rest as this computer has it.
fn answers(user: String) -> Answers {
    let console = fs::read_to_string("/etc/vconsole.conf").unwrap_or_default();
    let value = |key: &str| {
        let mut lines = console.lines().filter_map(|line| line.split_once('='));
        let found = lines.find(|(is, _)| is.trim() == key);
        found.map(|(_, value)| value.trim().trim_matches(['"', '\'']).to_owned())
    };
    let layout = value("XKBLAYOUT").filter(|layout| !layout.is_empty());
    let zone = fs::read_link("/etc/localtime").ok();
    let zone = zone.as_deref().and_then(Path::to_str);
    let zone = zone.and_then(|zone| Some(zone.split_once("/zoneinfo/")?.1.to_owned()));
    Answers {
        user,
        host: "skyarch".into(),
        locale: "en_US.UTF-8".into(),
        keyboard: Keyboard {
            layout: layout.unwrap_or_else(|| "us".into()),
            variant: value("XKBVARIANT").unwrap_or_default(),
        },
        timezone: zone.unwrap_or_else(|| "UTC".into()),
    }
}

/// As the window does (`skyarch_setup::first_start`).
pub(super) fn send(socket: &Path, answers: &Answers, password: &str) -> io::Result<Reply> {
    let mut stream = UnixStream::connect(socket)?;
    serde_json::to_writer(&stream, answers)?;
    // Never longer than this, so it doesn't leave a copy where it was before.
    let mut rest = Zeroizing::new(Vec::with_capacity(password.len() * 6 + 32));
    rest.extend_from_slice(b"\n{\"password\":");
    serde_json::to_writer(&mut *rest, password)?;
    rest.push(b'}');
    stream.write_all(&rest)?;
    stream.shutdown(Shutdown::Write)?;
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply)?;
    Ok(serde_json::from_slice(&reply)?)
}

/// None at the end of the input.
fn line(prompt: &str) -> io::Result<Option<String>> {
    print!("{prompt}");
    io::stdout().flush()?;
    let mut line = String::new();
    let read = io::stdin().lock().read_line(&mut line)?;
    Ok((read > 0).then(|| line.trim().to_owned()))
}

/// A line that isn't shown.
fn secret(prompt: &str) -> io::Result<Zeroizing<String>> {
    let stdin = io::stdin();
    let shown = tcgetattr(&stdin)?;
    let mut hidden = shown.clone();
    hidden.local_modes &= !LocalModes::ECHO;
    print!("{prompt}");
    io::stdout().flush()?;
    tcsetattr(&stdin, OptionalActions::Flush, &hidden)?;
    let mut typed = Zeroizing::new(String::with_capacity(4096));
    let read = stdin.lock().read_line(&mut typed);
    tcsetattr(&stdin, OptionalActions::Flush, &shown)?;
    println!();
    if read? == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let length = typed.trim_end_matches(['\n', '\r']).len();
    typed.truncate(length);
    Ok(typed)
}
