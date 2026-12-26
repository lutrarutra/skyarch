//! The control protocol between `skyarchd` and its clients.
//!
//! A Unix socket at `$XDG_RUNTIME_DIR/skyarch/control.sock`, in a directory only the user can
//! enter. Each line a client writes is a [`Request`]; the daemon answers each with one [`Reply`]
//! line carrying the same `id`. Every request names its actor, which the audit log records along
//! with the process the daemon sees on the other end of the socket.

use std::fmt;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Action;

/// The protocol version this crate speaks.
pub const PROTOCOL: u32 = 1;

/// One request to the daemon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    /// Protocol version; the daemon refuses others.
    pub v: u32,
    /// Chosen by the client; the reply carries it back.
    pub id: u64,
    /// Who is asking: `cli` for a person at the command line, `agent` for the agent loop.
    pub actor: String,
    /// What is asked.
    #[serde(flatten)]
    pub call: Call,
}

/// What a request asks for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
pub enum Call {
    /// The daemon's name, version and process.
    Hello,
    /// A request in words, such as "open a terminal and type hello world". The agent plans the
    /// actions (with the local grammar, or the model) and carries them out.
    Ask {
        /// The request.
        text: String,
        /// The ID of a workflow that it calls, as its time does.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skill: Option<String>,
    },
    /// What the agent would be told about a request besides the screen: the status lines and
    /// what the request's words call for. Nothing is done.
    Context {
        /// The request.
        text: String,
    },
    /// What the model would get for a lookup: `what` names a source (`apps`, `windows`, `time`).
    Lookup {
        /// The source.
        what: String,
        /// A few words, or empty for everything.
        #[serde(default)]
        query: String,
    },
    /// The settings the agent can change, with their values now; those whose words match
    /// `query`, or all.
    Settings {
        /// A few words, or empty for every setting.
        #[serde(default)]
        query: String,
    },
    /// Turn a skill on or off. On asks the person's consent in the shell, with a key press,
    /// whoever asks.
    Skill {
        /// The skill's ID. (Not `id`: the request's own `id` shares its object.)
        skill: String,
        /// On or off.
        on: bool,
    },
    /// Use the person's own build of skyarch from now on. Asks their consent as [`Call::Skill`] does. Whoever asks
    /// starts the programs anew.
    OwnBuild {
        /// The build, as `skyarch own` names it.
        build: String,
    },
    /// Do something to the desktop.
    Act {
        /// The action.
        action: Action,
    },
    /// Ask the person, a few questions at once, and wait for their answers. Only an agent asks, as a
    /// tool of its request: the control socket refuses it.
    Questions {
        /// The questions, in the order they are shown.
        questions: Vec<Question>,
    },
    /// Read a web page as text. Only an agent does, as a tool of its request.
    ReadPage {
        /// Its address.
        url: String,
        /// Which part of a long one, from 1.
        #[serde(default = "first")]
        part: usize,
    },
    /// Read what the person attached to a message. Only an agent does, as a tool of its request.
    ReadAttachment {
        /// Its number, as the message gives it.
        attachment: u32,
        /// Which part of a long text, from 1.
        #[serde(default = "first")]
        part: usize,
    },
    /// Show the person what is done and what is next. Only an agent does, as a tool of its request.
    Todo {
        /// The whole list, in its order.
        items: Vec<Todo>,
    },
    /// How the developer agent stands that this chat handed a task to ([`Action::Develop`]). Only an agent asks, as a
    /// tool of its request.
    Development {
        /// How long to wait for news; without it none is waited for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        minutes: Option<u32>,
    },
    /// What an agent sees, as the MCP server's `observe` tool gives it: the focused monitor
    /// scaled down as PNG (base64), the monitor's place in the layout, the windows on it, and the
    /// focused window's controls and terminal text where they can be read.
    Observe,
    /// Save the latest frame of a monitor as PNG.
    Screenshot {
        /// Where, as an absolute path.
        path: PathBuf,
        /// The monitor; the focused one if not given.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        /// One window alone, by its Hyprland address, in place of a monitor: captured on its
        /// own, so a window on a workspace that isn't shown is seen too.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<String>,
        /// Wait until the screen has been still this many milliseconds first.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        settle_ms: Option<u64>,
    },
}

