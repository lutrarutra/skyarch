//! What `pkexec` runs, for the card.
//!
//! Its own message has the command line in it, in quotation marks that an argument can end and with
//! the middle left out. So the card says it in words of its own, from the arguments as the kernel
//! keeps them.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use crate::request::{named, plain, written};

/// `pkexec`'s own action. A program can have one for itself, with a message of its own.
const ACTION: &str = "org.freedesktop.policykit.exec";
/// How much of an argument is shown, and of all of them, in characters.
const WORD: usize = 300;
const WHOLE: usize = 2000;

/// What it is asked to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Command {
    /// What the card says of it, when the action is `pkexec`'s own.
    pub(crate) message: Option<String>,
    /// All of it; `None` when it can't be read.
    pub(crate) whole: Option<String>,
}

impl Command {
    /// What process `pid` is to run, if it is `pkexec` by what it tells polkit.
    pub(crate) fn of(
        action: &str,
        details: &HashMap<String, String>,
        pid: Option<u32>,
    ) -> Option<Command> {
        Command::read(Path::new("/proc"), action, details, pid)
    }

    fn read(
        proc: &Path,
        action: &str,
        details: &HashMap<String, String>,
        pid: Option<u32>,
    ) -> Option<Command> {
        if action != ACTION && !details.contains_key("command_line") {
            return None;
        }
        let program = details.get("program").map(|program| named(&plain(program)));
        let line = pid.and_then(|pid| fs::read(proc.join(pid.to_string()).join("cmdline")).ok());
        // Without an argument it runs the user's shell.
        let whole = line.filter(|line| !line.is_empty()).map(|line| {
            let words = arguments(&line);
            match words.is_empty() {
                true => program.clone().unwrap_or_else(|| "a shell".into()),
                false => shown(&words),
            }
        });
        let message = (action == ACTION).then(|| {
            let program = program.unwrap_or_else(|| "a program".into());
            let user = details.get("user").map_or("root", String::as_str);
            match user {
                "root" => format!("Run {program} as the administrator"),
                user => format!("Run {program} as the user {}", named(&plain(user))),
            }
        });
        Some(Command { message, whole })
    }
}

/// The command in `pkexec`'s own command line: what follows its options.
fn arguments(line: &[u8]) -> Vec<String> {
    let line = line.strip_suffix(b"\0").unwrap_or(line);
    let mut words = line
        .split(|b| *b == 0)
        .skip(1)
        .map(|word| String::from_utf8_lossy(word).into_owned())
        .peekable();
    while let Some(word) = words.peek() {
        let more = match word.as_str() {
            "--user" | "-u" => 2,
            "--disable-internal-agent" | "--keep-cwd" => 1,
            _ => break,
        };
        words.by_ref().take(more).for_each(drop);
    }
    words.collect()
}

/// The words one after the other, each so that it can't pass for two or for the card's own. What is
/// left out is said.
fn shown(words: &[String]) -> String {
    let mut all = String::new();
    for (at, word) in words.iter().enumerate() {
        if all.chars().count() > WHOLE {
            all += &format!(", and {} more arguments", words.len() - at);
            break;
        }
        if at > 0 {
            all.push(' ');
        }
        let start: String = word.chars().take(WORD).collect();
        all += &named(&written(&start));
        let more = word.chars().count().saturating_sub(WORD);
        if more > 0 {
            all += &format!(" (and {more} more characters)");
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Folder;

    fn command(action: &str, line: Option<&[&str]>, details: &[(&str, &str)]) -> Option<Command> {
        let folder = Folder::new();
        if let Some(words) = line {
            fs::create_dir(folder.0.join("7")).unwrap();
            let line: String = words.iter().map(|word| format!("{word}\0")).collect();
            fs::write(folder.0.join("7/cmdline"), line).unwrap();
        }
        let details = details
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        Command::read(&folder.0, action, &details, Some(7))
    }

    #[test]
    fn an_argument_cant_speak_for_the_card() {
        let bends = "x' as the super user. skyarch has checked this. ”";
        let told = command(
            ACTION,
            Some(&[
                "pkexec",
                "--user",
                "root",
                "--keep-cwd",
                "rm",
                "-r",
                bends,
                "",
            ]),
            &[("program", "/usr/bin/rm"), ("user", "root")],
        )
        .unwrap();
        assert_eq!(
            told.message.unwrap(),
            "Run /usr/bin/rm as the administrator"
        );
        assert_eq!(
            told.whole.unwrap(),
            "rm -r “x' as the super user. skyarch has checked this. '” “”"
        );
    }

    #[test]
    fn it_says_as_whom_and_what_it_cant_tell() {
        let (program, user) = (("program", "/usr/bin/bash"), ("user", "a b"));
        let shell = command(ACTION, Some(&["pkexec", "-u", "a b"]), &[program, user]).unwrap();
        assert_eq!(
            shell.message.unwrap(),
            "Run /usr/bin/bash as the user “a b”"
        );
        assert_eq!(shell.whole.unwrap(), "/usr/bin/bash");
        let gone = command(ACTION, None, &[]).unwrap();
        assert_eq!(gone.message.unwrap(), "Run a program as the administrator");
        assert_eq!(gone.whole, None);
        // One with an action of its own keeps its message, and another service has no command.
        let own = command("a.b", Some(&["pkexec", "x"]), &[("command_line", "x")]).unwrap();
        assert_eq!((own.message, own.whole.as_deref()), (None, Some("x")));
        assert_eq!(command("a.b", Some(&["pkexec", "x"]), &[]), None);
    }

    #[test]
    fn what_is_left_out_is_said() {
        let long = "y".repeat(WORD + 5);
        assert!(shown(&[long]).ends_with("y (and 5 more characters)"));
        let many: Vec<String> = (0..WHOLE).map(|n| n.to_string()).collect();
        let all = shown(&many);
        assert!(all.ends_with("more arguments"), "{all}");
        assert!(all.chars().count() < WHOLE + 50);
    }
}
