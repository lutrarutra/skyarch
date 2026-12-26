//! What the bar, the dock and the conversation show, watched in background threads and sent to
//! the GTK main loop: Hyprland's workspaces and windows (from its event socket, through
//! `skyarch-hypr`), and the agent's status, requests and approvals (from the daemon's
//! `ai.skyarch.Agent1` object on the session bus), and what the agents' accounts have used (its
//! `ai.skyarch.AgentUsage1`), what it hears (its `ai.skyarch.Voice1`), and the applications that want a
//! picture of the screen (its `ai.skyarch.Pictures1`, answered with [`give_picture`]), and what the agents
//! ask the person (its `ai.skyarch.Questions1`, answered with [`answer_questions`]). What the models take of the
//! computer (its `ai.skyarch.Load1`) is asked for only while it is shown ([`follow_load`]). [`ask`] asks the
//! agent, [`decide`] answers an approval, [`stop`] stops a request.

use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{LazyLock, Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::Duration;

use async_channel::Sender;
use serde_json::Value;
use skyarch_hypr::{AGENT_POINTER, Address, Event, EventStream, Instance, Pointed, Window};
use zbus::blocking::fdo::{DBusProxy, PropertiesProxy};
use zbus::blocking::{Connection, MessageIterator};
use zbus::fdo;
use zbus::message::{Flags, Type as MessageType};
use zbus::names::InterfaceName;
use zbus::{MatchRule, Message};

use crate::closing;
use crate::coders::Coder;
use crate::conversation::Elsewhere;
use crate::load::Load;
use crate::login;
use crate::power;
use crate::runs::{self, Follower, Id, Run};
use crate::screenshot::Ask;
use crate::shortcuts;
use crate::usage::Usage;
use crate::voice::{Speech, Voice};
use crate::waves;
pub use skyarch_system::agents::{AgentModel, AgentOption, ModelOption, SKYARCH};
use skyarch_system::shortcuts::Shortcuts;

/// The daemon's name and object (skyarchd's `bus` module).
pub const AGENT_NAME: &str = "ai.skyarch.Agent1";
pub const AGENT_PATH: &str = "/ai/skyarch/Agent1";
/// The daemon's object for the agents that answer (skyarchd's `bus::agents`).
pub const AGENTS_PATH: &str = "/ai/skyarch/Agents1";
pub const AGENTS_INTERFACE: &str = "ai.skyarch.Agents1";
/// The daemon's object for the agents' usage limits and spend (skyarchd's `bus::usage`).
const USAGE_PATH: &str = "/ai/skyarch/AgentUsage1";
const USAGE_INTERFACE: &str = "ai.skyarch.AgentUsage1";
const VOICE_PATH: &str = "/ai/skyarch/Voice1";
const VOICE_INTERFACE: &str = "ai.skyarch.Voice1";
const VOICE: (&str, &str) = (VOICE_PATH, VOICE_INTERFACE);
/// The daemon's object for pictures of the screen (skyarchd's `bus::pictures`).
const PICTURES_PATH: &str = "/ai/skyarch/Pictures1";
const PICTURES_INTERFACE: &str = "ai.skyarch.Pictures1";
/// The daemon's object for the agents' questions (skyarchd's `bus::questions`).
pub const MESSAGES_PATH: &str = "/ai/skyarch/Messages1";
pub const MESSAGES_INTERFACE: &str = "ai.skyarch.Messages1";

const QUESTIONS_PATH: &str = "/ai/skyarch/Questions1";
const QUESTIONS_INTERFACE: &str = "ai.skyarch.Questions1";

/// The daemon's object for the developer agents in the person's terminals (skyarchd's `bus::coders`).
const CODERS_PATH: &str = "/ai/skyarch/CodingAgents1";
const CODERS_INTERFACE: &str = "ai.skyarch.CodingAgents1";

/// An object of the daemon's with a property that is followed: most say what waits for the person.
#[derive(Clone, Copy)]
struct Waits {
    /// For the threads that follow it.
    name: &'static str,
    path: &'static str,
    interface: &'static str,
    property: &'static str,
    /// What the property says, of this run; nothing waits where it is empty.
    read: fn(Run, &str) -> Update,
    /// That nothing waits.
    none: fn() -> Update,
}

const PICTURES: Waits = Waits {
    name: "pictures",
    path: PICTURES_PATH,
    interface: PICTURES_INTERFACE,
    property: "Asked",
    read: |run, asked| Update::Pictures(Wanted::list(run, asked)),
    none: || Update::Pictures(Vec::new()),
};
const QUESTIONS: Waits = Waits {
    name: "questions",
    path: QUESTIONS_PATH,
    interface: QUESTIONS_INTERFACE,
    property: "Asked",
    read: |run, asked| Update::Questions(Asked::list(run, asked)),
    none: || Update::Questions(Vec::new()),
};
const CODERS: Waits = Waits {
    name: "developer agents",
    path: CODERS_PATH,
    interface: CODERS_INTERFACE,
    property: "Running",
    read: |_, running| Update::Coders(Coder::list(running)),
    none: || Update::Coders(Vec::new()),
};

/// The daemon's object for what the models take of the computer (skyarchd's `bus::load`), and how often it is
/// asked: the second time sooner, as only then it can tell how busy the processor is.
const LOAD_PATH: &str = "/ai/skyarch/Load1";
const LOAD_INTERFACE: &str = "ai.skyarch.Load1";
const LOAD_AT_FIRST: Duration = Duration::from_millis(400);
const LOAD_EVERY: Duration = Duration::from_secs(1);

/// The states of a request that is over.
const ENDED: [&str; 4] = ["done", "failed", "declined", "stopped"];

/// How long to wait before trying again when Hyprland or the bus is gone.
const RETRY: Duration = Duration::from_secs(2);

/// How often the main loop is asked for a sign of life while the microphone is open, and how long it may
/// take to give one: short stalls don't end what the person says.
const LIFE_EVERY: Duration = Duration::from_secs(2);
const LIFE_WITHIN: Duration = Duration::from_secs(4);
/// How long the shell waits for an answer of Hyprland's, on the main loop as well: one that doesn't come
/// is no reason yet to shut the microphone.
const HYPRLAND_WITHIN: Duration = Duration::from_millis(1500);

/// A change for the bar.
#[derive(Debug, Clone)]
pub enum Update {
    Workspaces(Workspaces),
    /// Every window, as Hyprland lists them.
    Windows(Vec<Window>),
    /// A window asks for attention.
    Urgent(Address),
    /// What becomes of a window that is closed.
    Closing(closing::Told),
    /// Another version of skyarch may have been chosen, the person's own or the official one.
    Chosen,
    /// Something that may be the person turning away from the floating card.
    Elsewhere(Elsewhere),
    /// The desktop's shortcuts: there are others now, or other keys.
    Shortcuts(Shortcuts),
    /// The user pressed a shortcut of their own for the application with this ID.
    Open(String),
    /// The user pressed the keys of the shortcut that their tour is at, by its name.
    Practised(String),
    /// Super was tapped, alone.
    Tapped,
    /// The user pressed a key for a screenshot.
    Screenshot(Ask),
    /// The user pressed the computer's power button, or the keys that log out.
    Power(power::Ask),
    /// The room that bars and docks leave may be another: one came or went, or the displays did.
    Room,
    /// Hyprland read its configuration again.
    Configured,
    /// Boxed: it is much larger than the others.
    Agent(Box<Agent>),
    /// How a request goes.
    Request(Request),
    /// Where a request acts now; None: no pointer of the agent's is to show.
    Pointed(Place),
    /// What the agents' plans still allow, and what paid requests cost.
    Usage(Box<Usage>),
    /// The person pressed a key to answer an approval, that long after the machine started.
    Pressed {
        approve: bool,
        at: Duration,
    },
    /// The daemon didn't take the answer to approval `id`: it may still wait.
    NotDecided {
        id: Id,
        error: String,
    },
    /// What voice does, and could do.
    Voice(Box<Voice>),
    /// What became of listening, or of a download for it.
    Heard(Heard),
    /// Whether what is sent here is taken up: the answer to give at once.
    Alive(mpsc::SyncSender<()>),
    /// The applications that want a picture of the screen, or a colour from it, oldest first.
    Pictures(Vec<Wanted>),
    /// What the agents ask the person, oldest first.
    Questions(Vec<Asked>),
    /// The developer agents that run in the person's terminals, and how they stand.
    Coders(Vec<Coder>),
    /// The daemon didn't take the answers to the questions `id`.
    NotAnswered {
        id: Id,
        error: String,
    },
    /// The daemon didn't take the answer to the picture `id`.
    NotGiven {
        id: Id,
        error: String,
    },
}

/// What the daemon tells of voice as it happens.
#[derive(Debug, Clone)]
pub enum Heard {
    /// The person said this: it is asked by its number, of the run that heard it.
    Said {
        run: Run,
        utterance: u32,
        text: String,
    },
    /// This was dictated and isn't in its field; an empty one is to be let go of.
    Kept { text: String, why: String },
    /// Nothing came of listening: why, as a code and in words.
    Missed { code: String, words: String },
    /// How far the download `job` is, from 0 to 1.
    Progress { job: u32, done: f64 },
    /// A download ended without the model.
    NotDownloaded { why: String },
}
/// Where a request acts; None is nowhere any more.
pub type Place = Option<Box<(Id, Pointed)>>;

/// What an application wants of the screen: an entry of the daemon's `Asked`
/// (`ai.skyarch.Pictures1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub id: Id,
    /// One place's colour, not a picture.
    pub colour: bool,
    /// The application's name; empty when the portal doesn't know it.
    pub app: String,
}

impl Wanted {
    /// From the property of `run`.
    fn list(run: Run, asked: &str) -> Vec<Wanted> {
        let listed: Vec<Value> = serde_json::from_str(asked).unwrap_or_default();
        listed
            .iter()
            .filter_map(|wanted| {
                Some(Wanted {
                    id: run.id(u32::try_from(wanted["id"].as_u64()?).ok()?),
                    colour: match wanted["kind"].as_str()? {
                        "picture" => false,
                        "colour" => true,
                        _ => return None,
                    },
                    app: wanted["app"].as_str().unwrap_or_default().to_owned(),
                })
            })
            .collect()
    }
}

/// Questions of a request to the person: an entry of the daemon's `Asked` (`ai.skyarch.Questions1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub id: Id,
    /// The request that waits for the answers.
    pub request: Option<Id>,
    /// The workspace of its chat, and what it is about.
    pub workspace: String,
    pub goal: String,
    /// At least one.
    pub questions: Vec<Question>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Question {
    pub question: String,
    /// What it is about, in a word or two; may be empty.
    pub heading: String,
    pub choices: Vec<Offer>,
    /// More than one may be chosen.
    pub several: bool,
    /// It takes text.
    pub text: bool,
}

/// One choice of a question.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Offer {
    pub label: String,
    /// More about it; may be empty.
    pub about: String,
}

impl Asked {
    /// From the property of `run`.
    fn list(run: Run, asked: &str) -> Vec<Asked> {
        let listed: Vec<Value> = serde_json::from_str(asked).unwrap_or_default();
        let id = |value: &Value| Some(run.id(u32::try_from(value.as_u64()?).ok()?));
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
        let offer = |choice: &Value| Offer {
            label: text(&choice["label"]),
            about: text(&choice["about"]),
        };
        let question = |asked: &Value| Question {
            question: text(&asked["question"]),
            heading: text(&asked["heading"]),
            choices: list(&asked["choices"]).iter().map(offer).collect(),
            several: asked["several"] == true,
            text: asked["text"] == true,
        };
        listed
            .iter()
            .filter_map(|asked| {
                Some(Asked {
                    id: id(&asked["id"])?,
                    request: id(&asked["request"]),
                    workspace: text(&asked["workspace"]),
                    goal: text(&asked["goal"]),
                    questions: list(&asked["questions"]).iter().map(question).collect(),
                })
            })
            .filter(|asked| !asked.questions.is_empty())
            .collect()
    }
}

/// What a message written while the agent works waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// The agent's next step.
    Step,
    /// Its end.
    End,
}

impl When {
    /// The bus's word for it; empty for a request of its own.
    fn read(word: &str) -> Option<When> {
        match word {
            "" => None,
            "step" => Some(When::Step),
            _ => Some(When::End),
        }
    }
}

/// What the person does with a message that waits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageCall {
    /// It stays while they change it.
    Hold,
    /// They are done, and it goes on with this text, which calls these skills by name.
    Change(String, Vec<String>),
    Remove,
}

/// A request to the agent, as the daemon tells it (`Started`, `Step`, `Ended`, `Finished`), or
/// one that couldn't be sent.
#[derive(Debug, Clone)]
pub enum Request {
    Started {
        id: Id,
        text: String,
        /// Who asked: `bus` (the conversation), `cli`, …
        actor: String,
    },
    Step {
        id: Id,
        step: Value,
    },
    Finished {
        id: Id,
        ok: bool,
        /// Not `ok`, as the person said no to an approval or stopped it: no error.
        declined: bool,
        /// The reply's JSON when `ok`, the error otherwise.
        result: String,
    },
    /// The daemon queued a request asked in a conversation, as `id` (`AskIn`'s answer).
    Asked {
        /// The conversation's name.
        chat: String,
        /// The conversation's key for the exchange.
        key: u64,
        id: Id,
        /// It is a message for the agent that works there, and waits.
        waits: Option<When>,
    },
    /// What the message `key` waits for, now that it was changed; None: it is asked by itself.
    Waits {
        chat: String,
        key: u64,
        waits: Option<When>,
    },
    /// Nothing can be done with the message `key`: the agent has it already.
    Had {
        chat: String,
        key: u64,
    },
    /// The message `key` was taken back.
    Removed {
        chat: String,
        key: u64,
    },
    /// The agent of request `id` has the message, and goes on with it.
    Read {
        message: Id,
        id: Id,
    },
    /// The message won't be sent by itself any more.
    Unsent {
        message: Id,
    },
    /// Asking failed: the daemon isn't running, or refused it.
    NotSent {
        chat: String,
        key: u64,
        error: String,
    },
    /// The daemon ended before it said whether it took the request.
    Lost {
        chat: String,
        key: u64,
    },
    /// This run of the daemon is gone, and its requests with it; None: whichever there was, as the
    /// bus is gone.
    Gone(Option<Run>),
}