fn first() -> usize {
    1
}

/// An entry of an agent's list ([`Call::Todo`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Todo {
    /// What is to do, in a few words.
    pub text: String,
    /// How far it is.
    pub state: TodoState,
}

/// How far an entry of an agent's list is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TodoState {
    /// Done.
    Done,
    /// Being done.
    Now,
    /// Still to do.
    Next,
}

/// A question for the person ([`Call::Questions`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    /// The question, in plain text.
    pub question: String,
    /// What it is about in a word or two; may be empty.
    #[serde(default)]
    pub heading: String,
    /// What to choose from; empty when only text answers it.
    #[serde(default)]
    pub choices: Vec<Choice>,
    /// Whether more than one choice may be picked.
    #[serde(default)]
    pub several: bool,
    /// Whether it takes text, beside the choices or in their place.
    #[serde(default)]
    pub text: bool,
}

/// One choice of a [`Question`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    /// The choice itself, in a few words.
    pub label: String,
    /// More about it; may be empty.
    #[serde(default)]
    pub about: String,
}

/// The daemon's answer to one request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    /// Protocol version.
    pub v: u32,
    /// The request's `id`.
    pub id: u64,
    /// Whether it succeeded.
    pub ok: bool,
    /// What it produced, when it succeeded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// Why not, when it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Reply {
    /// A successful reply.
    pub fn ok(id: u64, result: Value) -> Reply {
        Reply {
            v: PROTOCOL,
            id,
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    /// A failed reply.
    pub fn error(id: u64, error: impl Into<String>) -> Reply {
        Reply {
            v: PROTOCOL,
            id,
            ok: false,
            result: None,
            error: Some(error.into()),
        }
    }
}

/// The control socket's path, from `XDG_RUNTIME_DIR`.
pub fn socket_path() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(PathBuf::from(runtime).join("skyarch").join("control.sock"))
}

/// The MCP server's socket path, beside the control socket: `skyarch mcp` relays a harness's MCP
/// messages to it.
pub fn mcp_socket_path() -> Option<PathBuf> {
    Some(socket_path()?.with_file_name("mcp.sock"))
}

