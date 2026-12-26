//! The talk with polkit's helper (`polkit-agent-helper-1`), which checks the person's password with
//! PAM and tells polkit how it went.
//!
//! polkit 127 and later listens on a socket and has systemd start the helper for each connection;
//! the shell's service can't gain privileges (`NoNewPrivileges`), so that is the way there. Without
//! the socket the helper is started as a program of its own, which is setuid root. Either way the
//! talk is in lines: the user's name (on the socket only) and the request's cookie, then what PAM
//! says and the answers, and `SUCCESS` or `FAILURE` at the end. polkit takes the helper's word, not
//! ours: a `SUCCESS` made up here would authorize nothing.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use crate::Secret;

/// The longest line taken from the helper.
const LONGEST: u64 = 64 * 1024;

/// Where polkit's helper is.
#[derive(Debug, Clone)]
pub struct Places {
    pub socket: PathBuf,
    pub program: PathBuf,
}

impl Default for Places {
    fn default() -> Places {
        Places {
            socket: "/run/polkit/agent-helper.socket".into(),
            program: "/usr/lib/polkit-1/polkit-agent-helper-1".into(),
        }
    }
}

/// What the helper says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    /// It waits for an answer; `hidden` when it mustn't be shown, as a password.
    Prompt {
        text: String,
        hidden: bool,
    },
    Info(String),
    Error(String),
    /// It is over: whether the person is who they say, or that the talk broke off, and why.
    Over(Result<bool, String>),
}

/// One talk with the helper, on a thread of its own. Dropped, it is broken off and says nothing
/// more.
#[derive(Debug)]
pub struct Talk {
    answers: Sender<Secret>,
    line: Arc<Line>,
}

impl Talk {
    /// Has polkit's helper check that the person is `user`, for the request that `cookie` names.
    /// `first` answers the first prompt for something hidden; `tell` gets the rest.
    pub fn start(
        places: &Places,
        user: &str,
        cookie: &str,
        first: Secret,
        tell: impl Fn(Said) + Send + 'static,
    ) -> Talk {
        let (answers, answered) = mpsc::channel();
        let line = Arc::new(Line::default());
        let talk = Talk {
            answers,
            line: line.clone(),
        };
        let (places, user, cookie) = (places.clone(), user.to_owned(), cookie.to_owned());
        thread::spawn(move || {
            let mut first = Some(first);
            let over = converse(&places, &user, &cookie, &line, |said| {
                let hidden = matches!(said, Said::Prompt { hidden: true, .. });
                let asks = matches!(said, Said::Prompt { .. });
                if hidden && let Some(answer) = first.take().filter(|first| !first.is_empty()) {
                    return Some(answer);
                }
                line.tell(&tell, said);
                // Until it is answered, or the talk is dropped.
                asks.then(|| answered.recv().ok()).flatten()
            });
            line.tell(&tell, Said::Over(over.map_err(|e| e.to_string())));
        });
        talk
    }

    /// Answers the prompt that waits.
    pub fn answer(&self, answer: Secret) {
        // Over already: it says so itself.
        let _ = self.answers.send(answer);
    }
}

impl Drop for Talk {
    fn drop(&mut self) {
        self.line.cut();
    }
}

/// The connection, for breaking off a talk from another thread.
#[derive(Debug, Default)]
struct Line(Mutex<State>);

#[derive(Debug, Default)]
struct State {
    open: Option<UnixStream>,
    cut: bool,
}

impl Line {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Keeps `stream` to be cut; false when the talk was broken off before it began.
    fn open(&self, stream: &UnixStream) -> io::Result<bool> {
        let mut state = self.state();
        state.open = Some(stream.try_clone()?);
        Ok(!state.cut)
    }