/// The workspaces of each monitor, by the monitor's name (its connector, such as `DP-1`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Workspaces {
    pub monitors: BTreeMap<String, MonitorWorkspaces>,
    /// The name of the workspace the person is on: the one the focused monitor shows, or the
    /// special workspace shown over it.
    pub current: String,
    /// The connector of the monitor the person is on.
    pub focused: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MonitorWorkspaces {
    /// The workspace the monitor shows.
    pub active: i64,
    /// The workspaces that exist on it (ordinary ones, with positive IDs), in order.
    pub existing: Vec<i64>,
}

/// The agent as the daemon reports it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Agent {
    /// The daemon is on the bus.
    pub running: bool,
    /// `idle`, `acting` or `waiting`.
    pub state: String,
    /// What it is doing, in words.
    pub goal: String,
    /// The actions waiting for the person's approval, oldest first.
    pub approvals: Vec<Approval>,
    /// How far the requests are that wait for something long, in words: `Installing GIMP: 40%`.
    pub progress: BTreeMap<Id, String>,
    /// Who answers each request, by its number.
    pub answering: BTreeMap<Id, Answering>,
    /// What each request is about and where, by its number: those that run, and those that ended lately.
    pub works: BTreeMap<Id, Worked>,
    /// A request runs, whoever asked it.
    pub working: bool,
    /// The model the agent asks, as its server names it; empty while the server isn't answering.
    pub model: String,
    /// The model server's address.
    pub model_server: String,
    /// The chosen model's full name, `server/model`; empty without a model list.
    pub active_model: String,
    /// The models to choose from.
    pub models: Vec<ModelOption>,
    /// The agents that can answer: skyarch's own first, then the harnesses.
    pub agents: Vec<AgentOption>,
    /// The ID of the agent of chats not given one of their own.
    pub default_agent: String,
}

/// A request, as the daemon's `Chats` tell of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Worked {
    /// The request, in the person's words.
    pub goal: String,
    /// `waiting`, `thinking`, `acting`, `asking`, `done`, `failed`, `declined` or `stopped`.
    pub state: String,
    /// The ID of the agent that answers, once one does.
    pub agent: Option<String>,
    /// The window it works in, and the workspace it works on; None before it did something there.
    pub window: Option<Address>,
    pub works_on: Option<i64>,
    /// The name of the workspace it was asked on.
    pub asked_on: String,
}

impl Worked {
    /// Whether it ended. A state this shell doesn't know may be one that goes on.
    pub fn is_over(&self) -> bool {
        ENDED.contains(&self.state.as_str())
    }
}

impl Agent {
    /// Whether it does something, a request or an action alone (`skyarch act`), which has no chat.
    pub fn is_at_work(&self) -> bool {
        self.working || matches!(self.state.as_str(), "acting" | "waiting")
    }
}

/// What answers in a chat: an agent, its model and effort (None: the agent's default, auto).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choice {
    pub agent: String,
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// Who answers a request: the agent it was given to, whatever its chat's picker says since.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answering {
    /// The agent's ID; empty while it isn't known.
    pub agent: String,
    /// The model chosen for it, by its ID; None: the agent's own default.
    pub model: Option<String>,
    /// The effort it is asked with; None: the model's own.
    pub effort: Option<String>,
    /// The model it does run on, as whoever runs it calls it (`claude-opus-5-5`), once known.
    pub runs_on: Option<String>,
}

/// An action waiting for the person's approval: an entry of the daemon's `Approvals`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approval {
    pub id: Id,
    /// 1 (confirm) or 2 (physical only; voice can't answer it).
    pub tier: u8,
    /// The action in words: `Press Enter`.
    pub action: String,
    /// What it is done to: `kitty`, `push button "Delete" in firefox`.
    pub target: String,
    /// Why it needs approval: `running a command in a terminal`.
    pub why: String,
    /// More to see, such as the terminal's command line; may be empty.
    pub detail: String,
    /// What to know before approving, a line each; the detail has the same words then.
    pub facts: Vec<Fact>,
    /// The whole script that would run, to read; empty where none does.
    pub script: String,
    /// The command that would run in the terminal, whole; empty where it is something else.
    pub command: String,
    /// What "Allow for this request" would allow besides, in words; empty where that isn't offered.
    pub wider: String,
    /// Why it is asked again after an approval that no longer fitted; empty the first time.
    pub again: String,
    /// The request it is for, so its conversation shows that it waits; `None` for a call
    /// outside a request (or a daemon too old to say).
    pub request: Option<Id>,
    /// The workspace of that request's chat, by name; empty when not known.
    pub workspace: String,
    /// What that request is, in the person's words; empty when not known.
    pub goal: String,
    /// It waits only a short while (a display's change that goes back by itself).
    pub timed: bool,
    /// Nothing is behind it: a card of the setup's lesson.
    pub practice: bool,
}

/// Something to know before approving: an entry of an approval's `facts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact {
    /// What it is about: `size`, `access`, …
    pub about: String,
    pub text: String,
    /// It asks for care: it goes far, or can't be taken back.
    pub care: bool,
}

impl Approval {
    /// From the properties of `run`: `Approvals`, or an older daemon's `Approval`, which has one at most.
    fn waiting(run: Run, approvals: &str, approval: &str) -> Vec<Approval> {
        let read = |value: &Value| Approval::read(run, value);
        match serde_json::from_str::<Vec<Value>>(approvals) {
            Ok(list) => list.iter().filter_map(read).collect(),
            Err(_) => serde_json::from_str(approval)
                .ok()
                .as_ref()
                .and_then(read)
                .into_iter()
                .collect(),
        }
    }

    fn read(run: Run, value: &Value) -> Option<Approval> {
        let id = |value: &Value| Some(run.id(u32::try_from(value.as_u64()?).ok()?));
        let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
        let practice = value["practice"].as_bool().unwrap_or(false);
        Some(Approval {
            id: id(&value["id"])?,
            tier: u8::try_from(value["tier"].as_u64()?).ok()?,
            action: text("action"),
            target: text("target"),
            why: text("why"),
            detail: text("detail"),
            facts: value["facts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|fact| {
                    Some(Fact {
                        about: fact["about"].as_str()?.to_owned(),
                        text: fact["text"].as_str()?.to_owned(),
                        care: fact["care"].as_bool().unwrap_or_default(),
                    })
                })
                .collect(),
            script: text("script"),
            command: text("command"),
            wider: text("wider"),
            again: text("again"),
            request: id(&value["request"]),
            workspace: text("workspace"),
            goal: text("goal"),
            timed: value["within_s"].is_u64() && !practice,
            practice,
        })
    }
}

/// Starts both watchers.
pub fn start(updates: Sender<Update>) {
    skyarch_hypr::wait_at_most(HYPRLAND_WITHIN);
    let hyprland = updates.clone();
    thread::Builder::new()
        .name("hyprland".into())
        .spawn(move || watch_hyprland(&hyprland))
        .expect("a thread");
    let usage = updates.clone();
    thread::Builder::new()
        .name("agent usage".into())
        .spawn(move || watch_usage(&usage))
        .expect("a thread");
    let voice = updates.clone();
    thread::Builder::new()
        .name("voice".into())
        .spawn(move || watch_voice(&voice))
        .expect("a thread");
    for waits in [PICTURES, QUESTIONS, CODERS] {
        let updates = updates.clone();
        thread::Builder::new()
            .name(waits.name.into())
            .spawn(move || watch_asked(waits, &updates))
            .expect("a thread");
    }
    let requests = updates.clone();
    thread::Builder::new()
        .name("agent".into())
        .spawn(move || watch_agent(&updates))
        .expect("a thread");
    thread::Builder::new()
        .name("requests".into())
        .spawn(move || watch_requests(&requests))
        .expect("a thread");
}

/// Does what the person sends in their chats, one after the other: two messages arrive in the order they were
/// written.
fn in_order(call: impl FnOnce() + Send + 'static) {
    type Call = Box<dyn FnOnce() + Send>;
    static CALLS: LazyLock<Mutex<mpsc::Sender<Call>>> = LazyLock::new(|| {
        let (calls, queue) = mpsc::channel::<Call>();
        thread::spawn(move || queue.into_iter().for_each(|call| call()));
        Mutex::new(calls)
    });
    let calls = CALLS.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = calls.send(Box::new(call));
}

/// Sends `asked` in the conversation `chat` over the bus: where its agent works, it is a message to that, which
/// may wait, and otherwise a request. Its number comes back as `Request::Asked` (for the exchange `key`), how
/// it goes as the other `Request` updates. `choice` is what the chat chose, `None` to follow the default: it goes
/// with each, so a daemon that restarted follows it, and what is picked meanwhile is for the next. `attached`
/// has the numbers of what goes with it ([`attach`]), `skills` the skills that it calls by name.
#[allow(clippy::too_many_arguments)]
pub fn ask(
    chat: String,
    choice: Option<Choice>,
    key: u64,
    asked: Said,
    attached: Vec<u32>,
    skills: Vec<String>,
    updates: Sender<Update>,
) {
    in_order(move || {
        let sent = Connection::session().and_then(|connection| {
            let (agent, model, effort) = named(choice.as_ref());
            let of = |reply: &Message, number: u32| {
                let run = Run::of(reply, &connection)
                    .ok_or_else(|| zbus::Error::Failure("nobody answered".into()))?;
                Ok::<Id, zbus::Error>(run.id(number))
            };
            let text = match &asked {
                Said::Typed(text) => text.as_str(),
                Said::Spoken(run, utterance) => {
                    let chat = chat.as_str();
                    let heard = (*utterance, chat, agent, model, effort, &attached);
                    let reply = run.call_at(&connection, VOICE, "AskIn", &heard)?;
                    let (number, waits): (u32, String) = reply.body().deserialize()?;
                    return Ok((run.id(number), When::read(&waits)));
                }
            };
            let args = (chat.as_str(), text, agent, model, effort);
            const AT: Option<&str> = Some(MESSAGES_INTERFACE);
            let (to, chat) = (Some(AGENT_NAME), chat.as_str());
            let send = match skills.as_slice() {
                [] => {
                    let args = (chat, text, agent, model, effort, &attached);
                    connection.call_method(to, MESSAGES_PATH, AT, "Send", &args)
                }
                _ => {
                    let args = (chat, text, agent, model, effort, &attached, &skills);
                    connection.call_method(to, MESSAGES_PATH, AT, "SendWith", &args)
                }
            };
            match send {
                Ok(reply) => {
                    let (number, waits): (u32, String) = reply.body().deserialize()?;
                    Ok((of(&reply, number)?, When::read(&waits)))
                }
                // A shell started by hand may only ask, and an older daemon has nothing else.
                Err(e) if only_asks(&e) && attached.is_empty() && skills.is_empty() => {
                    let reply = connection.call_method(
                        Some(AGENT_NAME),
                        AGENT_PATH,
                        Some(AGENT_NAME),
                        "AskIn",
                        &args,
                    )?;
                    Ok((of(&reply, reply.body().deserialize()?)?, None))
                }
                Err(e) => Err(e),
            }
        });
        let request = match sent {
            Ok((id, waits)) => Request::Asked {
                chat,
                key,
                id,
                waits,
            },
            Err(e) if ended_first(&e) => Request::Lost { chat, key },
            Err(e) => {
                let error = error_text(e);
                Request::NotSent { chat, key, error }
            }
        };
        let _ = updates.send_blocking(Update::Request(request));
    });
}

/// A request to ask.
#[derive(Debug, Clone)]
pub enum Said {
    Typed(String),
    /// What this run of the daemon heard, by the number it gave it: another run may give the same to
    /// something else.
    Spoken(Run, u32),
}