/// What can go wrong talking to the daemon.
#[derive(Debug)]
pub enum ClientError {
    /// `XDG_RUNTIME_DIR` is not set.
    NoRuntimeDir,
    /// The daemon isn't running (or the socket can't be reached).
    Connect(PathBuf, io::Error),
    /// Reading or writing the socket failed.
    Io(io::Error),
    /// The daemon sent something that isn't a reply to the request.
    Protocol(String),
    /// The daemon refused or failed the request.
    Failed(String),
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClientError::NoRuntimeDir => f.write_str("XDG_RUNTIME_DIR is not set"),
            ClientError::Connect(path, e) => write!(
                f,
                "cannot reach skyarchd at {} ({e}); is it running? (systemctl --user status skyarchd)",
                path.display()
            ),
            ClientError::Io(e) => write!(f, "control socket: {e}"),
            ClientError::Protocol(why) => write!(f, "unexpected reply from skyarchd: {why}"),
            ClientError::Failed(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for ClientError {}

/// A connection to the daemon.
#[derive(Debug)]
pub struct Client {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    actor: String,
    next_id: u64,
}

impl Client {
    /// Connects to the daemon's socket, as `actor`.
    pub fn connect(actor: impl Into<String>) -> Result<Client, ClientError> {
        let path = socket_path().ok_or(ClientError::NoRuntimeDir)?;
        let writer = UnixStream::connect(&path).map_err(|e| ClientError::Connect(path, e))?;
        let reader = BufReader::new(writer.try_clone().map_err(ClientError::Io)?);
        Ok(Client {
            reader,
            writer,
            actor: actor.into(),
            next_id: 1,
        })
    }

    /// Sends `call` and waits for its reply.
    pub fn call(&mut self, call: Call) -> Result<Value, ClientError> {
        let id = self.next_id;
        self.next_id += 1;
        let request = Request {
            v: PROTOCOL,
            id,
            actor: self.actor.clone(),
            call,
        };
        let mut line = serde_json::to_string(&request).expect("requests serialize");
        line.push('\n');
        self.writer
            .write_all(line.as_bytes())
            .map_err(ClientError::Io)?;
        let mut answer = String::new();
        if self
            .reader
            .read_line(&mut answer)
            .map_err(ClientError::Io)?
            == 0
        {
            return Err(ClientError::Protocol(
                "skyarchd closed the connection (stopped by the kill switch?)".into(),
            ));
        }
        let reply: Reply =
            serde_json::from_str(&answer).map_err(|e| ClientError::Protocol(e.to_string()))?;
        if reply.id != id {
            return Err(ClientError::Protocol(format!(
                "reply to request {} while waiting for {id}",
                reply.id
            )));
        }
        match (reply.ok, reply.result, reply.error) {
            (true, result, _) => Ok(result.unwrap_or(Value::Null)),
            (false, _, error) => Err(ClientError::Failed(
                error.unwrap_or_else(|| "failed without a reason".into()),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_flat_json_lines() {
        let request = Request {
            v: PROTOCOL,
            id: 7,
            actor: "cli".into(),
            call: Call::Act {
                action: Action::Type {
                    text: "hello world".into(),
                },
            },
        };
        let json = serde_json::to_string(&request).unwrap();
        assert_eq!(
            json,
            r#"{"v":1,"id":7,"actor":"cli","call":"act","action":{"action":"type","text":"hello world"}}"#
        );
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), request);
        let hello: Request =
            serde_json::from_str(r#"{"v":1,"id":1,"actor":"cli","call":"hello"}"#).unwrap();
        assert_eq!(hello.call, Call::Hello);
    }

    #[test]
    fn every_call_survives_the_flat_request() {
        // A call's field named like the request's own (`v`, `id`, `actor`) would be lost.
        let calls = [
            Call::Hello,
            Call::Ask {
                text: "x".into(),
                skill: Some("y".into()),
            },
            Call::Context { text: "x".into() },
            Call::Lookup {
                what: "apps".into(),
                query: "x".into(),
            },
            Call::Settings { query: "x".into() },
            Call::ReadPage {
                url: "https://example.com/".into(),
                part: 2,
            },
            Call::ReadAttachment {
                attachment: 7,
                part: 2,
            },
            Call::Todo {
                items: vec![Todo {
                    text: "x".into(),
                    state: TodoState::Now,
                }],
            },
            Call::Skill {
                skill: "focus-mode".into(),
                on: true,
            },
            Call::OwnBuild {
                build: "abc123".into(),
            },
            Call::Act {
                action: Action::Revert,
            },
            Call::Observe,
            Call::Screenshot {
                path: "/tmp/x.png".into(),
                output: Some("DP-1".into()),
                window: None,
                settle_ms: Some(5),
            },
        ];
        for call in calls {
            let request = Request {
                v: PROTOCOL,
                id: 9,
                actor: "cli".into(),
                call,
            };
            let json = serde_json::to_string(&request).unwrap();
            assert_eq!(
                serde_json::from_str::<Request>(&json).unwrap(),
                request,
                "{json}"
            );
        }
    }

    #[test]
    fn replies_carry_a_result_or_an_error() {
        let ok = serde_json::to_string(&Reply::ok(3, serde_json::json!({"chars": 5}))).unwrap();
        assert_eq!(ok, r#"{"v":1,"id":3,"ok":true,"result":{"chars":5}}"#);
        let failed = serde_json::to_string(&Reply::error(4, "no")).unwrap();
        assert_eq!(failed, r#"{"v":1,"id":4,"ok":false,"error":"no"}"#);
    }
}
