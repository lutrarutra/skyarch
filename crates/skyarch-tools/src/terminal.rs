//! What `skyarchd` and `skyarch terminal` say to each other: the daemon has a command of the agent's run where
//! the person sees it, in a window of their default terminal.
//!
//! Any terminal that runs a given program will do. The daemon starts it with `skyarch terminal SOCKET`, which
//! connects to that socket once; the daemon takes one connection, of that program alone, and removes the socket
//! before the first command. So no command ever runs while there is something it could connect to, and what came
//! of it is told by the program that ran it and by nobody else. A line of JSON each way is a message.

use std::io::{self, BufRead, Read};

use serde::{Deserialize, Serialize};

/// The most of what a command printed that is passed on, in bytes: the end.
pub const PASSED_ON: usize = 64 * 1024;
/// The longest line, with every byte of the output written out.
const LINE: u64 = 1 << 20;

/// What the daemon says.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    /// Run this.
    Run(Run),
    /// Start a developer agent with a task, for the person to go on with: the only order of its terminal. It isn't
    /// ended with the daemon, or by it.
    Develop(Develop),
    /// End what runs, with all it started.
    Stop,
    /// No more commands come for now; the window stays until the person closes it. In words, why.
    Over(String),
    /// Close the window.
    Close,
}

/// A command to run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    /// Its number in this terminal.
    pub number: u32,
    /// The number of the terminal, where there are several.
    #[serde(default)]
    pub terminal: u32,
    /// As the person is shown it: what the agent asked for, with what can't be seen written out.
    pub shown: String,
    /// What bash gets.
    pub script: String,
    /// The folder it runs in, and that as it is shown.
    pub folder: String,
    pub folder_shown: String,
    /// Said over it, if anything: that nobody was asked.
    #[serde(default)]
    pub note: String,
    /// How long it may take, in seconds.
    pub seconds: u64,
    /// For a command that only looks: the kernel holds it to that.
    #[serde(default)]
    pub looks: Option<Looks>,
}

/// A developer agent to start, and its task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Develop {
    /// Its ID, as `skyarch agent list` has it, and its name.
    pub agent: String,
    pub name: String,
    /// Its program, and whether that is the person's own installation.
    pub program: String,
    pub own: bool,
    /// An argument of the program's, which no shell reads.
    pub task: String,
    pub folder: String,
    /// It draws icons, which its commands may then do (`skyarch icons`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub icons: bool,
}

/// How a developer agent stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stands {
    Works,
    /// It has done what it was given, and waits for more.
    Finished,
    /// It asked the person something.
    Waits,
    /// It gave up, as it says.
    Failed,
    /// It says nothing, and nothing has changed in its terminal for a while: it finished, or it waits.
    Quiet,
}

/// What a command that only looks may read, besides the system's programs and `/etc`. It writes nothing and
/// reaches no network and no other program.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Looks {
    /// The folder.
    pub folder: String,
    /// What the system says of itself: processes, processors, disks, installed packages.
    #[serde(default)]
    pub system: bool,
}

/// What the terminal says.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum News {
    /// The command goes on: the last line it printed, and whether it waits for a password.
    Goes { last: String, password: bool },
    /// The developer agent stands otherwise than before.
    Stands(Stands),
    /// It is over.
    Ended(Ended),
}

/// How a command ended.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ended {
    pub number: u32,
    /// Its exit code, if it had one; one that a signal ended has that instead.
    pub code: Option<i32>,
    pub signal: Option<i32>,
    /// Ended by [`Order::Stop`], or at its time limit.
    pub stopped: bool,
    pub too_long: bool,
    /// Why it couldn't be started.
    #[serde(default)]
    pub failed: Option<String>,
    /// The end of what it printed, as it was sent to the terminal.
    pub output: String,
    /// How many bytes came before that.
    pub left_out: u64,
    /// How long it took.
    pub ms: u64,
}

/// `message` as the line that says it.
pub fn line(message: &impl Serialize) -> String {
    let mut line = serde_json::to_string(message).expect("plain data");
    line.push('\n');
    line
}

/// The next message; `None` once the other side is gone, or says what can't be read.
pub fn next<T: for<'a> Deserialize<'a>>(from: &mut impl BufRead) -> io::Result<Option<T>> {
    let mut line = String::new();
    let read = from.by_ref().take(LINE).read_line(&mut line)?;
    if read == 0 || !line.ends_with('\n') {
        return Ok(None);
    }
    serde_json::from_str(&line)
        .map(Some)
        .map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_said_is_what_is_heard() {
        let run = Order::Run(Run {
            number: 1,
            terminal: 1,
            shown: "ls".into(),
            script: "ls\n".into(),
            folder: "/tmp".into(),
            folder_shown: "/tmp".into(),
            note: String::new(),
            seconds: 60,
            looks: Some(Looks::default()),
        });
        let said = line(&run) + &line(&Order::Stop);
        let mut from = said.as_bytes();
        assert_eq!(next::<Order>(&mut from).unwrap(), Some(run));
        assert_eq!(next::<Order>(&mut from).unwrap(), Some(Order::Stop));
        assert_eq!(next::<Order>(&mut from).unwrap(), None);
        assert!(next::<Order>(&mut "nonsense\n".as_bytes()).is_err());
    }

    #[test]
    fn the_most_output_fits_a_line() {
        let ended = News::Ended(Ended {
            // Six bytes each once written out.
            output: "\u{1b}".repeat(PASSED_ON),
            ..Ended::default()
        });
        assert!((line(&ended).len() as u64) < LINE);
    }
}