/// Calls `method` of `ai.skyarch.Voice1` with `args`, in a thread.
pub fn voice_call<A>(method: &'static str, args: A)
where
    A: zbus::export::serde::Serialize + zbus::zvariant::DynamicType + Send + 'static,
{
    thread::spawn(move || {
        let sent = Connection::session().and_then(|connection| {
            connection.call_method(
                Some(AGENT_NAME),
                VOICE_PATH,
                Some(VOICE_INTERFACE),
                method,
                &args,
            )
        });
        if let Err(e) = sent {
            eprintln!("skyarch-shell: voice, {method}: {}", error_text(e));
        }
    });
}

/// Whether the daemon takes no messages from here, and may take a request.
fn only_asks(e: &zbus::Error) -> bool {
    const NAMES: [&str; 4] = [
        "AccessDenied",
        "UnknownObject",
        "UnknownInterface",
        "UnknownMethod",
    ];
    matches!(e, zbus::Error::MethodError(name, _, _)
        if name.strip_prefix("org.freedesktop.DBus.Error.").is_some_and(|n| NAMES.contains(&n)))
}

/// Does `call` with the message `id`, which is the exchange `key` of `chat`.
pub fn message(chat: String, key: u64, id: Id, call: MessageCall, updates: Sender<Update>) {
    const AT: (&str, &str) = (MESSAGES_PATH, MESSAGES_INTERFACE);
    in_order(move || {
        let done = Connection::session().and_then(|connection| {
            let number = id.number;
            Ok(match &call {
                MessageCall::Hold => {
                    id.run.call_at(&connection, AT, "Hold", &(number,))?;
                    None
                }
                MessageCall::Change(text, skills) => {
                    let text = text.as_str();
                    let reply = match skills.as_slice() {
                        [] => (id.run).call_at(&connection, AT, "Change", &(number, text)),
                        _ => {
                            let args = (number, text, skills);
                            id.run.call_at(&connection, AT, "ChangeWith", &args)
                        }
                    }?;
                    let waits: String = reply.body().deserialize()?;
                    let waits = When::read(&waits);
                    let (chat, key) = (chat.clone(), key);
                    Some(Request::Waits { chat, key, waits })
                }
                MessageCall::Remove => {
                    id.run.call_at(&connection, AT, "Remove", &(number,))?;
                    let (chat, key) = (chat.clone(), key);
                    Some(Request::Removed { chat, key })
                }
            })
        });
        // The agent has it, or its run is gone: `Read` or `Gone` says which.
        let request = done.unwrap_or(Some(Request::Had { chat, key }));
        if let Some(request) = request {
            let _ = updates.send_blocking(Update::Request(request));
        }
    });
}

/// What is attached to a message.
#[derive(Debug, Clone)]
pub enum Source {
    Bytes(Vec<u8>),
    File(PathBuf),
}

/// What the daemon has of it.
#[derive(Debug)]
pub struct Attachment {
    pub number: u32,
    /// What it is, as the daemon says ([`crate::conversation`]).
    pub about: Value,
    /// A small PNG of a picture.
    pub thumb: Vec<u8>,
    /// The text of one that is.
    pub text: Option<String>,
}

/// The largest file read, one byte over what the daemon takes.
const MOST_ATTACHED: u64 = 30_000_001;

/// The bytes of the file at `path`, if it is one: opening a pipe or a device could wait for ever.
fn file_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let why = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::NotFound => "it is no longer there".to_owned(),
        std::io::ErrorKind::PermissionDenied => "you may not read it".to_owned(),
        _ => format!("it can't be read ({e})"),
    };
    let kind = std::fs::symlink_metadata(path).map_err(why)?.file_type();
    if kind.is_dir() {
        return Err("it is a folder".into());
    }
    if kind.is_symlink() {
        return Err("it is a link: attach the file it leads to".into());
    }
    let file = std::fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(why)?;
    if !kind.is_file() || !file.metadata().map_err(why)?.is_file() {
        return Err("it is no ordinary file".into());
    }
    let mut bytes = Vec::new();
    file.take(MOST_ATTACHED)
        .read_to_end(&mut bytes)
        .map_err(why)?;
    Ok(bytes)
}

/// Has the daemon copy `source`, called `name`, to be attached to a message. What comes of it, or why it
/// can't be, comes once.
pub fn attach(name: String, source: Source) -> async_channel::Receiver<Result<Attachment, String>> {
    let (tell, told) = async_channel::bounded(1);
    thread::spawn(move || {
        let attached = attached(&name, source);
        // Nobody waits for it any more: its field is gone.
        if let Err(e) = tell.send_blocking(attached)
            && let Ok(attached) = e.0
        {
            detach(vec![attached.number]);
        }
    });
    told
}

fn attached(name: &str, source: Source) -> Result<Attachment, String> {
    let bytes = match source {
        Source::Bytes(bytes) => bytes,
        Source::File(path) => file_bytes(&path)?,
    };
    let text = std::str::from_utf8(&bytes).ok().map(str::to_owned);
    let (reader, mut writer) = std::io::pipe().map_err(|e| e.to_string())?;
    // It ends as the daemon has read enough of it, or is gone.
    let writes = thread::spawn(move || {
        let _ = writer.write_all(&bytes);
    });
    let file = zbus::zvariant::OwnedFd::from(OwnedFd::from(reader));
    let read = Connection::session().and_then(|connection| {
        let args = (name, file);
        let reply = connection.call_method(
            Some(AGENT_NAME),
            MESSAGES_PATH,
            Some(MESSAGES_INTERFACE),
            "Attach",
            &args,
        );
        // Ours is closed here: else what the daemon doesn't read would be waited for.
        drop(args);
        let (number, about, thumb): (u32, String, Vec<u8>) = reply?.body().deserialize()?;
        Ok(Attachment {
            number,
            about: serde_json::from_str(&about).unwrap_or_default(),
            thumb,
            text,
        })
    });
    let _ = writes.join();
    read.map_err(error_text)
}

/// The person took these out: the daemon deletes them.
pub fn detach(numbers: Vec<u32>) {
    in_order(move || {
        let sent = Connection::session().and_then(|connection| {
            connection.call_method(
                Some(AGENT_NAME),
                MESSAGES_PATH,
                Some(MESSAGES_INTERFACE),
                "Detach",
                &(&numbers,),
            )
        });
        if let Err(e) = sent {
            eprintln!("skyarch-shell: taking an attachment out: {e}");
        }
    });
}

/// Tells the daemon that `chat` is in front, after what was told before; empty: none is. With nobody there
/// it is told again when the daemon comes ([`crate::conversation::Conversation::tell_front`]).
pub fn chat_in_front(chat: String) {
    static TELLER: OnceLock<mpsc::Sender<String>> = OnceLock::new();
    let teller = TELLER.get_or_init(|| {
        let (sender, chats) = mpsc::channel::<String>();
        thread::spawn(move || {
            while let Ok(chat) = chats.recv() {
                // The newest only.
                let chat = chats.try_iter().last().unwrap_or(chat);
                let _ = Connection::session().and_then(|connection| {
                    connection.call_method(
                        Some(AGENT_NAME),
                        VOICE_PATH,
                        Some(VOICE_INTERFACE),
                        "ChatInFront",
                        &(chat,),
                    )
                });
            }
        });
        sender
    });
    let _ = teller.send(chat);
}

/// Sends what voice does now, on each change, and what comes of it; nothing is there while the daemon
/// isn't.
fn watch_voice(updates: &Sender<Update>) {
    loop {
        if let Err(e) = follow_voice(updates) {
            eprintln!("skyarch-shell: watching voice: {e}");
        }
        if updates.is_closed() {
            return;
        }
        // The microphone shuts now that nobody shows it: the sign goes after it, not before.
        thread::sleep(RETRY);
        let _ = updates.send_blocking(Update::Voice(Box::default()));
    }
}

fn follow_voice(updates: &Sender<Update>) -> zbus::Result<()> {
    follow_voice_on(Connection::session, updates, (LIFE_EVERY, LIFE_WITHIN))
}

fn follow_voice_on(
    connect: impl Fn() -> zbus::Result<Connection>,
    updates: &Sender<Update>,
    life: (Duration, Duration),
) -> zbus::Result<()> {
    // Nothing is shown before the main loop runs, or while it hangs.
    if !is_alive(updates, None) {
        return Ok(());
    }
    // As in `follow_agent_on`: what is read comes over a connection that no signals fill, and one
    // thread tells it all, so what is shown of the microphone is the last that was read.
    let (signals, reading) = (connect()?, connect()?);
    let its = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .path(VOICE_PATH)?
        .build();
    let messages = MessageIterator::from(&signals);
    let bus = DBusProxy::new(&signals)?;
    bus.add_match_rule(its)?;
    bus.add_match_rule(owner_changes()?)?;
    let owner = Run::now(&signals).map(|(_, address)| address);
    let mut follower = Follower::new(signals.server_guid(), owner);
    let mut latest = Latest::default();
    let opened = {
        let (opened, open) = mpsc::channel();
        let (updates, both) = (updates.clone(), [signals.clone(), reading.clone()]);
        thread::spawn(move || shut_when_stalled(&open, &updates, both, life));
        opened
    };
    let mut open = false;
    let mut send = |voice: Voice| {
        let now = voice.microphone_open;
        let sent = latest.send(voice, |v| Update::Voice(Box::new(v)), updates);
        // Not again with each word that is heard.
        if now != std::mem::replace(&mut open, now) {
            let _ = opened.send(now);
        }
        sent
    };
    // Read once before the sign is promised: where that fails, nothing would be shown.
    if !send(voice_status(&reading)?) {
        return Ok(());
    }
    shows_sign(&signals, &reading);
    if !send(voice_status(&reading)?) {
        return Ok(());
    }
    for message in messages {
        let message = message?;
        let before = follower.run();
        let heard = follower.hear_at(&message, VOICE_PATH);
        if follower.run() != before {
            // One that has gone shut the microphone; the next has nobody yet who shows it.
            if follower.run().is_some() {
                if !is_alive(updates, None) {
                    return Ok(());
                }
                shows_sign(&signals, &reading);
            }
            if !send(voice_status(&reading)?) {
                return Ok(());
            }
            continue;
        }
        let Some(runs::Heard::Signal(run)) = heard else {
            continue;
        };
        let body = message.body();
        let heard = match message.header().member().map(|m| m.as_str()) {
            Some("PropertiesChanged") => {
                if !send(voice_status(&reading)?) {
                    return Ok(());
                }
                continue;
            }
            // Many times a second: the waves look for it when they are drawn.
            Some("Level") => {
                waves::heard(body.deserialize()?);
                continue;
            }
            Some("Heard") => {
                let (utterance, text) = body.deserialize()?;
                Heard::Said {
                    run,
                    utterance,
                    text,
                }
            }
            Some("Kept") => {
                let (text, why) = body.deserialize()?;
                Heard::Kept { text, why }
            }
            Some("Missed") => {
                let (code, words) = body.deserialize()?;
                Heard::Missed { code, words }
            }
            Some("Progress") => {
                let (job, done, total): (u32, u64, u64) = body.deserialize()?;
                let done = done as f64 / total.max(1) as f64;
                Heard::Progress { job, done }
            }
            Some("Done") => {
                let (_, ok, why): (u32, bool, String) = body.deserialize()?;
                if ok {
                    continue;
                }
                Heard::NotDownloaded { why }
            }
            _ => continue,
        };
        if updates.send_blocking(Update::Heard(heard)).is_err() {
            return Ok(());
        }
    }
    Ok(())
}

/// Whether the main loop takes up what is sent to it, `within` that long, or whenever it does; false too
/// when it is gone.
fn is_alive(updates: &Sender<Update>, within: Option<Duration>) -> bool {
    let (answer, answered) = mpsc::sync_channel(1);
    if updates.send_blocking(Update::Alive(answer)).is_err() {
        return false;
    }
    match within {
        Some(within) => answered.recv_timeout(within).is_ok(),
        None => answered.recv().is_ok(),
    }
}

