//! greetd's protocol (greetd-ipc(7)): JSON after its length, over the socket that `GREETD_SOCK` names. PAM asks
//! through it, and only what the person typed goes back.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;

use serde_json::{Value, json};

use crate::secret::Secret;

/// The longest answer that is read: PAM's messages are a few lines.
const LONGEST: u32 = 64 * 1024;

/// What starts after the password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    pub command: Vec<String>,
    pub environment: Vec<String>,
}

#[derive(Debug)]
pub enum Ask {
    LogIn {
        name: String,
        secret: Secret,
        start: Start,
    },
    /// To a [`Told::Question`].
    Answer(Secret),
    /// Another person, or no more questions.
    Cancel,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Told {
    /// PAM wants something else than the password: a code, a new password.
    Question { words: String, hidden: bool },
    /// What PAM says meanwhile.
    Message(String),
    /// It wasn't the password, or the account is closed; a [`Told::Message`] before says so.
    Wrong,
    /// An empty field, and the account has a password.
    Empty,
    /// The session starts when this program is gone.
    Started,
    /// greetd can't, and why.
    Broken(String),
}

/// The one side of the conversation, in a thread of its own: PAM takes two seconds for a no.
#[derive(Debug)]
pub struct Greetd(mpsc::Sender<Ask>);

impl Greetd {
    pub fn start(socket: Option<PathBuf>, told: async_channel::Sender<Told>) -> Greetd {
        let (send, asked) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(ask) = asked.recv() {
                let Ask::LogIn {
                    name,
                    secret,
                    start,
                } = ask
                else {
                    continue;
                };
                let end = connect(socket.as_ref()).and_then(|mut stream| {
                    log_in(&mut stream, &name, secret, &start, &asked, &told)
                });
                let end = match end {
                    Ok(Some(end)) => end,
                    Ok(None) => continue,
                    Err(e) => Told::Broken(format!("The login service doesn't answer: {e}")),
                };
                if told.send_blocking(end).is_err() {
                    return;
                }
            }
        });
        Greetd(send)
    }

    pub fn ask(&self, ask: Ask) {
        // The thread ends only with the program.
        let _ = self.0.send(ask);
    }
}

fn connect(socket: Option<&PathBuf>) -> io::Result<UnixStream> {
    let Some(socket) = socket else {
        return Err(io::Error::other("greetd didn't start this"));
    };
    UnixStream::connect(socket)
}

/// One login to its end; None if it was called off.
fn log_in(
    stream: &mut (impl Read + Write),
    name: &str,
    secret: Secret,
    start: &Start,
    asked: &mpsc::Receiver<Ask>,
    told: &async_channel::Sender<Told>,
) -> io::Result<Option<Told>> {
    let mut secret = Some(secret);
    send(
        stream,
        &json!({ "type": "create_session", "username": name }),
    )?;
    loop {
        let answer = receive(stream)?;
        let text = |key: &str| answer[key].as_str().unwrap_or_default().trim().to_owned();
        match answer["type"].as_str() {
            Some("success") => break,
            Some("error") => {
                cancel(stream)?;
                return Ok(Some(if answer["error_type"] == "auth_error" {
                    Told::Wrong
                } else {
                    Told::Broken(text("description"))
                }));
            }
            Some("auth_message") => {}
            _ => return Err(io::Error::other("it isn't greetd")),
        }
        let words = text("auth_message");
        let hidden = match answer["auth_message_type"].as_str() {
            Some("secret") => true,
            Some("visible") => false,
            _ => {
                let _ = told.send_blocking(Told::Message(words));
                send(stream, &json!({ "type": "post_auth_message_response" }))?;
                continue;
            }
        };
        let reply = match secret.take() {
            // The first hidden question is for the password, whatever its words: they are in the system's language.
            Some(typed) if hidden && typed.is_empty() => {
                cancel(stream)?;
                return Ok(Some(Told::Empty));
            }
            Some(typed) if hidden => typed,
            kept => {
                secret = kept;
                let _ = told.send_blocking(Told::Question { words, hidden });
                let Ok(Ask::Answer(reply)) = asked.recv() else {
                    cancel(stream)?;
                    return Ok(None);
                };
                reply
            }
        };
        send_bytes(stream, &reply.answer())?;
    }
    send(
        stream,
        &json!({ "type": "start_session", "cmd": start.command, "env": start.environment }),
    )?;
    let answer = receive(stream)?;
    if answer["type"] == "success" {
        return Ok(Some(Told::Started));
    }
    cancel(stream)?;
    let why = answer["description"].as_str().unwrap_or("no reason given");
    Ok(Some(Told::Broken(format!(
        "The desktop can't start: {why}"
    ))))
}