    /// The helper reads the end of its input then, and gives up.
    fn cut(&self) {
        let mut state = self.state();
        state.cut = true;
        if let Some(stream) = state.open.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    fn tell(&self, tell: &impl Fn(Said), said: Said) {
        // Asked under the lock: once the talk is dropped, nothing more is said.
        let state = self.state();
        if !state.cut {
            tell(said);
        }
    }
}

/// Talks with the helper to the end: `says` gets each thing it says, and returns the answer to a
/// prompt, or nothing when none comes any more. Whether the helper said yes.
fn converse(
    places: &Places,
    user: &str,
    cookie: &str,
    line: &Line,
    mut says: impl FnMut(Said) -> Option<Secret>,
) -> io::Result<bool> {
    // Each is a line of its own to the helper.
    if [user, cookie].iter().any(|s| s.contains(['\n', '\0'])) {
        return Err(io::Error::other("polkit's request isn't as expected"));
    }
    let reached = connect(places, user, cookie)?;
    if !line.open(&reached.stream)? {
        return Ok(false);
    }
    let mut writes = &reached.stream;
    let mut reads = BufReader::new(&reached.stream);
    loop {
        let mut read = Vec::new();
        (&mut reads).take(LONGEST).read_until(b'\n', &mut read)?;
        if read.pop() != Some(b'\n') {
            return Err(io::Error::other("polkit's helper ended without an answer"));
        }
        let said = match parse(&read) {
            Some(Said::Over(over)) => return over.map_err(io::Error::other),
            Some(said) => said,
            None => return Err(io::Error::other("polkit's helper said something unknown")),
        };
        let asks = matches!(said, Said::Prompt { .. });
        match says(said) {
            Some(answer) => writes.write_all(answer.line())?,
            None if asks => return Ok(false),
            None => {}
        }
    }
}

/// Reaches the helper and names the user and the request.
fn connect(places: &Places, user: &str, cookie: &str) -> io::Result<Reached> {
    if let Ok(mut stream) = UnixStream::connect(&places.socket) {
        stream.write_all(format!("{user}\n{cookie}\n").as_bytes())?;
        return Ok(Reached {
            stream,
            helper: None,
        });
    }
    let (stream, theirs) = UnixStream::pair()?;
    let helper = Command::new(&places.program)
        .arg(user)
        .stdin(Stdio::from(OwnedFd::from(theirs.try_clone()?)))
        .stdout(Stdio::from(OwnedFd::from(theirs)))
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            io::Error::other(format!(
                "polkit's helper can't be reached: {} isn't there, and {} doesn't start ({e})",
                places.socket.display(),
                places.program.display()
            ))
        })?;
    let mut reached = Reached {
        stream,
        helper: Some(helper),
    };
    reached.stream.write_all(format!("{cookie}\n").as_bytes())?;
    Ok(reached)
}

/// The way to the helper, and the helper itself when it was started here.
struct Reached {
    stream: UnixStream,
    helper: Option<Child>,
}

impl Drop for Reached {
    fn drop(&mut self) {
        // One that systemd started ends with the connection. One of ours may wait for a finger on a
        // reader, and none may be left behind; what it had to tell polkit it told before its last
        // line.
        let _ = self.stream.shutdown(Shutdown::Both);
        if let Some(helper) = &mut self.helper {
            let _ = helper.kill();
            let _ = helper.wait();
        }
    }
}

/// What a line of the helper's says; `None` for one it doesn't have.
fn parse(line: &[u8]) -> Option<Said> {
    let line = String::from_utf8_lossy(&unescape(line)).into_owned();
    let after = |start: &str| line.strip_prefix(start).map(|text| text.trim().to_owned());
    if let Some(text) = after("PAM_PROMPT_ECHO_OFF ") {
        Some(Said::Prompt { text, hidden: true })
    } else if let Some(text) = after("PAM_PROMPT_ECHO_ON ") {
        Some(Said::Prompt {
            text,
            hidden: false,
        })
    } else if let Some(text) = after("PAM_ERROR_MSG ") {
        Some(Said::Error(text))
    } else if let Some(text) = after("PAM_TEXT_INFO ") {
        Some(Said::Info(text))
    } else {
        match line.trim_end() {
            "SUCCESS" => Some(Said::Over(Ok(true))),
            "FAILURE" => Some(Said::Over(Ok(false))),
            _ => None,
        }
    }
}