/// The sign holds for as long as the connections do ([`shows_sign`]), but it is the main loop that shows
/// it: while the microphone is `open`, that is asked for a sign of life `every` so often, and `both`
/// connections are closed when none comes `within` its time, which shuts the microphone.
fn shut_when_stalled(
    open: &mpsc::Receiver<bool>,
    updates: &Sender<Update>,
    both: [Connection; 2],
    (every, within): (Duration, Duration),
) {
    let mut is_open = false;
    loop {
        // While it is shut there is nothing to ask.
        let changed = if is_open {
            open.recv_timeout(every)
        } else {
            open.recv().map_err(Into::into)
        };
        match changed {
            Ok(now) => is_open = now,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        if !is_open || is_alive(updates, Some(within)) {
            continue;
        }
        if let Some(now) = open.try_iter().last() {
            is_open = now;
        }
        if !is_open {
            continue;
        }
        eprintln!("skyarch-shell: the main loop stalled: the microphone is shut");
        let missed = Heard::Missed {
            code: "stalled".into(),
            // As the main loop has it, by what it showed (`Voice::stalled`).
            words: String::new(),
        };
        let _ = updates.send_blocking(Update::Heard(missed));
        for connection in both {
            let _ = connection.close();
        }
        return;
    }
}

/// Tells the daemon that the open microphone is shown here. It holds for as long as the connections,
/// which what is shown comes over, so that the microphone shuts when nothing could be shown any more.
/// Each says so: the daemon tells what is heard to who did, over `signals`, and lets nobody else read
/// it, over `reading`.
fn shows_sign(signals: &Connection, reading: &Connection) {
    let method = "ShowsSign";
    // No answer is waited for here: behind a full queue it would never come.
    let told = Message::method_call(VOICE_PATH, method)
        .and_then(|call| call.destination(AGENT_NAME)?.interface(VOICE_INTERFACE))
        .and_then(|call| call.with_flags(Flags::NoReplyExpected)?.build(&()))
        .and_then(|call| signals.send(&call));
    let to = Some(AGENT_NAME);
    let told =
        told.and_then(|()| reading.call_method(to, VOICE_PATH, Some(VOICE_INTERFACE), method, &()));
    // Not there, or an older one: it opens none then, or shows it as it did.
    if let Err(e) = told {
        let gone = error_text(e);
        eprintln!("skyarch-shell: voice, {method}: {gone}");
    }
}

/// Reads what voice does: nothing if the daemon isn't there, or knows nothing of voice. An error if there
/// was no telling, as then the microphone may be open: the connections go with it, and it shuts.
fn voice_status(connection: &Connection) -> zbus::Result<Voice> {
    let properties = PropertiesProxy::builder(connection)
        .destination(AGENT_NAME)?
        .path(VOICE_PATH)?
        .build()?;
    let mut all = match properties.get_all(InterfaceName::try_from(VOICE_INTERFACE)?) {
        Ok(all) => all,
        // The bus says that nobody has the name, or that who had it ended; or the daemon that it has no
        // such thing.
        Err(
            fdo::Error::ServiceUnknown(_)
            | fdo::Error::NameHasNoOwner(_)
            | fdo::Error::UnknownObject(_)
            | fdo::Error::UnknownInterface(_)
            | fdo::Error::NoReply(_),
        ) => return Ok(Voice::default()),
        Err(e) => return Err(e.into()),
    };
    let open = all.remove("MicrophoneOpen");
    let open = open.and_then(|v| bool::try_from(v).ok()).ok_or_else(|| {
        zbus::Error::Failure("it doesn't say whether the microphone is open".into())
    })?;
    let mut text = |key: &str| {
        all.remove(key)
            .and_then(|v| String::try_from(v).ok())
            .unwrap_or_default()
    };
    let (state, transcript) = (text("State"), text("Transcript"));
    let dictating = text("Dictating");
    let (settings, models, voices) = (text("Settings"), text("Models"), text("Voices"));
    let utterance = all.remove("Utterance");
    let utterance = utterance.and_then(|v| u32::try_from(v).ok());
    let problem = all.remove("HearingProblem");
    let speaking = all.remove("Speaking");
    let speaking = speaking.and_then(|v| bool::try_from(v).ok());
    let unsaid = all.remove("SpeakingProblem");
    let unsaid = unsaid.and_then(|v| <(String, String)>::try_from(v).ok());
    let speaking = speaking.unwrap_or(false);
    let speech = Speech::read(speaking, unsaid.unwrap_or_default(), &settings, &voices);
    Ok(Voice::read(
        state,
        open,
        problem
            .and_then(|v| <(String, String)>::try_from(v).ok())
            .unwrap_or_default(),
        (utterance.unwrap_or_default(), transcript, dictating),
        &settings,
        &models,
        speech,
    ))
}

/// `chat` was closed: what waits in it is never sent.
pub fn forget(chat: String) {
    in_order(move || {
        let sent = Connection::session().and_then(|connection| {
            connection.call_method(
                Some(AGENT_NAME),
                MESSAGES_PATH,
                Some(MESSAGES_INTERFACE),
                "Forget",
                &(chat.as_str(),),
            )
        });
        if let Err(e) = sent {
            eprintln!("skyarch-shell: forgetting the messages of {chat}: {e}");
        }
    });
}

/// Whether a call failed as who was called ended before the answer: the bus says so then.
fn ended_first(e: &zbus::Error) -> bool {
    matches!(e, zbus::Error::MethodError(name, _, _)
        if name.as_str() == "org.freedesktop.DBus.Error.NoReply")
}

/// Why a call to the daemon failed, in its words.
pub fn error_text(e: zbus::Error) -> String {
    match e {
        zbus::Error::MethodError(name, _, _)
            if name.as_str() == "org.freedesktop.DBus.Error.ServiceUnknown" =>
        {
            "the agent isn't running".to_owned()
        }
        zbus::Error::MethodError(_, Some(detail), _) => detail,
        e => e.to_string(),
    }
}

/// A chat's agent, model and effort as the daemon takes them; empty is the default.
fn named(choice: Option<&Choice>) -> (&str, &str, &str) {
    choice.map_or(("", "", ""), |c| {
        (
            c.agent.as_str(),
            c.model.as_deref().unwrap_or_default(),
            c.effort.as_deref().unwrap_or_default(),
        )
    })
}

/// Tells the daemon what answers in `chat` now, in a thread: the harness it no longer picks can
/// stop. Its next request says it again ([`ask`]).
pub fn set_chat_choice(chat: String, choice: Option<Choice>) {
    thread::spawn(move || {
        let sent = Connection::session().and_then(|connection| {
            let (agent, model, effort) = named(choice.as_ref());
            connection.call_method(
                Some(AGENT_NAME),
                AGENTS_PATH,
                Some(AGENTS_INTERFACE),
                "SetChatChoice",
                &(chat.as_str(), agent, model, effort),
            )
        });
        if let Err(e) = sent {
            eprintln!("skyarch-shell: choosing what answers in {chat}: {e}");
        }
    });
}

/// Calls `method` of `ai.skyarch.Agents1` with `args`, in a thread; `done` gets the outcome on
/// the main loop.
pub fn agents_call<A, R>(
    method: &'static str,
    args: A,
    done: impl FnOnce(Result<R, String>) + 'static,
) where
    A: zbus::export::serde::Serialize + zbus::zvariant::DynamicType + Send + 'static,
    R: zbus::export::serde::de::DeserializeOwned + zbus::zvariant::Type + Send + 'static,
{
    let (sender, receiver) = async_channel::bounded(1);
    thread::spawn(move || {
        let answer = Connection::session()
            .and_then(|connection| {
                connection
                    .call_method(
                        Some(AGENT_NAME),
                        AGENTS_PATH,
                        Some(AGENTS_INTERFACE),
                        method,
                        &args,
                    )?
                    .body()
                    .deserialize::<R>()
            })
            .map_err(error_text);
        let _ = sender.send_blocking(answer);
    });
    gtk::glib::spawn_future_local(async move {
        if let Ok(answer) = receiver.recv().await {
            done(answer);
        }
    });
}

/// What the models take of the computer, about once a second in a thread that asks for it, for as long as the
/// receiver isn't closed. It ends when the daemon doesn't answer.
pub fn follow_load() -> async_channel::Receiver<Load> {
    let (sender, load) = async_channel::bounded(1);
    let follow = move || -> zbus::Result<()> {
        let connection = Connection::session()?;
        let mut wait = LOAD_AT_FIRST;
        while !sender.is_closed() {
            let told = connection.call_method(
                Some(AGENT_NAME),
                LOAD_PATH,
                Some(LOAD_INTERFACE),
                "Look",
                &(),
            )?;
            let told: String = told.body().deserialize()?;
            let now =
                Load::parse(&told).ok_or_else(|| zbus::Error::Failure("not understood".into()))?;
            if sender.send_blocking(now).is_err() {
                break;
            }
            thread::sleep(std::mem::replace(&mut wait, LOAD_EVERY));
        }
        Ok(())
    };
    thread::spawn(move || {
        if let Err(e) = follow() {
            eprintln!("skyarch-shell: what the models take: {e}");
        }
    });
    load
}

/// Lets go of the model that a part of voice has loaded, in a thread.
pub fn free_model(part: String) {
    thread::spawn(move || {
        let sent = Connection::session().and_then(|connection| {
            connection.call_method(
                Some(AGENT_NAME),
                LOAD_PATH,
                Some(LOAD_INTERFACE),
                "Free",
                &(part.as_str(),),
            )
        });
        if let Err(e) = sent {
            eprintln!("skyarch-shell: freeing the model of {part}: {e}");
        }
    });
}

/// Sends the agents' usage now and on each change. When the daemon goes, what it last said stays:
/// one that starts tells it again.
fn watch_usage(updates: &Sender<Update>) {
    loop {
        if let Err(e) = follow_usage(updates) {
            eprintln!("skyarch-shell: watching the agents' usage: {e}");
        }
        if updates.is_closed() {
            return;
        }
        thread::sleep(RETRY);
    }
}

fn follow_usage(updates: &Sender<Update>) -> zbus::Result<()> {
    // As for the agent's status: what is read comes over a connection without signals.
    let (signals, reading) = (Connection::session()?, Connection::session()?);
    let usage = |connection| {
        PropertiesProxy::builder(connection)
            .destination(AGENT_NAME)?
            .path(USAGE_PATH)?
            .build()
    };
    let changes = usage(&signals)?.receive_properties_changed()?;
    let properties = usage(&reading)?;
    let interface = InterfaceName::try_from(USAGE_INTERFACE)?;
    let mut latest = Latest::default();
    // None while the daemon isn't there, or is too old to say.
    let read = || -> Option<Usage> {
        let all = properties.get_all(interface.clone()).ok()?;
        let text = |key: &str| {
            all.get(key)
                .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
                .unwrap_or_default()
        };
        Some(Usage::parse(&text("Limits"), &text("Spend")))
    };
    let mut send = |usage: Option<Usage>| match usage {
        Some(usage) => latest.send(usage, |u| Update::Usage(Box::new(u)), updates),
        None => true,
    };
    if !send(read()) {
        return Ok(());
    }
    for _ in changes {
        if !send(read()) {
            return Ok(());
        }
    }
    Ok(())
}

/// What the person says to an approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    No,
    Yes,
    /// Yes, and for the rest of the request what the card offers besides ([`Approval::wider`]).
    Wider,
}

/// Tells the daemon that the person pressed the key to `approve`, or to deny, `pressed` milliseconds after the
/// machine started. The running shell hears of it.
pub fn press(approve: bool, pressed: u64) -> zbus::Result<()> {
    let bus = Connection::session()?;
    let pressed = (approve, pressed);
    bus.call_method(
        Some(AGENT_NAME),
        AGENT_PATH,
        Some(AGENT_NAME),
        "Press",
        &pressed,
    )?;
    Ok(())
}

/// Whether the shell that runs has the action `name`.
pub fn shell_has(name: &str) -> bool {
    let has = Connection::session().and_then(|bus| {
        let said = bus.call_method(
            Some(crate::APP_ID),
            crate::APP_PATH,
            Some("org.gtk.Actions"),
            "List",
            &(),
        )?;
        said.body().deserialize::<Vec<String>>()
    });
    has.is_ok_and(|has| has.iter().any(|has| has == name))
}

/// Whether the daemon doesn't know what it was asked for, as one from before an update.
pub fn is_unknown(e: &zbus::Error) -> bool {
    matches!(e, zbus::Error::MethodError(name, _, _)
        if name.as_str() == "org.freedesktop.DBus.Error.UnknownMethod")
}

/// The person pressed the key to `approve`, or to deny, as told by the key itself. That counts only where the daemon can't
/// say it: any program can activate this.
pub fn pressed_with_old_daemon(approve: bool, pressed: u64, updates: Sender<Update>) {
    thread::spawn(move || {
        let knows = Connection::session().and_then(|bus| {
            let said = bus.call_method(
                Some(AGENT_NAME),
                AGENT_PATH,
                Some("org.freedesktop.DBus.Introspectable"),
                "Introspect",
                &(),
            )?;
            said.body().deserialize::<String>()
        });
        if knows.is_ok_and(|methods| !methods.contains("\"Press\"")) {
            let at = Duration::from_millis(pressed);
            let _ = updates.send_blocking(Update::Pressed { approve, at });
        }
    });
}

/// Answers approval `id`, in a thread. `via` is how the person answered: `pointer` or `key`.
/// `updates` is told when the daemon doesn't take it.
pub fn decide(id: Id, answer: Answer, via: &'static str, updates: Option<Sender<Update>>) {
    thread::spawn(move || {
        let sent = Connection::session().and_then(|connection| match answer {
            Answer::Wider => id.run.call(&connection, "AllowForRequest", &(id.number,)),
            Answer::Yes | Answer::No => {
                let answer = (id.number, answer == Answer::Yes, via);
                id.run.call(&connection, "Decide", &answer)
            }
        });
        if let Err(e) = sent {
            eprintln!("skyarch-shell: answering approval {}: {e}", id.number);
            if let Some(updates) = updates {
                let error = match e {
                    zbus::Error::MethodError(_, Some(detail), _) => detail,
                    e => e.to_string(),
                };
                let _ = updates.send_blocking(Update::NotDecided { id, error });
            }
        }
    });
}

/// Gives the application what the person chose, in a thread: `everything`, an `area` or a `point`
/// of the layout, or `nothing`. `updates` is told when the daemon doesn't take it.
pub fn give_picture(id: Id, given: &'static str, area: [i32; 4], updates: Sender<Update>) {
    thread::spawn(move || {
        let [x, y, width, height] = area;
        let sent = Connection::session().and_then(|connection| {
            let answer = (id.number, given, x, y, width, height);
            let pictures = (PICTURES_PATH, PICTURES_INTERFACE);
            id.run.call_at(&connection, pictures, "Answer", &answer)
        });
        if let Err(e) = sent {
            eprintln!("skyarch-shell: answering for picture {}: {e}", id.number);
            let error = match e {
                zbus::Error::MethodError(_, Some(detail), _) => detail,
                e => e.to_string(),
            };
            let _ = updates.send_blocking(Update::NotGiven { id, error });
        }
    });
}

/// Sends the person's `answers` to the questions `id`, or without any that they closed them, in a
/// thread. `updates` is told when the daemon doesn't take it.
pub fn answer_questions(id: Id, answers: Option<Value>, updates: Sender<Update>) {
    thread::spawn(move || {
        let object = (QUESTIONS_PATH, QUESTIONS_INTERFACE);
        let sent = Connection::session().and_then(|connection| match answers {
            Some(answers) => {
                let given = (id.number, answers.to_string());
                id.run.call_at(&connection, object, "Answer", &given)
            }
            None => id.run.call_at(&connection, object, "Close", &(id.number,)),
        });
        if let Err(e) = sent {
            eprintln!("skyarch-shell: answering questions {}: {e}", id.number);
            let error = match e {
                zbus::Error::MethodError(_, Some(detail), _) => detail,
                e => e.to_string(),
            };
            let _ = updates.send_blocking(Update::NotAnswered { id, error });
        }
    });
}

/// Has the pane of the developer agent `pid` show in its window, in a thread: the window itself has been brought.
pub fn show_coder(pid: u32) {
    thread::spawn(move || {
        let shown = Connection::session().and_then(|connection| {
            let to = (Some(AGENT_NAME), CODERS_PATH, Some(CODERS_INTERFACE));
            connection.call_method(to.0, to.1, to.2, "Show", &(pid,))
        });
        if let Err(e) = shown {
            eprintln!("skyarch-shell: bringing a developer agent's tab: {e}");
        }
    });
}