fn cancel(stream: &mut (impl Read + Write)) -> io::Result<()> {
    send(stream, &json!({ "type": "cancel_session" }))?;
    receive(stream).map(drop)
}

fn send(stream: &mut impl Write, request: &Value) -> io::Result<()> {
    send_bytes(stream, request.to_string().as_bytes())
}

fn send_bytes(stream: &mut impl Write, json: &[u8]) -> io::Result<()> {
    let length = u32::try_from(json.len()).map_err(io::Error::other)?;
    stream.write_all(&length.to_ne_bytes())?;
    stream.write_all(json)?;
    stream.flush()
}

fn receive(stream: &mut impl Read) -> io::Result<Value> {
    let mut length = [0; 4];
    stream.read_exact(&mut length)?;
    let length = u32::from_ne_bytes(length);
    if length > LONGEST {
        return Err(io::Error::other("its answer is too long"));
    }
    let mut json = vec![0; length as usize];
    stream.read_exact(&mut json)?;
    serde_json::from_slice(&json).map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start() -> Start {
        Start {
            command: vec!["start-hyprland".into()],
            environment: vec!["A=b".into()],
        }
    }

    /// Plays greetd: checks what comes and answers in turn. Returns what the login said.
    fn play(password: &str, answers: Vec<Ask>, script: Vec<(Value, Value)>) -> Vec<Told> {
        let (mut ours, mut theirs) = UnixStream::pair().unwrap();
        let greetd = thread::spawn(move || {
            for (expected, answer) in script {
                assert_eq!(receive(&mut theirs).unwrap(), expected);
                send(&mut theirs, &answer).unwrap();
            }
            assert!(receive(&mut theirs).is_err(), "more than expected");
        });
        let (ask, asked) = mpsc::channel();
        answers
            .into_iter()
            .for_each(|answer| ask.send(answer).unwrap());
        drop(ask);
        let (tell, told) = async_channel::unbounded();
        let end = log_in(
            &mut ours,
            "anna",
            Secret::new(password),
            &start(),
            &asked,
            &tell,
        )
        .unwrap();
        drop((ours, tell));
        greetd.join().unwrap();
        let mut all = Vec::new();
        while let Ok(one) = told.recv_blocking() {
            all.push(one);
        }
        all.extend(end);
        all
    }

    fn create() -> Value {
        json!({ "type": "create_session", "username": "anna" })
    }
    fn message(kind: &str, words: &str) -> Value {
        json!({ "type": "auth_message", "auth_message_type": kind, "auth_message": words })
    }
    fn reply(words: &str) -> Value {
        json!({ "type": "post_auth_message_response", "response": words })
    }
    fn success() -> Value {
        json!({ "type": "success" })
    }
    fn error(kind: &str) -> Value {
        json!({ "type": "error", "error_type": kind, "description": "words" })
    }
    fn cancelled() -> (Value, Value) {
        (json!({ "type": "cancel_session" }), success())
    }
    fn started() -> (Value, Value) {
        (
            json!({ "type": "start_session", "cmd": ["start-hyprland"], "env": ["A=b"] }),
            success(),
        )
    }

    #[test]
    fn the_right_password_starts_the_session() {
        let said = play(
            "secret",
            vec![],
            vec![
                (create(), message("secret", "Password: ")),
                (reply("secret"), success()),
                started(),
            ],
        );
        assert_eq!(said, [Told::Started]);
    }

    #[test]
    fn a_wrong_one_doesnt_and_is_called_off() {
        let said = play(
            "wrong",
            vec![],
            vec![
                (create(), message("secret", "Password: ")),
                (reply("wrong"), error("auth_error")),
                cancelled(),
            ],
        );
        assert_eq!(said, [Told::Wrong]);
    }

    #[test]
    fn what_pam_says_is_passed_on() {
        let nothing = json!({ "type": "post_auth_message_response" });
        let said = play(
            "secret",
            vec![],
            vec![
                (create(), message("info", "The account is locked")),
                (nothing.clone(), message("error", "(10 minutes left)")),
                (nothing, message("secret", "Password: ")),
                (reply("secret"), error("auth_error")),
                cancelled(),
            ],
        );
        let message = |words: &str| Told::Message(words.into());
        assert_eq!(
            said,
            [
                message("The account is locked"),
                message("(10 minutes left)"),
                Told::Wrong
            ]
        );
    }

    #[test]
    fn a_second_question_is_the_persons_to_answer() {
        let said = play(
            "secret",
            vec![Ask::Answer(Secret::new("123456"))],
            vec![
                (create(), message("secret", "Password: ")),
                (reply("secret"), message("visible", "Code: ")),
                (reply("123456"), success()),
                started(),
            ],
        );
        assert_eq!(
            said,
            [
                Told::Question {
                    words: "Code:".into(),
                    hidden: false
                },
                Told::Started
            ]
        );
    }

    #[test]
    fn the_password_isnt_given_to_a_question_that_shows_it() {
        let said = play(
            "secret",
            vec![Ask::Answer(Secret::new("anna"))],
            vec![
                (create(), message("visible", "Name: ")),
                (reply("anna"), message("secret", "Password: ")),
                (reply("secret"), success()),
                started(),
            ],
        );
        assert_eq!(said.len(), 2);
        assert_eq!(said[1], Told::Started);
    }

    #[test]
    fn questions_can_be_called_off() {
        let said = play(
            "secret",
            vec![Ask::Cancel],
            vec![
                (create(), message("secret", "Password: ")),
                (reply("secret"), message("secret", "Code: ")),
                cancelled(),
            ],
        );
        assert_eq!(
            said,
            [Told::Question {
                words: "Code:".into(),
                hidden: true
            }]
        );
    }

    #[test]
    fn an_empty_field_is_no_try() {
        let said = play(
            "",
            vec![],
            vec![(create(), message("secret", "Password: ")), cancelled()],
        );
        assert_eq!(said, [Told::Empty]);
        // But who has no password gets in.
        let said = play("", vec![], vec![(create(), success()), started()]);
        assert_eq!(said, [Told::Started]);
    }

    #[test]
    fn a_session_that_cant_start_says_why() {
        let said = play(
            "secret",
            vec![],
            vec![
                (create(), message("secret", "Password: ")),
                (reply("secret"), success()),
                (started().0, error("error")),
                cancelled(),
            ],
        );
        assert_eq!(
            said,
            [Told::Broken("The desktop can't start: words".into())]
        );
    }

    #[test]
    fn without_greetd_it_says_so() {
        for socket in [None, Some(PathBuf::from("/nonexistent"))] {
            let (tell, told) = async_channel::unbounded();
            let greetd = Greetd::start(socket, tell);
            greetd.ask(Ask::LogIn {
                name: "anna".into(),
                secret: Secret::new("x"),
                start: start(),
            });
            assert!(matches!(told.recv_blocking(), Ok(Told::Broken(_))));
        }
    }

    #[test]
    fn nonsense_is_an_error() {
        for bytes in [
            &b"\xff\xff\xff\xff"[..],
            b"\x02\0\0\0{",
            b"\x01\0\0\0{",
            b"",
        ] {
            assert!(receive(&mut &*bytes).is_err());
        }
    }
}