/// `line` as it was before the helper escaped it (GLib's `g_strescape`): what isn't ASCII comes as
/// octal numbers.
fn unescape(line: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(line.len());
    let mut bytes = line.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            out.push(byte);
            continue;
        }
        match bytes.next() {
            Some(digit @ b'0'..=b'7') => {
                let mut value = u32::from(digit - b'0');
                for _ in 0..2 {
                    let Some(digit) = bytes.next_if(|b| (b'0'..=b'7').contains(b)) else {
                        break;
                    };
                    value = value * 8 + u32::from(digit - b'0');
                }
                // Three digits can say more than a byte has; GLib doesn't write those.
                out.push(value as u8);
            }
            Some(b'b') => out.push(8),
            Some(b'f') => out.push(12),
            Some(b'n') => out.push(b'\n'),
            Some(b'r') => out.push(b'\r'),
            Some(b't') => out.push(b'\t'),
            Some(b'v') => out.push(11),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::testing::{Pam, program, secret};

    const WAIT: Duration = Duration::from_secs(20);

    fn talk(places: &Places, first: &str) -> (Talk, mpsc::Receiver<Said>) {
        let (tell, told) = mpsc::channel();
        let talk = Talk::start(places, "sky", "7-abc-1-def", secret(first), move |said| {
            let _ = tell.send(said);
        });
        (talk, told)
    }

    #[test]
    fn the_password_answers_the_first_hidden_prompt() {
        let pam = Pam::password("hunter2");
        let (_talk, told) = talk(&pam.places, "hunter2");
        assert_eq!(told.recv_timeout(WAIT), Ok(Said::Over(Ok(true))));
        assert_eq!(pam.heard(), ["sky", "7-abc-1-def", "hunter2"]);
        let (_talk, told) = talk(&pam.places, "hunter3");
        assert_eq!(told.recv_timeout(WAIT), Ok(Said::Over(Ok(false))));
    }

    #[test]
    fn a_further_question_is_the_persons_to_answer() {
        let pam = Pam::new(|pam| {
            pam.says("PAM_TEXT_INFO Second factor\\041");
            let password = pam.asks("PAM_PROMPT_ECHO_OFF Password: ");
            let code = pam.asks("PAM_PROMPT_ECHO_ON Code: ");
            password == "pw" && code == "123"
        });
        let (talk, told) = talk(&pam.places, "pw");
        assert_eq!(
            told.recv_timeout(WAIT),
            Ok(Said::Info("Second factor!".into()))
        );
        assert_eq!(
            told.recv_timeout(WAIT),
            Ok(Said::Prompt {
                text: "Code:".into(),
                hidden: false
            })
        );
        talk.answer(secret("123"));
        assert_eq!(told.recv_timeout(WAIT), Ok(Said::Over(Ok(true))));
    }

    #[test]
    fn a_password_never_answers_a_prompt_that_is_shown() {
        let pam = Pam::new(|pam| pam.asks("PAM_PROMPT_ECHO_ON login: ") == "sky");
        let (_talk, told) = talk(&pam.places, "hunter2");
        assert!(matches!(
            told.recv_timeout(WAIT),
            Ok(Said::Prompt { hidden: false, .. })
        ));
        assert_eq!(pam.heard(), ["sky", "7-abc-1-def"]);
    }

    #[test]
    fn dropped_it_breaks_off_and_says_nothing_more() {
        let pam = Pam::new(|pam| pam.asks("PAM_PROMPT_ECHO_OFF Code: ") == "x");
        let (talk, told) = talk(&pam.places, "");
        assert!(matches!(told.recv_timeout(WAIT), Ok(Said::Prompt { .. })));
        drop(talk);
        // The thread ends, and with it what tells.
        assert_eq!(
            told.recv_timeout(WAIT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        pam.ended(WAIT);
    }

    #[test]
    fn without_the_socket_the_helper_is_started() {
        // Its name comes as an argument then, and the cookie on its input.
        let script = program(
            "read -r cookie\n\
             echo 'PAM_PROMPT_ECHO_OFF Password: '\n\
             read -r password\n\
             test \"$1 $cookie $password\" = 'sky 7-abc-1-def hunter2' && echo SUCCESS || echo FAILURE\n",
        );
        let (_talk, told) = talk(&script.places, "hunter2");
        assert_eq!(told.recv_timeout(WAIT), Ok(Said::Over(Ok(true))));
        let (_talk, told) = talk(&script.places, "wrong");
        assert_eq!(told.recv_timeout(WAIT), Ok(Said::Over(Ok(false))));
    }

    #[test]
    fn what_breaks_off_is_no_yes() {
        let nowhere = Places {
            socket: "/nonexistent/socket".into(),
            program: "/nonexistent/helper".into(),
        };
        let (_talk, told) = talk(&nowhere, "hunter2");
        assert!(matches!(told.recv_timeout(WAIT), Ok(Said::Over(Err(_)))));
        for script in ["exit 0\n", "echo SUCCESSFUL\n", "printf SUCCESS\n"] {
            let helper = program(script);
            let (_talk, told) = talk(&helper.places, "hunter2");
            let said = told.recv_timeout(WAIT);
            assert!(matches!(said, Ok(Said::Over(Err(_)))), "{script} {said:?}");
        }
    }

    #[test]
    fn a_name_or_cookie_of_two_lines_isnt_sent() {
        let (tell, told) = mpsc::channel();
        let pam = Pam::password("x");
        let _talk = Talk::start(&pam.places, "sky", "a\nroot", secret("x"), move |said| {
            let _ = tell.send(said);
        });
        assert!(matches!(told.recv_timeout(WAIT), Ok(Said::Over(Err(_)))));
        assert!(pam.heard().is_empty());
    }

    #[test]
    fn lines_are_read_as_glib_wrote_them() {
        assert_eq!(unescape(br"Passwort f\303\274r"), "Passwort für".as_bytes());
        assert_eq!(unescape(br#"a\"b\\c\n"#), b"a\"b\\c\n");
        assert_eq!(parse(b"PAM_ERROR_MSG no"), Some(Said::Error("no".into())));
        assert_eq!(parse(b"PAM_PROMPT_ECHO_OFFx"), None);
        assert_eq!(parse(b"SUCCESS"), Some(Said::Over(Ok(true))));
    }
}