/// Sends what `waits` for the person, now and on each change. A daemon that goes takes that with it:
/// nothing waits then.
fn watch_asked(waits: Waits, updates: &Sender<Update>) {
    loop {
        if let Err(e) = follow_asked_on(waits, Connection::session, updates) {
            eprintln!("skyarch-shell: watching the {} for you: {e}", waits.name);
        }
        if updates.is_closed() {
            return;
        }
        let _ = updates.send_blocking((waits.none)());
        thread::sleep(RETRY);
    }
}

fn follow_asked_on(
    waits: Waits,
    connect: impl Fn() -> zbus::Result<Connection>,
    updates: &Sender<Update>,
) -> zbus::Result<()> {
    // As for the agent's status: what is read comes over a connection without signals.
    let (signals, reading) = (connect()?, connect()?);
    let (bell, changed) = mpsc::sync_channel(1);
    let owners = DBusProxy::new(&signals)?;
    let owners = owners.receive_name_owner_changed_with_args(&[(0, AGENT_NAME)])?;
    ring_on(&format!("{}-owner", waits.name), owners, &bell)?;
    let properties = PropertiesProxy::builder(&signals)
        .destination(AGENT_NAME)?
        .path(waits.path)?
        .build()?;
    let changes = properties.receive_properties_changed()?;
    ring_on(&format!("{}-asked", waits.name), changes, &bell)?;
    drop(bell);
    let bus = DBusProxy::new(&reading)?;
    loop {
        let asked = asked_now(waits, &reading);
        if asked.is_none() {
            // The daemon isn't there or is too old to ask, or the bus itself is gone.
            bus.name_has_owner(AGENT_NAME.try_into()?)?;
        }
        let asked = asked.unwrap_or_else(waits.none);
        if updates.send_blocking(asked).is_err() || changed.recv().is_err() {
            return Ok(());
        }
    }
}

/// What `waits`, as the daemon there is now says; `None` if there is none.
fn asked_now(waits: Waits, connection: &Connection) -> Option<Update> {
    let (run, address) = Run::now(connection)?;
    let properties = PropertiesProxy::builder(connection)
        .destination(address)
        .ok()?
        .path(waits.path)
        .ok()?
        .build()
        .ok()?;
    let interface = InterfaceName::try_from(waits.interface).ok()?;
    let asked = String::try_from(properties.get(interface, waits.property).ok()?).ok()?;
    Some((waits.read)(run, &asked))
}

/// Stops request `id`, in a thread; `Request::Finished` tells once it has ended.
pub fn stop(id: Id) {
    thread::spawn(move || {
        let sent = Connection::session()
            .and_then(|connection| id.run.call(&connection, "Stop", &(id.number,)));
        if let Err(e) = sent {
            eprintln!("skyarch-shell: stopping request {}: {e}", id.number);
        }
    });
}

/// Sends the daemon's request signals as they come, and when a run of it is gone.
fn watch_requests(updates: &Sender<Update>) {
    loop {
        let followed = Connection::session().and_then(|bus| follow_requests(&bus, updates));
        if let Err(e) = followed {
            eprintln!("skyarch-shell: watching the agent's requests: {e}");
        }
        if updates.is_closed() {
            return;
        }
        let _ = updates.send_blocking(Update::Request(Request::Gone(None)));
        thread::sleep(RETRY);
    }
}

fn follow_requests(connection: &Connection, updates: &Sender<Update>) -> zbus::Result<()> {
    let signals = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .interface(AGENT_NAME)?
        .path(AGENT_PATH)?
        .build();
    let messages = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .interface(MESSAGES_INTERFACE)?
        .path(MESSAGES_PATH)?
        .build();
    let owners = owner_changes()?;
    // Listening before asking who is there, so that no change falls between the two.
    let heard = MessageIterator::from(connection);
    let bus = DBusProxy::new(connection)?;
    bus.add_match_rule(signals)?;
    bus.add_match_rule(messages)?;
    bus.add_match_rule(owners)?;
    let owner = Run::now(connection).map(|(_, address)| address);
    let mut follower = Follower::new(connection.server_guid(), owner);
    // The requests the person ended, by declining or stopping: `Ended` says so just before
    // `Finished`.
    let mut declined = HashSet::new();
    for message in heard {
        let message = message?;
        let heard = follower.hear(&message);
        if let Some(runs::Heard::Signal(_)) = heard
            && message.header().member().is_some_and(|m| m == "Pressed")
        {
            let (approve, at): (bool, u64) = message.body().deserialize()?;
            let at = Duration::from_millis(at);
            if updates
                .send_blocking(Update::Pressed { approve, at })
                .is_err()
            {
                return Ok(());
            }
        }
        let points = match heard {
            Some(runs::Heard::Signal(run)) => pointed(run, &message)?,
            _ => None,
        };
        if let Some(place) = points
            && updates.send_blocking(Update::Pointed(place)).is_err()
        {
            return Ok(());
        }
        let request = match heard {
            Some(runs::Heard::Gone(run)) => Some(Request::Gone(Some(run))),
            Some(runs::Heard::Signal(run)) => told(run, &message, &mut declined)?,
            None => None,
        };
        if let Some(request) = request
            && updates.send_blocking(Update::Request(request)).is_err()
        {
            return Ok(());
        }
    }
    Ok(())
}

/// The daemon's coming and going, as the bus tells it.
fn owner_changes() -> zbus::Result<MatchRule<'static>> {
    Ok(MatchRule::builder()
        .msg_type(MessageType::Signal)
        .sender("org.freedesktop.DBus")?
        .member("NameOwnerChanged")?
        .arg(0, AGENT_NAME)?
        .build())
}

/// Where a request of `run` acts, if `message` tells that.
fn pointed(run: Run, message: &Message) -> zbus::Result<Option<Place>> {
    if message.header().member().is_none_or(|m| m != "Pointed") {
        return Ok(None);
    }
    let (id, place): (u32, String) = message.body().deserialize()?;
    let place = serde_json::from_str(&place).ok();
    Ok(Some(place.map(|place| Box::new((run.id(id), place)))))
}

/// What a signal of `run` tells of a request; `declined` has those that the person ended.
fn told(run: Run, message: &Message, declined: &mut HashSet<Id>) -> zbus::Result<Option<Request>> {
    let header = message.header();
    let body = message.body();
    Ok(Some(match header.member().map(|m| m.as_str()) {
        Some("Started") => {
            let (id, text, actor): (u32, String, String) = body.deserialize()?;
            let id = run.id(id);
            Request::Started { id, text, actor }
        }
        Some("Step") => {
            let (id, step): (u32, String) = body.deserialize()?;
            let step = serde_json::from_str(&step).unwrap_or(Value::String(step));
            let id = run.id(id);
            Request::Step { id, step }
        }
        Some("Ended") => {
            let (id, state): (u32, String) = body.deserialize()?;
            if state == "declined" || state == "stopped" {
                declined.insert(run.id(id));
            }
            return Ok(None);
        }
        Some("Finished") => {
            let (id, ok, result): (u32, bool, String) = body.deserialize()?;
            let id = run.id(id);
            Request::Finished {
                id,
                ok,
                declined: declined.remove(&id),
                result,
            }
        }
        // Of `ai.skyarch.Messages1`.
        Some("Told") => {
            let (message, news, id): (u32, String, u32) = body.deserialize()?;
            let message = run.id(message);
            match news.as_str() {
                "read" => Request::Read {
                    message,
                    id: run.id(id),
                },
                _ => Request::Unsent { message },
            }
        }
        _ => return Ok(None),
    }))
}

/// Sends the workspaces and the windows now, and again after each event that may change them;
/// reconnects if Hyprland's socket closes. Returns when the shell has gone.
fn watch_hyprland(updates: &Sender<Update>) {
    loop {
        if let Ok(hyprland) = Instance::find()
            && let Ok(events) = EventStream::connect(&hyprland)
        {
            let mut spaces = Latest::default();
            let mut windows = Latest::default();
            let mut send_spaces = |hyprland: &Instance| match workspaces(hyprland) {
                Some(now) => spaces.send(now, Update::Workspaces, updates),
                None => true,
            };
            let mut send_windows = |hyprland: &Instance| match hyprland.windows() {
                Ok(now) => windows.send(now, Update::Windows, updates),
                Err(_) => true,
            };
            let mut keys = Latest::default();
            let mut send_keys = |hyprland: &Instance| match shortcuts::read(hyprland) {
                Some(now) => keys.send(now, Update::Shortcuts, updates),
                None => true,
            };
            if !send_spaces(&hyprland) || !send_windows(&hyprland) || !send_keys(&hyprland) {
                return;
            }
            for event in events {
                let Ok(event) = event else { break };
                // Before what follows from it: the card is gone before it would show other chats.
                if let Some(elsewhere) = Elsewhere::of(&event)
                    && updates.send_blocking(Update::Elsewhere(elsewhere)).is_err()
                {
                    return;
                }
                if matches!(&event, Event::Other { name, data } if name == "custom" && data == "skyarch-tap")
                    && updates.send_blocking(Update::Tapped).is_err()
                {
                    return;
                }
                if let Some(name) = shortcuts::practised(&event)
                    && updates
                        .send_blocking(Update::Practised(name.to_owned()))
                        .is_err()
                {
                    return;
                }
                if let Some(ask) = Ask::of(&event)
                    && updates.send_blocking(Update::Screenshot(ask)).is_err()
                {
                    return;
                }
                if let Some(id) = shortcuts::opens(&event)
                    && updates.send_blocking(Update::Open(id.to_owned())).is_err()
                {
                    return;
                }
                if shortcuts::changed(&event) && !send_keys(&hyprland) {
                    return;
                }
                if event == Event::ConfigReloaded
                    && updates.send_blocking(Update::Configured).is_err()
                {
                    return;
                }
                if let Some(told) = closing::Told::of(&event)
                    && updates.send_blocking(Update::Closing(told)).is_err()
                {
                    return;
                }
                if login::is_told(&event) && updates.send_blocking(Update::Chosen).is_err() {
                    return;
                }
                if let Some(ask) = power::Ask::of(&event)
                    && updates.send_blocking(Update::Power(ask)).is_err()
                {
                    return;
                }
                let (spaces_change, windows_change) = match event {
                    Event::WorkspaceFocused { .. }
                    | Event::WorkspaceCreated { .. }
                    | Event::WorkspaceDestroyed { .. }
                    | Event::MonitorFocused { .. }
                    | Event::MonitorAdded { .. }
                    | Event::MonitorRemoved { .. } => (true, false),
                    Event::WindowOpened { .. }
                    | Event::WindowClosed { .. }
                    | Event::WindowFocused { .. }
                    | Event::WindowTitle { .. }
                    | Event::WindowFloating { .. }
                    | Event::Fullscreen { .. }
                    | Event::WindowMoved { .. } => (false, true),
                    Event::ConfigReloaded => (true, true),
                    Event::Urgent { address } => {
                        if updates.send_blocking(Update::Urgent(address)).is_err() {
                            return;
                        }
                        (false, false)
                    }
                    // The agent's pointer takes no room.
                    Event::Other { data, .. } if data == AGENT_POINTER => (false, false),
                    Event::Other { name, .. } if name == "openlayer" || name == "closelayer" => {
                        if updates.send_blocking(Update::Room).is_err() {
                            return;
                        }
                        (false, false)
                    }
                    // A special workspace shown or hidden (`activespecialv2`).
                    Event::Other { name, .. } if name.starts_with("activespecial") => (true, false),
                    _ => (false, false),
                };
                if (spaces_change && !send_spaces(&hyprland))
                    || (windows_change && !send_windows(&hyprland))
                {
                    return;
                }
            }
        }
        if updates.is_closed() {
            return;
        }
        thread::sleep(RETRY);
    }
}

/// The last value sent of one kind, so an unchanged one isn't sent again.
#[derive(Debug, Default)]
struct Latest<T>(Option<T>);

impl<T: Clone + PartialEq> Latest<T> {
    /// Sends `now` unless it was the last sent; false when the shell has gone.
    fn send(&mut self, now: T, wrap: fn(T) -> Update, updates: &Sender<Update>) -> bool {
        if self.0.as_ref() == Some(&now) {
            return true;
        }
        self.0 = Some(now.clone());
        updates.send_blocking(wrap(now)).is_ok()
    }
}

fn workspaces(hyprland: &Instance) -> Option<Workspaces> {
    let shown = hyprland.monitors().ok()?;
    let all = hyprland.workspaces().ok()?;
    let monitors = shown
        .iter()
        .cloned()
        .map(|monitor| {
            let mut existing: Vec<i64> = all
                .iter()
                .filter(|w| w.monitor == monitor.name && w.id > 0)
                .map(|w| w.id)
                .collect();
            existing.sort_unstable();
            let spaces = MonitorWorkspaces {
                active: monitor.active_workspace.id,
                existing,
            };
            (monitor.name, spaces)
        })
        .collect();
    let focused = shown
        .iter()
        .find(|m| m.focused)
        .or(shown.first())
        .map(|m| m.name.clone())
        .unwrap_or_default();
    Some(Workspaces {
        monitors,
        current: current_workspace(&shown)?,
        focused,
    })
}

/// The name of the workspace the person is on, from Hyprland's monitors.
fn current_workspace(monitors: &[skyarch_hypr::Monitor]) -> Option<String> {
    let monitor = monitors.iter().find(|m| m.focused).or(monitors.first())?;
    Some(if monitor.special_workspace.name.is_empty() {
        monitor.active_workspace.name.clone()
    } else {
        monitor.special_workspace.name.clone()
    })
}

/// The workspace the person is on now, asked of Hyprland.
pub fn workspace_now() -> Option<String> {
    current_workspace(&Instance::find().ok()?.monitors().ok()?)
}

/// Sends the agent's status now and on each change, and "off" while the daemon isn't on the bus.
fn watch_agent(updates: &Sender<Update>) {
    loop {
        if let Err(e) = follow_agent(updates) {
            eprintln!("skyarch-shell: watching the agent: {e}");
        }
        if updates.is_closed() {
            return;
        }
        let _ = updates.send_blocking(Update::Agent(Box::default()));
        thread::sleep(RETRY);
    }
}

fn follow_agent(updates: &Sender<Update>) -> zbus::Result<()> {
    follow_agent_on(Connection::session, updates)
}

fn follow_agent_on(
    connect: impl Fn() -> zbus::Result<Connection>,
    updates: &Sender<Update>,
) -> zbus::Result<()> {
    // A connection whose signals wait in a full queue brings no answers either, so what is read
    // comes over another, and only one thread reads: the last status sent is the last one read.
    let (signals, reading) = (connect()?, connect()?);
    let (bell, changed) = mpsc::sync_channel(1);
    let owners = DBusProxy::new(&signals)?;
    let owners = owners.receive_name_owner_changed_with_args(&[(0, AGENT_NAME)])?;
    ring_on("agent-owner", owners, &bell)?;
    for (name, path) in [("agent-changes", AGENT_PATH), ("agents", AGENTS_PATH)] {
        let properties = PropertiesProxy::builder(&signals)
            .destination(AGENT_NAME)?
            .path(path)?
            .build()?;
        ring_on(name, properties.receive_properties_changed()?, &bell)?;
    }
    drop(bell);
    let bus = DBusProxy::new(&reading)?;
    loop {
        let now = agent_status(&reading);
        if now.is_none() {
            // The daemon isn't there, or the bus itself is gone.
            bus.name_has_owner(AGENT_NAME.try_into()?)?;
        }
        let now = Update::Agent(Box::new(now.unwrap_or_default()));
        // Changes meanwhile rang once, however many they were.
        if updates.send_blocking(now).is_err() || changed.recv().is_err() {
            return Ok(());
        }
    }
}

/// Rings `bell` at each of `signals`, in a thread of its own that does nothing else, so that none of
/// them is ever kept waiting. It ends with the connection they come over, or with who listens.
fn ring_on<T>(
    name: &str,
    signals: impl Iterator<Item = T> + Send + 'static,
    bell: &SyncSender<()>,
) -> zbus::Result<()> {
    let bell = bell.clone();
    thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            for _ in signals {
                // Full: it rings already.
                if let Err(TrySendError::Disconnected(())) = bell.try_send(()) {
                    return;
                }
            }
        })
        .map(drop)
        .map_err(|e| zbus::Error::Failure(e.to_string()))
}

/// What `of` tells of each request in the `Chats` of `run`.
fn by_request<T>(run: Run, chats: &str, of: impl Fn(&Value) -> Option<T>) -> BTreeMap<Id, T> {
    let chats: Vec<Value> = serde_json::from_str(chats).unwrap_or_default();
    chats
        .iter()
        .filter_map(|chat| {
            let request = u32::try_from(chat["request"].as_u64()?).ok()?;
            Some((run.id(request), of(chat)?))
        })
        .collect()
}

/// How far each request is that says so.
fn progress(run: Run, chats: &str) -> BTreeMap<Id, String> {
    by_request(run, chats, |chat| {
        Some(chat["progress"].as_str()?.to_owned())
    })
}

/// Who answers each request.
fn answering(run: Run, chats: &str) -> BTreeMap<Id, Answering> {
    let text = |v: &Value| v.as_str().map(str::to_owned);
    by_request(run, chats, |chat| {
        Some(Answering {
            agent: text(&chat["agent"])?,
            model: text(&chat["model"]),
            effort: text(&chat["effort"]),
            runs_on: text(&chat["runs_on"]),
        })
    })
}

/// What each request is about, and where.
fn works(run: Run, chats: &str) -> BTreeMap<Id, Worked> {
    let text = |v: &Value| v.as_str().map(str::to_owned);
    by_request(run, chats, |chat| {
        Some(Worked {
            goal: text(&chat["goal"])?,
            state: text(&chat["state"])?,
            agent: text(&chat["agent"]),
            window: chat["window"].as_str().and_then(|at| at.parse().ok()),
            works_on: chat["works_on"].as_i64(),
            asked_on: text(&chat["workspace"]).unwrap_or_default(),
        })
    })
}

/// Whether a request runs. A state this shell doesn't know may be one that does.
fn working(chats: &str) -> bool {
    let chats: Vec<Value> = serde_json::from_str(chats).unwrap_or_default();
    chats
        .iter()
        .any(|chat| !ENDED.contains(&chat["state"].as_str().unwrap_or_default()))
}

/// Reads the daemon's properties; `None` if it isn't there.
fn agent_status(connection: &Connection) -> Option<Agent> {
    // Asked of this run, or the numbers might be another's.
    let (run, address) = Run::now(connection)?;
    let properties = PropertiesProxy::builder(connection)
        .destination(address)
        .ok()?
        .path(AGENT_PATH)
        .ok()?
        .build()
        .ok()?;
    let interface = InterfaceName::try_from(AGENT_NAME).ok()?;
    let all = properties.get_all(interface).ok()?;
    let text = |key: &str| {
        all.get(key)
            .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
            .unwrap_or_default()
    };
    let (agents, default_agent) = agents_now(connection);
    Some(Agent {
        running: true,
        state: text("State"),
        goal: text("Goal"),
        approvals: Approval::waiting(run, &text("Approvals"), &text("Approval")),
        progress: progress(run, &text("Chats")),
        answering: answering(run, &text("Chats")),
        works: works(run, &text("Chats")),
        working: working(&text("Chats")),
        model: text("Model"),
        model_server: text("ModelServer"),
        active_model: text("ActiveModel"),
        models: all
            .get("Models")
            .and_then(|v| Vec::<(String, String, bool, bool)>::try_from(v.try_clone().ok()?).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|(name, server, remote, vision)| ModelOption {
                name,
                server,
                remote,
                vision,
            })
            .collect(),
        agents,
        default_agent,
    })
}

/// The daemon's agents and the default one, from `ai.skyarch.Agents1`.
fn agents_now(connection: &Connection) -> (Vec<AgentOption>, String) {
    let read = || -> Option<(Vec<AgentOption>, String)> {
        let properties = PropertiesProxy::builder(connection)
            .destination(AGENT_NAME)
            .ok()?
            .path(AGENTS_PATH)
            .ok()?
            .build()
            .ok()?;
        let interface = InterfaceName::try_from(AGENTS_INTERFACE).ok()?;
        let all = properties.get_all(interface).ok()?;
        let text = |key: &str| {
            all.get(key)
                .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
                .unwrap_or_default()
        };
        let listed: Value = serde_json::from_str(&text("Agents")).ok()?;
        let agents = listed
            .as_array()?
            .iter()
            .filter_map(AgentOption::parse)
            .collect();
        Some((agents, text("DefaultAgent")))
    };
    let (agents, default) = read().unwrap_or_default();
    let default = Some(default)
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| SKYARCH.to_owned());
    (agents, default)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use serde_json::json;
    use zbus::blocking::connection::Builder;
    use zbus::zvariant::Value as Variant;

    use super::*;
    use crate::runs::{later, nth};

    #[test]
    fn only_an_ordinary_file_is_read() {
        let dir = std::env::temp_dir().join(format!("skyarch-attach-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (file, link) = (dir.join("a.txt"), dir.join("link"));
        std::fs::write(&file, "one").unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert_eq!(file_bytes(&file).unwrap(), b"one");
        assert!(file_bytes(&link).unwrap_err().contains("a link"));
        assert_eq!(file_bytes(&dir).unwrap_err(), "it is a folder");
        assert!(file_bytes(&dir.join("none")).is_err());
        assert!(
            file_bytes(Path::new("/dev/zero"))
                .unwrap_err()
                .contains("ordinary")
        );
        // One that nobody writes to would be waited for.
        let pipe = dir.join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        if made.is_ok_and(|made| made.success()) {
            assert!(file_bytes(&pipe).unwrap_err().contains("ordinary"));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_agent_turned_off_is_installed_but_cant_answer() {
        let listed = |off: Value| {
            AgentOption::parse(&json!({
                "id": "pi", "name": "Pi", "installed": true, "off": off, "error": "why",
            }))
            .unwrap()
        };
        let off = listed(json!(true));
        assert!(off.off && off.installed && !off.usable());
        assert_eq!(off.error.as_deref(), Some("why"));
        // A daemon that says nothing of it has it on.
        assert!(listed(Value::Null).usable());
    }

    #[test]
    fn who_wants_a_picture_is_read_from_the_property() {
        let asked = r#"[{"id":7,"kind":"picture","app":"Firefox"},{"id":8,"kind":"colour","app":""},
            {"id":9,"kind":"something newer","app":"x"}]"#;
        let wanted = Wanted::list(nth(0).run, asked);
        assert_eq!(wanted.len(), 2);
        assert_eq!((wanted[0].id, wanted[0].colour), (nth(7), false));
        assert_eq!(wanted[0].app, "Firefox");
        assert!(wanted[1].colour && wanted[1].app.is_empty());
        assert!(Wanted::list(nth(0).run, "").is_empty());
    }

    #[test]
    fn questions_are_read_from_the_property() {
        let asked = r#"[{"id":7,"request":4,"chat":"a","workspace":"2","goal":"make a poster","questions":[
            {"question":"Which size?","heading":"Size","choices":[{"label":"A4","about":"small"}],
             "several":true,"text":false}]},
            {"id":8,"request":5,"questions":[]}]"#;
        let asked = Asked::list(nth(0).run, asked);
        assert_eq!(asked.len(), 1, "one without a question is nothing to show");
        assert_eq!((asked[0].id, asked[0].request), (nth(7), Some(nth(4))));
        assert_eq!(asked[0].workspace, "2");
        let question = &asked[0].questions[0];
        assert_eq!(
            (&*question.heading, &*question.choices[0].about),
            ("Size", "small")
        );
        assert!(question.several && !question.text);
        assert!(Asked::list(nth(0).run, "").is_empty());
    }

    #[test]
    fn approvals_read_from_the_properties() {
        let list = r#"[
            {"action":"Press Enter","detail":"$ echo hi","id":3,"target":"kitty","tier":2,
             "why":"running a command in a terminal","request":12,"chat":"1-1","workspace":"2",
             "goal":"say hi","within_s":null},
            {"action":"Keep Scale at 2","id":4,"target":"Scale","tier":1,"why":"","detail":"",
             "request":null,"chat":null,"workspace":null,"goal":null,"within_s":15}]"#;
        let waiting = Approval::waiting(nth(0).run, list, "");
        assert_eq!((waiting[0].id, waiting[0].tier), (nth(3), 2));
        assert_eq!(waiting[0].action, "Press Enter");
        assert_eq!(waiting[0].detail, "$ echo hi");
        assert_eq!(waiting[0].request, Some(nth(12)));
        assert_eq!(waiting[0].workspace, "2");
        assert_eq!(waiting[0].goal, "say hi");
        assert!(!waiting[0].timed && waiting[1].timed);
        assert!(waiting[0].facts.is_empty());
        // No request: a call outside one.
        assert_eq!(waiting[1].request, None);
        // Nothing waits, whatever the older property says.
        assert!(Approval::waiting(nth(0).run, "[]", "").is_empty());
        // An older daemon has one at most.
        let one = r#"{"action":"Press Enter","id":4,"target":"kitty","tier":1,"why":""}"#;
        assert_eq!(Approval::waiting(nth(0).run, "", one).len(), 1);
        assert!(Approval::waiting(nth(0).run, "", "").is_empty());
    }

    #[test]
    fn an_installs_facts_and_progress_are_read() {
        let list = r#"[{"action":"Install GIMP","id":5,"tier":2,"detail":"Downloads 900 MB",
            "facts":[{"about":"size","text":"Downloads 900 MB","care":false},
                     {"about":"access","text":"Can reach your home folder","care":true},
                     {"about":"broken"}]}]"#;
        let facts = &Approval::waiting(nth(0).run, list, "")[0].facts;
        assert_eq!(facts.len(), 2);
        assert_eq!(facts[0].text, "Downloads 900 MB");
        assert!(!facts[0].care && facts[1].care);
        let chats = r#"[{"request":7,"progress":"Installing GIMP: 40%"},
            {"request":8,"progress":null},{"request":9}]"#;
        let progress = super::progress(nth(0).run, chats);
        assert_eq!(progress.len(), 1);
        assert_eq!(progress[&nth(7)], "Installing GIMP: 40%");
        assert!(super::progress(nth(0).run, "").is_empty());
    }

    #[test]
    fn a_request_runs_until_it_ended() {
        let ended = r#"{"request":7,"state":"done"},{"request":8,"state":"stopped"}"#;
        assert!(!super::working(&format!("[{ended}]")));
        for state in ["waiting", "thinking", "acting", "asking"] {
            let now = format!(r#"[{ended},{{"request":9,"state":"{state}"}}]"#);
            assert!(super::working(&now), "{state}");
        }
        assert!(!super::working(""));
    }

    #[test]
    fn an_action_without_a_request_is_work_too() {
        let agent = |state: &str, working| Agent {
            state: state.into(),
            working,
            ..Agent::default()
        };
        assert!(!agent("idle", false).is_at_work() && !agent("", false).is_at_work());
        assert!(agent("acting", false).is_at_work() && agent("waiting", false).is_at_work());
        assert!(agent("idle", true).is_at_work());
    }

    #[test]
    fn where_each_request_works_is_read() {
        let chats = r#"[{"request":7,"goal":"Run the tests","state":"acting","agent":"codex",
            "workspace":"1","window":"0x55e3","works_on":3},
            {"request":8,"goal":"Look","state":"done","agent":null,"workspace":"2"},{"request":9}]"#;
        let works = super::works(nth(0).run, chats);
        // The second is an older daemon's.
        assert_eq!(works.len(), 2);
        let (there, asked) = (&works[&nth(7)], &works[&nth(8)]);
        assert_eq!(
            (there.window, there.works_on),
            (Some(Address(0x55e3)), Some(3))
        );
        assert_eq!((asked.window, asked.works_on), (None, None));
        assert_eq!(
            (asked.asked_on.as_str(), asked.state.as_str()),
            ("2", "done")
        );
    }

    #[test]
    fn who_answers_each_request_is_read() {
        let chats = r#"[{"request":7,"agent":"claude-code","model":null,"runs_on":"claude-opus-5-5"},
            {"request":8,"agent":"skyarch","model":"local/qwen","effort":"low","runs_on":null},
            {"request":9,"agent":null},{"request":10}]"#;
        let answering = super::answering(nth(0).run, chats);
        // The last two: nobody does yet, and an older daemon doesn't say.
        assert_eq!(answering.len(), 2);
        assert_eq!(answering[&nth(7)].agent, "claude-code");
        assert_eq!(answering[&nth(7)].model, None);
        assert_eq!(
            answering[&nth(7)].runs_on.as_deref(),
            Some("claude-opus-5-5")
        );
        assert_eq!(answering[&nth(7)].effort, None);
        assert_eq!(answering[&nth(8)].model.as_deref(), Some("local/qwen"));
        assert_eq!(answering[&nth(8)].effort.as_deref(), Some("low"));
    }

    #[test]
    fn the_same_number_of_two_runs_is_two_requests() {
        let signal = |name: &str, body: &(u32, &str)| {
            Message::signal(AGENT_PATH, AGENT_NAME, name)
                .and_then(|m| m.build(body))
                .unwrap()
        };
        let finished = Message::signal(AGENT_PATH, AGENT_NAME, "Finished")
            .and_then(|m| m.build(&(1u32, false, "why")))
            .unwrap();
        // The first run's was declined, and it was gone before it said more.
        let mut declined = HashSet::new();
        let ended = signal("Ended", &(1, "declined"));
        assert!(told(nth(0).run, &ended, &mut declined).unwrap().is_none());
        let mut end = |run| match told(run, &finished, &mut declined).unwrap() {
            Some(Request::Finished { id, declined, .. }) => (id, declined),
            other => panic!("{other:?}"),
        };
        assert_eq!(end(later(0).run), (later(1), false));
        assert_eq!(end(nth(0).run), (nth(1), true));
        let step = signal("Step", &(1, r#"{"answer":"Paris."}"#));
        match told(later(0).run, &step, &mut declined).unwrap() {
            Some(Request::Step { id, .. }) => assert_eq!(id, later(1)),
            other => panic!("{other:?}"),
        }
        let list = r#"[{"action":"Click","id":5,"tier":1,"request":1}]"#;
        let approval = &Approval::waiting(later(0).run, list, "")[0];
        assert_eq!((approval.id, approval.request), (later(5), Some(later(1))));
    }

    #[test]
    fn where_the_agent_acts_is_read() {
        let signal = |name: &str, place: &str| {
            Message::signal(AGENT_PATH, AGENT_NAME, name)
                .and_then(|m| m.build(&(1u32, place)))
                .unwrap()
        };
        let place = r#"{"deed":"right","from":[1,2],"to":[30,40],"window":"0x5","at":[0,0],"size":[90,90]}"#;
        let told = pointed(nth(0).run, &signal("Pointed", place)).unwrap();
        let (id, there) = *told.flatten().expect("a place");
        assert_eq!((id, there.from, there.to), (nth(1), Some([1, 2]), [30, 40]));
        // Nowhere any more, and another signal.
        assert_eq!(
            pointed(nth(0).run, &signal("Pointed", "")).unwrap(),
            Some(None)
        );
        assert_eq!(pointed(nth(0).run, &signal("Step", "{}")).unwrap(), None);
    }

    /// How long a call may go unanswered: nothing takes as long, and a test that waits ends.
    const HANGS: Duration = Duration::from_secs(30);

    /// A session bus of the test's own.
    struct Bus(Child, String);

    impl Bus {
        /// None, with a word about it, where there is no dbus-daemon. Where the tests have to be
        /// complete (`cargo xtask ci`, the package's check()), the test fails then.
        fn new() -> Option<Bus> {
            let bus = Bus::start();
            if bus.is_none() {
                let needed = std::env::var_os("SKYARCH_TEST_DBUS").is_some();
                assert!(!needed, "this test needs dbus-daemon");
                eprintln!("skipped: there is no dbus-daemon here");
            }
            bus
        }

        fn start() -> Option<Bus> {
            let mut child = Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address"])
                .stdout(Stdio::piped())
                .spawn()
                .ok()?;
            let mut address = String::new();
            BufReader::new(child.stdout.take()?)
                .read_line(&mut address)
                .ok()?;
            Some(Bus(child, address.trim().to_owned()))
        }

        fn connect(&self) -> Builder<'_> {
            let bus = Builder::address(self.1.as_str()).unwrap();
            bus.method_timeout(HANGS)
        }
    }

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// A daemon that takes any stop, and tells the test which.
    struct Stops(&'static str, Sender<(&'static str, u32)>);

    #[zbus::interface(name = "ai.skyarch.Agent1")]
    impl Stops {
        fn stop(&self, id: u32) {
            let _ = self.1.try_send((self.0, id));
        }
    }

    #[test]
    fn a_daemon_started_again_is_another_run_on_a_real_bus() {
        let Some(bus) = Bus::new() else { return };
        let (stops, stopped) = async_channel::unbounded();
        let daemon = |name| {
            let stops = Stops(name, stops.clone());
            let daemon = bus.connect().serve_at(AGENT_PATH, stops).unwrap();
            daemon.name(AGENT_NAME).unwrap().build().unwrap()
        };
        let tell = |daemon: &Connection, name: &str, text: &str| {
            let body = (1u32, text, "bus");
            let to = None::<zbus::names::BusName>;
            let told = daemon.emit_signal(to, AGENT_PATH, AGENT_NAME, name, &body);
            told.unwrap();
        };
        let first = daemon("first");
        let (updates, heard) = async_channel::unbounded();
        let shell = bus.connect().build().unwrap();
        let follows = shell.clone();
        thread::spawn(move || follow_requests(&follows, &updates));
        let next = || match heard.recv_blocking().unwrap() {
            Update::Request(request) => request,
            other => panic!("{other:?}"),
        };
        // It listens once the first comes through.
        while heard.is_empty() {
            tell(&first, "Started", "two plus three");
            thread::sleep(Duration::from_millis(20));
        }
        let Request::Started { id: old, .. } = next() else {
            panic!("no start");
        };
        assert_eq!(old.number, 1);
        // Another program that speaks as the daemon isn't heard.
        tell(&shell, "Started", "made up");
        old.run.call(&shell, "Stop", &(1u32,)).unwrap();
        assert_eq!(stopped.recv_blocking().unwrap(), ("first", 1));
        first.close().unwrap();
        // Before the next one is there, or after: the end comes first.
        let second = daemon("second");
        tell(&second, "Started", "the capital of france");
        let mut gone = false;
        let new = loop {
            match next() {
                Request::Started { id, text, .. } if id == old => {
                    assert_eq!((gone, text.as_str()), (false, "two plus three"));
                }
                Request::Started { id, text, .. } => {
                    assert_eq!((gone, text.as_str()), (true, "the capital of france"));
                    break id;
                }
                Request::Gone(run) => {
                    assert_eq!(run, Some(old.run));
                    gone = true;
                }
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(new.number, old.number);
        // What was meant for the first doesn't reach the second.
        assert!(old.run.call(&shell, "Stop", &(1u32,)).is_err());
        assert!(stopped.is_empty());
        new.run.call(&shell, "Stop", &(1u32,)).unwrap();
        assert_eq!(stopped.recv_blocking().unwrap(), ("second", 1));
    }

    /// A daemon with nothing but approvals.
    struct Daemon(Arc<Mutex<String>>);

    #[zbus::interface(name = "ai.skyarch.Agent1")]
    impl Daemon {
        #[zbus(property)]
        fn approvals(&self) -> String {
            self.0.lock().unwrap().clone()
        }
    }

    /// A daemon that hears: it notes who shows the sign, and how much was heard.
    struct Hears {
        signs: Arc<Mutex<Vec<String>>>,
        level: Arc<Mutex<u32>>,
        asked: Sender<(u32, String)>,
    }

    #[zbus::interface(name = "ai.skyarch.Voice1")]
    impl Hears {
        fn shows_sign(&self, #[zbus(header)] header: zbus::message::Header<'_>) {
            let name = header.sender().unwrap().to_string();
            let mut signs = self.signs.lock().unwrap();
            // Told again it is the same one, as for the real daemon.
            if !signs.contains(&name) {
                signs.push(name);
            }
        }

        fn ask_in(
            &self,
            utterance: u32,
            chat: &str,
            _agent: &str,
            _model: &str,
            _effort: &str,
            _attached: Vec<u32>,
        ) -> (u32, String) {
            let _ = self.asked.try_send((utterance, chat.to_owned()));
            (7, String::new())
        }

        #[zbus(property)]
        fn state(&self) -> String {
            "listening".into()
        }

        #[zbus(property)]
        fn microphone_open(&self) -> bool {
            true
        }

        #[zbus(property)]
        fn transcript(&self, #[zbus(header)] header: Option<zbus::message::Header<'_>>) -> String {
            let signs = self.signs.lock().unwrap();
            let may = header.is_none_or(|h| signs.contains(&h.sender().unwrap().to_string()));
            let level = self.level.lock().unwrap();
            if may {
                level.to_string()
            } else {
                String::new()
            }
        }
    }

    #[test]
    fn the_sign_follows_each_run_and_no_flood_of_changes_keeps_it() {
        let Some(bus) = Bus::new() else { return };
        let address = bus.1.clone();
        let (updates, heard) = async_channel::unbounded();
        let connect = move || Builder::address(&*address)?.build();
        thread::spawn(move || follow_voice_on(connect, &updates, (LIFE_EVERY, LIFE_WITHIN)));
        let shell = bus.connect().build().unwrap();
        let next = |wanted: &dyn Fn(&Update) -> bool| {
            let since = Instant::now();
            loop {
                match heard.try_recv() {
                    Ok(Update::Alive(answer)) => answer.send(()).unwrap(),
                    Ok(update) if wanted(&update) => return update,
                    Ok(_) => {}
                    Err(_) => thread::sleep(Duration::from_millis(1)),
                }
                assert!(since.elapsed() < Duration::from_secs(30), "it never came");
            }
        };
        let shut = |update: &Update| matches!(update, Update::Voice(v) if !v.microphone_open);
        next(&shut);
        let mut before: Option<Run> = None;
        for round in 1..=3_u32 {
            let (signs, level) = (Arc::default(), Arc::<Mutex<u32>>::default());
            let (asked, asks) = async_channel::unbounded();
            let hears = Hears {
                signs: Arc::clone(&signs),
                level: level.clone(),
                asked,
            };
            let daemon = bus.connect().serve_at(VOICE_PATH, hears).unwrap();
            let daemon = daemon.name(AGENT_NAME).unwrap().build().unwrap();
            next(&|update| matches!(update, Update::Voice(v) if v.microphone_open));
            // Many more than a queue holds, as fast as they go.
            let object = daemon.object_server().interface::<_, Hears>(VOICE_PATH);
            let object = object.unwrap();
            for now in 1..=1000 {
                *level.lock().unwrap() = now;
                let told = object.get();
                zbus::block_on(told.transcript_changed(object.signal_emitter())).unwrap();
            }
            // Its reader has the sign, too, or it would be told nothing.
            next(&|update| matches!(update, Update::Voice(v) if v.transcript == "1000"));
            // Another program that speaks as the daemon isn't heard; the daemon is, by who listens.
            let everybody = None::<zbus::names::BusName>;
            let made_up = (round, "made up");
            let told = shell.emit_signal(everybody, VOICE_PATH, VOICE_INTERFACE, "Heard", &made_up);
            told.unwrap();
            let names: Vec<String> = signs.lock().unwrap().clone();
            assert_eq!(names.len(), 2, "each connection once");
            for name in names {
                let to = Some(name.as_str());
                let said = (1_u32, "open firefox");
                let told = daemon.emit_signal(to, VOICE_PATH, VOICE_INTERFACE, "Heard", &said);
                told.unwrap();
            }
            let said = next(&|update| matches!(update, Update::Heard(_)));
            let Update::Heard(Heard::Said {
                run,
                utterance,
                text,
            }) = said
            else {
                panic!("{said:?}");
            };
            assert_eq!((utterance, text.as_str()), (1, "open firefox"));
            // What this one heard is asked of it alone: the next one numbers from 1, too.
            let ask = |of: Run| {
                of.call_at(
                    &shell,
                    VOICE,
                    "AskIn",
                    &(1_u32, "c1", "", "", "", Vec::<u32>::new()),
                )
            };
            if let Some(before) = before.replace(run) {
                assert_ne!(before, run);
                assert!(ask(before).is_err());
                assert!(asks.is_empty());
            }
            ask(run).unwrap();
            assert_eq!(asks.recv_blocking().unwrap(), (1, "c1".to_owned()));
            // However it ends, nothing says any more that the microphone is open.
            drop(object);
            daemon.close().unwrap();
            next(&shut);
            assert!(!matches!(heard.try_recv(), Ok(Update::Voice(_))));
        }
    }

    #[test]
    fn a_main_loop_that_stalls_shuts_the_microphone() {
        let Some(bus) = Bus::new() else { return };
        let (signs, level) = (Arc::<Mutex<Vec<String>>>::default(), Arc::default());
        let hears = Hears {
            signs: Arc::clone(&signs),
            level: Arc::clone(&level),
            asked: async_channel::unbounded().0,
        };
        let daemon = bus.connect().serve_at(VOICE_PATH, hears).unwrap();
        let _daemon = daemon.name(AGENT_NAME).unwrap().build().unwrap();
        let there = DBusProxy::new(&bus.connect().build().unwrap()).unwrap();
        let life = (Duration::from_millis(20), Duration::from_millis(1500));
        let (updates, taken) = async_channel::unbounded();
        let follow = || {
            let (address, updates) = (bus.1.clone(), updates.clone());
            let connect = move || Builder::address(&*address)?.build();
            thread::spawn(move || follow_voice_on(connect, &updates, life))
        };
        let take = |long: Duration| {
            let since = Instant::now();
            while since.elapsed() < long {
                match taken.try_recv() {
                    Ok(Update::Alive(answer)) => {
                        let _ = answer.send(());
                    }
                    Ok(_) => {}
                    Err(_) => thread::sleep(Duration::from_millis(1)),
                }
            }
        };
        let shown = || {
            let names = signs.lock().unwrap().clone();
            let on = |name: &String| there.name_has_owner(name.as_str().try_into().unwrap());
            names.iter().filter(|name| on(name).unwrap()).count()
        };
        let until = |what: &str, is: &dyn Fn() -> bool| {
            let since = Instant::now();
            while !is() {
                assert!(since.elapsed() < Duration::from_secs(30), "{what}");
                thread::sleep(Duration::from_millis(5));
            }
        };

        // Nothing is promised until the main loop runs.
        let following = follow();
        thread::sleep(Duration::from_millis(300));
        assert_eq!(shown(), 0, "a sign that nobody draws");
        until("no sign", &|| {
            take(Duration::from_millis(20));
            shown() == 2
        });
        // A short stall ends nothing.
        thread::sleep(Duration::from_millis(300));
        take(Duration::from_millis(300));
        assert_eq!(shown(), 2, "cut off by a short stall");
        // A long one does, and says so.
        until("the sign stayed", &|| shown() == 0);
        until("it followed on", &|| following.is_finished());
        let _ = following.join().unwrap();
        let mut told = false;
        while let Ok(update) = taken.try_recv() {
            told |=
                matches!(update, Update::Heard(Heard::Missed { code, .. }) if code == "stalled");
        }
        assert!(told, "without a word");
        // It hangs on: no new sign.
        let _following = follow();
        thread::sleep(Duration::from_millis(300));
        assert_eq!(shown(), 0, "a sign that nobody draws");
        until("no sign again", &|| {
            take(Duration::from_millis(20));
            shown() == 2
        });
    }

    /// Only that nobody is there means that the microphone is shut: any other error may hide that it is
    /// open.
    #[test]
    fn what_cant_be_read_isnt_taken_for_shut() {
        let Some(bus) = Bus::new() else { return };
        let reading = bus.connect().build().unwrap();
        let status = || voice_status(&reading);
        assert_eq!(status().unwrap(), Voice::default(), "nobody has the name");
        type Answer = Result<HashMap<&'static str, Variant<'static>>, &'static str>;
        let (answers, next) = mpsc::channel::<Answer>();
        let daemon = bus.connect().name(AGENT_NAME).unwrap().build().unwrap();
        // Before anything is asked: what comes earlier is never answered.
        let messages = MessageIterator::from(&daemon);
        thread::spawn(move || {
            for message in messages {
                let message = message.unwrap();
                let call = message.header();
                if call.member().is_none_or(|member| member != "GetAll") {
                    continue;
                }
                match next.recv().unwrap() {
                    Ok(all) => daemon.reply(&call, &all).unwrap(),
                    Err(name) => {
                        let name = format!("org.freedesktop.DBus.Error.{name}");
                        daemon.reply_error(&call, name, &"why").unwrap();
                    }
                }
            }
        });
        let open = Variant::from(true);
        answers.send(Ok([("MicrophoneOpen", open)].into())).unwrap();
        assert!(status().unwrap().microphone_open);
        for gone in [
            "UnknownObject",
            "UnknownInterface",
            "NoReply",
            "ServiceUnknown",
            "NameHasNoOwner",
        ] {
            answers.send(Err(gone)).unwrap();
            assert_eq!(status().unwrap(), Voice::default(), "{gone}");
        }
        for odd in [
            "LimitsExceeded",
            "AccessDenied",
            "Failed",
            "UnknownMethod",
            "Timeout",
            "Other",
        ] {
            answers.send(Err(odd)).unwrap();
            assert!(status().is_err(), "{odd}");
        }
        for said in [None, Some(Variant::from("yes"))] {
            let all = said.into_iter().map(|said| ("MicrophoneOpen", said));
            let state = ("State", Variant::from("listening"));
            answers.send(Ok(all.chain([state]).collect())).unwrap();
            assert!(status().is_err(), "it doesn't say");
        }
    }

    /// A daemon with a card, which tells the test when that is read.
    struct Dying(u32, Sender<()>);

    #[zbus::interface(name = "ai.skyarch.Agent1")]
    impl Dying {
        #[zbus(property)]
        fn approvals(&self) -> String {
            let _ = self.1.try_send(());
            format!(r#"[{{"id":{},"tier":2,"action":"Go on"}}]"#, self.0)
        }
    }

    #[test]
    fn nothing_of_a_daemon_that_ended_stays() {
        let Some(bus) = Bus::new() else { return };
        let address = bus.1.clone();
        let (updates, heard) = async_channel::unbounded();
        let connect = move || Builder::address(&*address)?.build();
        thread::spawn(move || follow_agent_on(connect, &updates));
        for round in 0..60_u32 {
            let (read, was_read) = async_channel::unbounded();
            let daemon = bus.connect().serve_at(AGENT_PATH, Dying(round, read));
            let daemon = daemon.and_then(|d| d.name(AGENT_NAME)).unwrap();
            let daemon = daemon.build().unwrap();
            // It changes every 2 ms, until it is gone.
            let changing = daemon.clone();
            let changes = thread::spawn(move || {
                let object = changing.object_server().interface::<_, Dying>(AGENT_PATH);
                let object = object.unwrap();
                while zbus::block_on(object.get().approvals_changed(object.signal_emitter()))
                    .is_ok()
                {
                    thread::sleep(Duration::from_millis(2));
                }
            });
            let since = Instant::now();
            // Waits until the last status that came is that nobody is there, and no more came for this
            // long.
            let gone_for = |quiet: u64| {
                let (mut gone, mut at) = (false, Instant::now());
                while !gone || at.elapsed() < Duration::from_millis(quiet) {
                    match heard.try_recv() {
                        Ok(Update::Agent(agent)) => {
                            for approval in &agent.approvals {
                                assert_eq!(approval.id.number, round, "an earlier one's");
                            }
                            (gone, at) = (*agent == Agent::default(), Instant::now());
                        }
                        Ok(other) => panic!("{other:?}"),
                        Err(_) => thread::sleep(Duration::from_millis(1)),
                    }
                    assert!(at.elapsed() < HANGS, "round {round}: its end isn't told");
                }
            };
            loop {
                match heard.recv_blocking().unwrap() {
                    Update::Agent(agent) if !agent.approvals.is_empty() => break,
                    _ => assert!(since.elapsed() < Duration::from_secs(30), "it never came"),
                }
            }
            // It ends while the shell, which has read the card, goes on to ask for the agents.
            while was_read.try_recv().is_ok() {}
            was_read.recv_blocking().unwrap();
            thread::sleep(Duration::from_micros(u64::from(round) * 20));
            daemon.close().unwrap();
            gone_for(60);
            changes.join().unwrap();
        }
    }

    /// A daemon with one question for a picture.
    struct Asking(u32);

    #[zbus::interface(name = "ai.skyarch.Pictures1")]
    impl Asking {
        #[zbus(property)]
        fn asked(&self) -> String {
            format!(r#"[{{"id":{},"kind":"picture","app":"Shutter"}}]"#, self.0)
        }
    }

    #[test]
    fn a_question_for_a_picture_goes_with_its_daemon() {
        let Some(bus) = Bus::new() else { return };
        let address = bus.1.clone();
        let (updates, heard) = async_channel::unbounded();
        let connect = move || Builder::address(&*address)?.build();
        thread::spawn(move || follow_asked_on(PICTURES, connect, &updates));
        // Told again now and then, the same is no news.
        let next = |last: &[Wanted]| loop {
            match heard.recv_blocking().unwrap() {
                Update::Pictures(wanted) if wanted == last => {}
                Update::Pictures(wanted) => return wanted,
                other => panic!("{other:?}"),
            }
        };
        let mut runs = HashSet::new();
        for round in 0..3 {
            let daemon = bus.connect().serve_at(PICTURES_PATH, Asking(7));
            let daemon = daemon.and_then(|d| d.name(AGENT_NAME)).unwrap();
            let daemon = daemon.build().unwrap();
            let asked = next(&[]);
            assert_eq!((asked.len(), asked[0].id.number), (1, 7));
            assert!(runs.insert(asked[0].id.run), "{round}: an earlier one's");
            daemon.close().unwrap();
            assert_eq!(next(&asked), []);
        }
    }

    #[test]
    fn a_question_the_daemon_ends_on_is_no_failure() {
        /// A daemon that never answers.
        struct Silent(Sender<()>);

        #[zbus::interface(name = "ai.skyarch.Agent1")]
        impl Silent {
            async fn stop(&self, _id: u32) {
                let _ = self.0.try_send(());
                std::future::pending::<()>().await;
            }
        }

        let Some(bus) = Bus::new() else { return };
        let (asked, was_asked) = async_channel::unbounded();
        let daemon = bus.connect().serve_at(AGENT_PATH, Silent(asked)).unwrap();
        let daemon = daemon.name(AGENT_NAME).unwrap().build().unwrap();
        let shell = bus.connect().build().unwrap();
        let call = move || {
            let name = Some(AGENT_NAME);
            shell.call_method(name, AGENT_PATH, name, "Stop", &(1u32,))
        };
        let asks = thread::spawn(move || (call(), call()));
        was_asked.recv_blocking().unwrap();
        daemon.close().unwrap();
        let (lost, nobody) = asks.join().unwrap();
        assert!(ended_first(&lost.unwrap_err()));
        // Nobody was there the second time: that is one.
        assert!(!ended_first(&nobody.unwrap_err()));
    }

    #[test]
    fn the_last_approval_comes_however_many_changes_there_are() {
        let Some(bus) = Bus::new() else { return };
        let address = bus.1.clone();
        let connect = move || Builder::address(&*address)?.build();
        let (updates, heard) = async_channel::unbounded();
        let shell = connect.clone();
        let following = thread::spawn(move || follow_agent_on(shell, &updates));
        // Nothing hangs for as long as this.
        let next = |wanted: &dyn Fn(&Agent) -> bool| {
            let since = Instant::now();
            loop {
                match heard.try_recv() {
                    Ok(Update::Agent(agent)) if wanted(&agent) => return,
                    Ok(_) => {}
                    Err(_) => thread::sleep(Duration::from_millis(5)),
                }
                assert!(since.elapsed() < Duration::from_secs(30), "it never came");
            }
        };
        next(&|agent| !agent.running);
        let approvals = Arc::new(Mutex::new("[]".to_owned()));
        // It has its name only once it answers, as the daemon does: a call before that is lost.
        let daemon = bus
            .connect()
            .serve_at(AGENT_PATH, Daemon(approvals.clone()));
        let daemon = daemon.and_then(|d| d.name(AGENT_NAME)).unwrap();
        let daemon = daemon.build().unwrap();
        let served = daemon.object_server();
        next(&|agent| agent.running && agent.approvals.is_empty());
        for round in 1..=3 {
            thread::scope(|scope| {
                for path in [AGENT_PATH, AGENTS_PATH, AGENT_PATH, AGENTS_PATH] {
                    let daemon = &daemon;
                    scope.spawn(move || {
                        let changed: BTreeMap<&str, zbus::zvariant::Value<'_>> = BTreeMap::new();
                        let what = (AGENT_NAME, changed, Vec::<&str>::new());
                        for _ in 0..3000 {
                            let interface = "org.freedesktop.DBus.Properties";
                            daemon
                                .emit_signal(
                                    None::<()>,
                                    path,
                                    interface,
                                    "PropertiesChanged",
                                    &what,
                                )
                                .unwrap();
                        }
                    });
                }
            });
            *approvals.lock().unwrap() = format!(r#"[{{"id":{round},"tier":2,"action":"Go on"}}]"#);
            let object = served.interface::<_, Daemon>(AGENT_PATH).unwrap();
            zbus::block_on(object.get().approvals_changed(object.signal_emitter())).unwrap();
            next(&|agent| {
                agent
                    .approvals
                    .first()
                    .is_some_and(|a| a.id.number == round)
            });
        }
        // And that it has gone.
        drop(served);
        daemon.close().unwrap();
        next(&|agent| !agent.running);
        // With the bus, the watching ends, to begin again.
        drop(bus);
        let _ = following.join().unwrap();
    }
}
