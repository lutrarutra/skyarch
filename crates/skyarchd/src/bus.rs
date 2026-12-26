//! The daemon on the session bus: `ai.skyarch.Agent1` at `/ai/skyarch/Agent1`, which the shell
//! watches to show what the agent is doing, and asks things of.
//!
//! Properties, each announced with `PropertiesChanged`:
//!
//! - `State`: `idle`; `acting` while the daemon carries out a request or an action; `waiting`
//!   while an action waits for the person's approval, or a question for their answer.
//! - `Goal`: what it is doing, in words: the request, or the action's name. Empty when idle.
//! - `Approvals`: the actions waiting for approval, oldest first, as a JSON list (each `Approval`'s
//!   fields; `practice`; and `chat`, `workspace` and `goal`, of the request it is for, and `within_s` for one
//!   that waits only so long).
//! - `Approval`: the one waiting longest, as JSON (`id`, `tier`, `action`, `target`,
//!   `why`, and `detail` where there is more to see, such as the terminal's command line; and
//!   `request`, the number of the request it is for, so the shell can show which conversation
//!   waits, or null for a call outside a request); empty when none is.
//! - `Model`: the model the agent asks (`ggml-org/Qwen3-VL-2B-Instruct-GGUF`), as its server
//!   names it; empty while the server isn't answering. Checked every [`MODEL_CHECK`].
//! - `ModelServer`: the server's address (`http://192.168.182.1:8080`).
//! - `ActiveModel`: the chosen model's full name, `server/model` (`local/Qwen4-35B-A3B-Q4_K_M`,
//!   `anthropic/claude-opus-5-5`); empty when the list is empty and `SKYARCH_MODEL_URL` serves.
//! - `Models`: the models to choose from (`skyarch models list`), each `(name, server, remote,
//!   vision)`: `remote` when what is sent to it leaves this computer, `vision` when it is known to
//!   see images.
//!
//! `SetModel(name)` makes a model the one the agent asks, as `skyarch models use` does. It returns
//! the host the model runs on when that is another computer, so the caller can say that what the
//! agent sends will leave this one, and an empty string when it runs here. The properties tell of it a
//! moment later. Choosing is not asked
//! for approval: the person chose to be told, not asked (architecture.md, "Choosing a model").
//!
//! The agents that answer (skyarch's own and the harnesses), their models and installing them
//! are `ai.skyarch.Agents1`'s ([`agents`]); their usage limits and what paid requests cost are
//! `ai.skyarch.AgentUsage1`'s ([`usage`]). The displays, the keyboard and pointers and the night
//! light are `ai.skyarch.Desktop1`'s ([`desktop`]).
//!
//! `Decide(id, approve, via)` answers an approval, once: `via` is how the person answered,
//! `pointer` (the shell's buttons) or `key` (Super+Y and Super+N, which Hyprland binds; the
//! agent's keys go to a window, past the bindings, and it refuses these two besides). Other
//! requests act while one waits, but the daemon never acts on skyarch's shell, looks again what is
//! under the pointer right before it presses, and takes no approval by pointer just after its own
//! click, so the agent can't approve its own action. Any program of the
//! session can call `Decide`, as any can fake input on stock Hyprland (architecture.md,
//! Privileges); the audit log records which did.
//!
//! `AllowForRequest(id)` approves one whose card offers it (`wider` in `Approvals` says what), and allows that
//! for the rest of its request (`commands.rs`). It is taken from the main process of the shell's own service alone.
//!
//! `Practice()` → id puts up an approval that carries out nothing, for the first login's lesson: it
//! is marked `practice` in `Approvals` and in the audit log, and is answered as any other.
//! `Practised(id, answer)` tells how it ended: `approved`, `denied`, or `over` when nobody answered
//! within two minutes. It is refused while another approval waits. `EndPractice(id)` takes it away
//! when the lesson is left. Both are for the process that is `ai.skyarch.Shell` on the bus alone,
//! so that nobody else fills the person's screen with cards. What the daemon says for a refusal has the
//! name [`PRACTICE_ERROR`], so that the shell can show it and leave out what the bus says.
//!
//! The agent's questions to the person are `ai.skyarch.Questions1`'s ([`questions`]). They change
//! `State` as an approval does, and nothing else here.
//!
//! The developer agents in the person's own terminals, and how they stand, are `ai.skyarch.CodingAgents1`'s ([`coders`]).
//!
//! Skills are turned on and off by hand over `ai.skyarch.Skills1` ([`skills`]), and the system agent's instructions written.
//!
//! Updates of the system and the apps are `ai.skyarch.Updates1`'s ([`updates`]).
//!
//! What the person writes in a chat whose agent is still working goes over `ai.skyarch.Messages1`
//! ([`messages`]).
//!
//! Pictures of the screen for other applications are `ai.skyarch.Pictures1`'s ([`pictures`]), those the user
//! takes themselves `ai.skyarch.Screenshots1`'s ([`screenshots`]).
//!
//! `Stop(id)` stops a request, whether it thinks, acts or waits for an approval or an answer.
//!
//! Every request in words, from the bus or the control socket, is told as it happens:
//!
//! - `Started(id, request, actor)` when the daemon takes it up; `id` is the request's number,
//!   which no other request has, of this run of the daemon or of another ([`crate::numbers`]).
//! - `Step(id, step)` after each step, as JSON: the step's record, as the control socket's reply
//!   has it, with `said` added to an action's, in words for people ("Opened Firefox").
//! - `Pointed(id, place)` when it clicks, drags or uses a control, as JSON: what it does, from where to where in
//!   layout coordinates, and in which window ([`skyarch_hypr::Pointed`]), for the pointer the shell draws. Nothing
//!   of what is there. With an empty `place`, all such pointers go at once.
//! - `Ended(id, state)`, just before `Finished`: how it ended, as `Chats` names it: `done`,
//!   `failed`, `declined` when the person said no to an approval, or `stopped` by them.
//! - `Finished(id, ok, result)`: the reply's JSON when `ok`, the error otherwise.
//!
//! `Ask(request)` asks the agent in words, as `skyarch ask` does: it returns at once, and the
//! signals tell the rest. `AskIn(chat, request, agent, model, effort)` asks in a conversation of the
//! shell's, with who is to answer: it returns the request's number, so the shell knows which
//! conversation the signals are for, and the agent keeps the conversation's earlier exchanges as
//! context for the model. Any program of the user's session can call it, as any can use the control
//! socket; the audit log records which.
//!
//! The daemon works without the bus (no session bus, or the name taken): the shell then shows the
//! agent as off.
//!
//! One thread serves every object, and a running method holds its object. So that nothing can wait in a
//! circle, a method never waits for what tells the bus something, and leaves what takes long to another
//! thread; and nobody ever needs an object to themselves: what changes in one is behind a lock of its
//! own, held for a moment and never while telling. (Clippy refuses `InterfaceRef::get_mut`:
//! `clippy.toml`; no method takes `&mut self`.)

mod agents;
pub mod coders;
mod desktop;
mod graphics;
mod load;
pub mod messages;
mod models;
pub mod overview;
mod person;
pub mod pictures;
pub mod questions;
pub mod screenshots;
mod settings;
mod skills;
pub mod updates;
pub mod usage;
mod voice;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use skyarch_hypr::Pointed;
use skyarch_model::{ChatClient, TurnModel};
use skyarch_models::Paths;
use zbus::blocking::Connection;
use zbus::blocking::connection::Builder;
use zbus::blocking::object_server::InterfaceRef;
use zbus::message::Header;
use zbus::names::{BusName, ErrorName};
use zbus::object_server::SignalEmitter;
use zbus::{DBusError, Message, fdo, interface};

use crate::approvals::{Answer, Approvals, Ended, Outcome};
use crate::audit::{Peer, aside};
use crate::away::Locked;
use crate::chats::{Chats, State, Stopped};
use crate::commands;
use crate::desktop::SHELL_CLASS;
use crate::displays::Displays;
use crate::harness::{self, ChatChoice};
use crate::night::Night;
use crate::numbers;
use crate::pointed;
use crate::questions::Questions;
use crate::server::Job;
use crate::settled;
use crate::voice::Voice;

/// The daemon's well-known name, object path and interface. Versioned: a change that breaks
/// clients gets `Agent2`.
pub const NAME: &str = "ai.skyarch.Agent1";
pub const PATH: &str = "/ai/skyarch/Agent1";

/// The name of what `Practice` and `EndPractice` refuse in the daemon's own words.
pub const PRACTICE_ERROR: &str = "ai.skyarch.Agent1.Error.Practice";

/// The longest request taken over the bus, in bytes.
const MAX_REQUEST: usize = 4096;
/// The longest name of a conversation, in bytes.
const MAX_CHAT: usize = 64;
/// How often the model server is asked which model it serves.
const MODEL_CHECK: Duration = Duration::from_secs(15);

/// What the daemon tells the bus about itself.
#[derive(Debug, Clone)]
pub struct Status {
    connection: Connection,
    voice: Arc<Voice>,
}

/// The object on the bus.
#[derive(Debug)]
struct Agent1 {
    shown: Mutex<Shown>,
    /// The desktop thread's queue, for requests asked over the bus.
    jobs: Mutex<Sender<Job>>,
    /// The approvals waiting, and the requests to stop.
    waiting: Approvals,
    /// The questions waiting, for the same.
    questions: Questions,
    running: Arc<Chats>,
    /// What is being said ends with them.
    voice: Arc<Voice>,
    locked: Locked,
    keys: Keys,
}

/// Who presses the keys that answer: the shell's own program, which the compositor started. `None` finds each as it is
/// here.
#[derive(Debug, Default)]
struct Keys {
    compositor: Option<u32>,
    program: Option<PathBuf>,
}

impl Keys {
    /// When the key was pressed that started `peer`, in milliseconds after the machine did.
    fn pressed(&self, peer: &Peer, said: u64) -> Result<u64, &'static str> {
        const NO_KEY: &str =
            "only the user's own keys say this, which Hyprland starts skyarch-shell with";
        let program = self.program.clone().or_else(|| {
            // It stays where it is when an update replaces the daemon.
            let own = std::env::current_exe().ok()?;
            Some(own.with_file_name("skyarch-shell"))
        });
        let compositor = self
            .compositor
            .or_else(|| skyarch_hypr::Instance::find().ok()?.pid());
        let started_by = crate::mcp::parent(peer.pid);
        if peer.exe.is_none()
            || peer.exe != program
            || started_by.is_none()
            || started_by != compositor
        {
            return Err(NO_KEY);
        }
        let started = crate::processes::started(u64::from(peer.pid)).ok_or(NO_KEY)?;
        // `/proc` counts in hundredths of a second.
        let started = started * 10;
        let up = rustix::time::clock_gettime(rustix::time::ClockId::Boottime);
        let now = up.tv_sec as u64 * 1000 + up.tv_nsec as u64 / 1_000_000;
        match said.max(started) > now + 10 {
            true => Err("that is still to come"),
            false => Ok(started),
        }
    }
}

/// What its properties say.
#[derive(Debug)]
struct Shown {
    state: String,
    goal: String,
    /// What the agent does and for what goal, beside the approvals.
    now: (String, String),
    /// The action waiting for approval longest, as JSON; empty when none is.
    approval: String,
    /// All of them, as a JSON list.
    approvals: String,
    /// The questions waiting, as `Questions1` has them.
    questions: Vec<Value>,
    /// The model the agent asks; empty while its server isn't answering.
    model: String,
    /// The model server's address.
    model_server: String,
    /// The chosen model's full name; empty without a list.
    active_model: String,
    /// The models to choose from: name, server, remote, vision.
    models: Vec<(String, String, bool, bool)>,
    /// The chats, as JSON (chats.rs).
    chats: String,
}

/// How long after the agent's own pointer input an approval by pointer isn't taken: that click may
/// be the agent's, landing on a card that came up under it.
const POINTER_GUARD: Duration = Duration::from_secs(1);

/// When the agent last used the pointer.
static AGENT_POINTED: Mutex<Option<Instant>> = Mutex::new(None);

/// The agent uses the pointer now.
pub fn agent_points() {
    *AGENT_POINTED.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
}

fn agent_pointed_within(time: Duration) -> bool {
    AGENT_POINTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|at| at.elapsed() < time)
}

/// How the person can answer.
const VIA: [&str; 2] = ["pointer", "key"];

#[interface(name = "ai.skyarch.Agent1")]
impl Agent1 {
    /// `idle` or `acting`.
    #[zbus(property)]
    fn state(&self) -> String {
        self.shown().state.clone()
    }

    /// What the agent is doing, in words; empty when idle.
    #[zbus(property)]
    fn goal(&self) -> String {
        self.shown().goal.clone()
    }

    /// The chats running now and those that ended in the last minutes, oldest first, as a JSON
    /// list: `request` (as `Started` numbers it), `chat` (the conversation, or null), `workspace`,
    /// `state` (`waiting` for the desktop, `thinking`, `acting`, `asking` for approval or an answer, `done`,
    /// `failed`, or `declined` or `stopped` by the person), `goal`, `agent` (who answers it, by its
    /// ID), `model` and `effort` (those chosen, or null for the agent's and the model's own), `runs_on` (the model it turned out to run on, as its
    /// agent calls it, or null while that isn't known), `windows` (the classes of the
    /// windows it holds), `progress` (how far what it waits for is, in words, or null) and `answer`
    /// (once it ended).
    #[zbus(property)]
    fn chats(&self) -> String {
        self.shown().chats.clone()
    }

    /// The action waiting for approval longest, as JSON; empty when none is.
    #[zbus(property)]
    fn approval(&self) -> String {
        self.shown().approval.clone()
    }

    /// Every action waiting for approval, as a JSON list, oldest first.
    #[zbus(property)]
    fn approvals(&self) -> String {
        self.shown().approvals.clone()
    }

    /// The model the agent asks, as its server names it; empty while the server isn't answering.
    #[zbus(property)]
    fn model(&self) -> String {
        self.shown().model.clone()
    }

    /// The model server's address.
    #[zbus(property)]
    fn model_server(&self) -> String {
        self.shown().model_server.clone()
    }

    /// The chosen model's full name, `server/model`.
    #[zbus(property)]
    fn active_model(&self) -> String {
        self.shown().active_model.clone()
    }

    /// The models to choose from: `(name, server, remote, vision)`.
    #[zbus(property)]
    fn models(&self) -> Vec<(String, String, bool, bool)> {
        self.shown().models.clone()
    }

    /// Makes `name` (`server/model`) the model the agent asks. Returns the host it runs on when
    /// that is another computer, else an empty string.
    async fn set_model(
        &self,
        name: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<String> {
        person::decides(&header, connection).await?;
        let paths = Paths::user().map_err(|e| fdo::Error::Failed(e.to_string()))?;
        let server = skyarch_models::choose(&paths, &name)
            .map_err(|e| fdo::Error::InvalidArgs(e.to_string()))?;
        // It shows in a moment, not when the watcher looks again.
        refresh_models(connection.clone().into());
        Ok(if server.is_remote() {
            host(&server.url)
        } else {
            String::new()
        })
    }

    /// The daemon's version.
    #[zbus(property)]
    fn version(&self) -> &str {
        env!("CARGO_PKG_VERSION")
    }

    /// Answers the approval `id`: `via` is how the person answered, `pointer` or `key`. Nothing is
    /// approved on a locked screen, nor right after it was unlocked.
    async fn decide(
        &self,
        id: u32,
        approve: bool,
        via: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        let agents = approve && via == "pointer" && agent_pointed_within(POINTER_GUARD);
        let peer = peer(&header, connection).await?;
        let commands = approve && commands::is_a_commands(peer.pid);
        let refused = if commands {
            fdo::Error::AccessDenied(commands::NOT_FROM_A_COMMAND.into())
        } else if approve && !answers(peer.pid, connection).await {
            fdo::Error::AccessDenied("only the running shell says yes".into())
        } else if !VIA.contains(&via.as_str()) {
            fdo::Error::InvalidArgs(format!("via is one of {}", VIA.join(", ")))
        } else if agents {
            fdo::Error::Failed("the agent has just used the pointer itself: click again".into())
        } else if approve && let Err(why) = self.locked.may_approve(Instant::now()) {
            fdo::Error::Failed(why.into())
        } else {
            // Both ways are a hand on the keyboard or pointer, which is what tier 2 asks. There is no
            // third by voice: a clip that plays can say yes, too (`voice.rs`).
            let answer = Answer {
                approved: approve,
                via: via.clone(),
                for_request: false,
                peer: peer.clone(),
            };
            if self.waiting.decide(id, answer) {
                return Ok(());
            }
            fdo::Error::Failed(format!("no approval {id} is waiting"))
        };
        let via: String = via.chars().take(16).collect();
        aside(
            "answer_refused",
            Some(&peer),
            json!({
                "approval": id,
                "approve": approve,
                "via": via,
                "error": refused.to_string(),
            }),
        );
        Err(refused)
    }

    /// The person pressed the key to `approve`, or the one to deny: what Hyprland's shortcuts run says it
    /// (`skyarch-shell --approve`), and the shell, which shows the card, hears it as `Pressed` and answers. When that was
    /// is read from the caller itself ([`Keys`]); what it says of it, in `started_ms`, may only not be yet to come.
    async fn press(
        &self,
        approve: bool,
        started_ms: u64,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> fdo::Result<()> {
        let peer = peer(&header, connection).await?;
        let started = match commands::is_a_commands(peer.pid) {
            true => Err(commands::NOT_FROM_A_COMMAND),
            false => self.keys.pressed(&peer, started_ms),
        };
        match started {
            Ok(started) => Ok(Agent1::pressed(&emitter, approve, started).await?),
            Err(why) => {
                let refused = fdo::Error::AccessDenied(why.into());
                let fields =
                    json!({ "approve": approve, "via": "key", "error": refused.to_string() });
                aside("answer_refused", Some(&peer), fields);
                Err(refused)
            }
        }
    }

    /// Whether the agent has used the pointer within the last second: a click on what turns the computer off
    /// may then be its own, and the shell doesn't take it.
    fn pointed_just_now(&self) -> bool {
        agent_pointed_within(POINTER_GUARD)
    }

    /// Approves the approval `id`, and allows for the rest of its request what its card offers besides. Only
    /// the running shell's own button does, with the pointer: there is no key for it and no command.
    async fn allow_for_request(
        &self,
        id: u32,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        let agents = agent_pointed_within(POINTER_GUARD);
        let peer = peer(&header, connection).await?;
        let refused = if !matches!(pictures::is_shell(peer.pid, connection).await, Ok(true)) {
            fdo::Error::AccessDenied("only the running shell answers so".into())
        } else if agents {
            fdo::Error::Failed("the agent has just used the pointer itself: click again".into())
        } else if let Err(why) = self.locked.may_approve(Instant::now()) {
            fdo::Error::Failed(why.into())
        } else {
            let answer = Answer {
                approved: true,
                via: "pointer".into(),
                for_request: true,
                peer: peer.clone(),
            };
            if self.waiting.decide(id, answer) {
                return Ok(());
            }
            fdo::Error::Failed(format!("no approval {id} is waiting that offers that"))
        };
        let fields = json!({ "approval": id, "approve": true, "for_request": true, "error": refused.to_string() });
        aside("answer_refused", Some(&peer), fields);
        Err(refused)
    }

    /// Puts up a card to practise on, with nothing behind it; returns its number. `Practised` tells
    /// how it ended.
    async fn practice(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<u32, PracticeError> {
        let peer = shell(&header, connection).await?;
        let bus = Connection::from(connection.clone());
        self.waiting
            .practise(move |ended| {
                let (id, answer) = (ended.id, practised(&ended));
                aside("practice", Some(&peer), ended.record(json!("practice")));
                let told = SignalEmitter::new(bus.inner(), PATH)
                    .and_then(|emitter| zbus::block_on(Agent1::practised(&emitter, id, answer)));
                if let Err(e) = told {
                    eprintln!("skyarchd: could not tell the bus of a practice: {e}");
                }
            })
            .map_err(PracticeError::Refused)
    }

    /// Takes the practice card `id` away: nobody practises any more. It ends as `over`.
    async fn end_practice(
        &self,
        id: u32,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<(), PracticeError> {
        shell(&header, connection).await?;
        if self.waiting.end_practice(id) {
            Ok(())
        } else {
            let why = format!("no practice {id} is waiting");
            Err(PracticeError::Refused(why))
        }
    }

    /// Stops request `id`: nothing more of it is done, and an approval it waits for goes.
    /// `Finished` tells once it has ended.
    async fn stop(
        &self,
        id: u32,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        // First of all; who asked is found out after.
        // Meant for a message too that went on from it just now.
        let next = self.running.messages.just_followed(id);
        let mut running = false;
        for id in std::iter::once(id).chain(next) {
            if self.running.stop(id) {
                running = true;
                self.waiting.stop(id);
                self.questions.stop(id);
                self.running.messages.stop(id);
            }
        }
        self.voice.quiet();
        let peer = peer(&header, connection).await.ok();
        let fields = json!({ "request": id, "running": running });
        aside("stop", peer.as_ref(), fields);
        if running {
            Ok(())
        } else {
            Err(fdo::Error::Failed(format!("no request {id} is running")))
        }
    }

    /// Asks the agent in words. Returns once the request is queued; `Started`, `Step` and
    /// `Finished` tell how it goes.
    async fn ask(
        &self,
        request: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        let peer = peer(&header, connection).await?;
        by_a_person(&peer)?;
        self.queue(&request, None, None, peer).map(|_| ())
    }

    /// Asks the agent in words in the conversation `chat` (the shell's name for it), whose
    /// earlier exchanges the agent keeps as context. `agent`, `model` and `effort` are who answers
    /// this request, and the chat from then on, as `SetChatChoice` takes them (all empty: the
    /// defaults): sent with it, a choice made a moment later can't take its place. Returns the
    /// request's number, which `Started`, `Step` and `Finished` carry.
    #[allow(clippy::too_many_arguments)]
    async fn ask_in(
        &self,
        chat: String,
        request: String,
        agent: String,
        model: String,
        effort: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<u32> {
        // Whom to ask, and so at whose cost, only the shell says; others get the defaults.
        if [&agent, &model, &effort]
            .iter()
            .any(|said| !said.trim().is_empty())
        {
            person::decides(&header, connection).await?;
        }
        let (chat, choice) = chat_choice(&chat, &agent, &model, &effort)?;
        let peer = peer(&header, connection).await?;
        by_a_person(&peer)?;
        self.queue(&request, Some(chat), Some(choice), peer)
    }

    /// The practice card `id` ended: `approved`, `denied` or `over`.
    #[zbus(signal)]
    async fn practised(emitter: &SignalEmitter<'_>, id: u32, answer: &str) -> zbus::Result<()>;

    /// The person pressed a key to answer, that many milliseconds after the machine started.
    #[zbus(signal)]
    async fn pressed(
        emitter: &SignalEmitter<'_>,
        approve: bool,
        started_ms: u64,
    ) -> zbus::Result<()>;

    /// The daemon took up request `id`.
    #[zbus(signal)]
    async fn started(
        emitter: &SignalEmitter<'_>,
        id: u32,
        request: &str,
        actor: &str,
    ) -> zbus::Result<()>;

    /// A step of request `id`, as JSON.
    #[zbus(signal)]
    async fn step(emitter: &SignalEmitter<'_>, id: u32, step: &str) -> zbus::Result<()>;

    /// Request `id` acts at a place, as JSON; empty: no pointer is to show.
    #[zbus(signal)]
    async fn pointed(emitter: &SignalEmitter<'_>, id: u32, place: &str) -> zbus::Result<()>;

    /// Request `id` ended in `state`, as `Chats` names it. `Finished` follows.
    #[zbus(signal)]
    async fn ended(emitter: &SignalEmitter<'_>, id: u32, state: &str) -> zbus::Result<()>;

    /// Request `id` is done: `result` is the reply's JSON when `ok`, the error otherwise.
    #[zbus(signal)]
    async fn finished(
        emitter: &SignalEmitter<'_>,
        id: u32,
        ok: bool,
        result: &str,
    ) -> zbus::Result<()>;
}

/// Why there is no practice.
#[derive(Debug)]
enum PracticeError {
    /// In the daemon's own words, for the person.
    Refused(String),
    /// The caller isn't the shell, or the bus didn't say who it is.
    Bus(fdo::Error),
}

impl From<fdo::Error> for PracticeError {
    fn from(error: fdo::Error) -> PracticeError {
        PracticeError::Bus(error)
    }
}

impl DBusError for PracticeError {
    fn create_reply(&self, call: &Header<'_>) -> zbus::Result<Message> {
        match self {
            PracticeError::Refused(why) => Message::error(call, self.name())?.build(&(why,)),
            PracticeError::Bus(error) => error.create_reply(call),
        }
    }

    fn name(&self) -> ErrorName<'_> {
        match self {
            PracticeError::Refused(_) => ErrorName::from_static_str_unchecked(PRACTICE_ERROR),
            PracticeError::Bus(error) => error.name(),
        }
    }

    fn description(&self) -> Option<&str> {
        match self {
            PracticeError::Refused(why) => Some(why),
            PracticeError::Bus(error) => error.description(),
        }
    }
}

/// How a practice card ended, as `Practised` says it.
fn practised(ended: &Ended) -> &'static str {
    match &ended.outcome {
        Outcome::Answered(answer) if answer.approved => "approved",
        Outcome::Answered(_) => "denied",
        _ => "over",
    }
}

/// Refuses what a command of the agent's asks for: a request of its own would have the agent's hands.
fn by_a_person(peer: &Peer) -> fdo::Result<()> {
    match commands::is_a_commands(peer.pid) {
        true => Err(fdo::Error::AccessDenied(
            commands::NOT_FROM_A_COMMAND.into(),
        )),
        false => Ok(()),
    }
}

/// The process that sent a call.
async fn peer(header: &Header<'_>, connection: &zbus::Connection) -> fdo::Result<Peer> {
    let sender = header
        .sender()
        .ok_or_else(|| fdo::Error::Failed("a call without a sender".into()))?;
    let bus = fdo::DBusProxy::new(connection).await?;
    let pid = bus
        .get_connection_unix_process_id(sender.clone().into())
        .await?;
    Ok(Peer {
        pid,
        exe: fs::read_link(Path::new("/proc").join(pid.to_string()).join("exe")).ok(),
    })
}

/// Whether the process `pid` is the one that shows the cards: the shell that the user's systemd runs. In a test it is
/// the test itself, as there is no systemd on its bus.
async fn answers(pid: u32, connection: &zbus::Connection) -> bool {
    if cfg!(test) {
        return pid == std::process::id();
    }
    matches!(pictures::is_shell(pid, connection).await, Ok(true))
}

/// As [`peer`], but only the shell: the process that has its name on the bus. By the process, since
/// the shell calls from connections of their own.
async fn shell(header: &Header<'_>, connection: &zbus::Connection) -> fdo::Result<Peer> {
    let peer = peer(header, connection).await?;
    let bus = fdo::DBusProxy::new(connection).await?;
    let name = BusName::try_from(SHELL_CLASS).map_err(zbus::Error::from)?;
    let shell = bus.get_connection_unix_process_id(name).await.ok();
    if shell == Some(peer.pid) {
        Ok(peer)
    } else {
        Err(fdo::Error::AccessDenied(
            "only the shell can do this".into(),
        ))
    }
}

/// The oldest of the `approvals`, as `Approvals` has them, that is no practice: one of those has
/// nobody waiting for it.
fn first_real(approvals: &str) -> Option<Value> {
    let waiting: Vec<Value> = serde_json::from_str(approvals).ok()?;
    waiting.into_iter().find(|a| a["practice"] != json!(true))
}

/// The model server's address, as the agent reads it without a model list: `SKYARCH_MODEL_URL`,
/// by default a llama-server on this machine.
fn model_server() -> String {
    std::env::var("SKYARCH_MODEL_URL").unwrap_or_else(|_| "http://127.0.0.1:8080".into())
}

/// The host in a URL: `api.anthropic.com` in `https://api.anthropic.com/v1`.
fn host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split('/').next().unwrap_or_default().to_string()
}

/// What the bus says about models.
#[derive(Debug, Clone, Default, PartialEq)]
struct ModelState {
    model: String,
    server: String,
    active: String,
    models: Vec<(String, String, bool, bool)>,
}

/// Which of the model properties changed.
#[derive(Debug, Default)]
struct Changed {
    model: bool,
    server: bool,
    active: bool,
    models: bool,
}

impl ModelState {
    /// The model list and the choice; with `probe`, whether the chosen model's server answers
    /// (`model` is empty when it doesn't). A hosted server that takes a key isn't probed: that
    /// would send the key every few seconds.
    fn read(probe: bool) -> ModelState {
        let listed = Paths::user().and_then(|paths| {
            let catalog = skyarch_models::Catalog::load(&paths)?;
            let entries = skyarch_models::list(&paths, &catalog)?;
            Ok((entries, skyarch_models::chosen(&paths)?))
        });
        let (entries, choice) = match listed {
            Ok(listed) => listed,
            Err(e) => {
                eprintln!("skyarchd: the model list: {e}");
                (Vec::new(), None)
            }
        };
        let models = entries
            .into_iter()
            .map(|e| (e.name, e.server, e.remote, e.vision == Some(true)))
            .collect();
        let Some(choice) = choice else {
            // No list: the server at SKYARCH_MODEL_URL, as before there was one.
            let server = model_server();
            let named = std::env::var("SKYARCH_MODEL").ok();
            let model = if probe {
                match ChatClient::discover(&server) {
                    Ok(client) => named.unwrap_or_else(|| client.profile().model.clone()),
                    Err(_) => String::new(),
                }
            } else {
                named.unwrap_or_default()
            };
            return ModelState {
                model,
                server,
                active: String::new(),
                models,
            };
        };
        let answers = !probe
            || choice.server.key
            || skyarch_models::available(&choice.server).is_ok()
            || (choice.server.id == skyarch_models::LOCAL && start_local());
        ModelState {
            model: if answers { choice.model } else { String::new() },
            server: choice.server.url,
            active: choice.name,
            models,
        }
    }
}

/// Starts the local model server, saying why not if it can't. It takes a moment to answer, so
/// this returns false: the next check sees it.
fn start_local() -> bool {
    if !crate::llama::is_here() {
        return false;
    }
    if let Err(e) = skyarch_models::start_local_server() {
        eprintln!("skyarchd: could not start the local model server: {e}");
    }
    false
}

impl Shown {
    fn new() -> Shown {
        Shown {
            state: "idle".into(),
            goal: String::new(),
            now: (String::from("idle"), String::new()),
            approval: String::new(),
            approvals: "[]".into(),
            questions: Vec::new(),
            model: String::new(),
            model_server: model_server(),
            active_model: String::new(),
            models: Vec::new(),
            chats: "[]".into(),
        }
    }

    /// Works out `State` and `Goal`: what the agent does now, but while an action waits for
    /// approval, or a question for its answer, that, whatever other requests do. Says which of the two changed.
    fn settle_state(&mut self) -> (bool, bool) {
        let waiting = first_real(&self.approvals).or_else(|| self.questions.first().cloned());
        let (state, goal) = match &waiting {
            Some(first) => (
                "waiting",
                first["goal"].as_str().unwrap_or(self.now.1.as_str()),
            ),
            None => (self.now.0.as_str(), self.now.1.as_str()),
        };
        let changed = (self.state != state, self.goal != goal);
        (self.state, self.goal) = (state.to_owned(), goal.to_owned());
        changed
    }

    /// Takes in `state`; says which properties changed.
    fn apply(&mut self, state: &ModelState) -> Changed {
        let changed = Changed {
            model: self.model != state.model,
            server: self.model_server != state.server,
            active: self.active_model != state.active,
            models: self.models != state.models,
        };
        self.model.clone_from(&state.model);
        self.model_server.clone_from(&state.server);
        self.active_model.clone_from(&state.active);
        self.models.clone_from(&state.models);
        changed
    }
}

impl Agent1 {
    /// What the properties say, for a moment: not to be held while anything is told or waited for.
    fn shown(&self) -> MutexGuard<'_, Shown> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn notify_state(
        &self,
        (state, goal): (bool, bool),
        emitter: &SignalEmitter<'_>,
    ) -> zbus::Result<()> {
        if state {
            self.state_changed(emitter).await?;
        }
        if goal {
            self.goal_changed(emitter).await?;
        }
        Ok(())
    }

    /// Announces the properties that changed.
    async fn notify(&self, changed: &Changed, emitter: &SignalEmitter<'_>) -> zbus::Result<()> {
        if changed.model {
            self.model_changed(emitter).await?;
        }
        if changed.server {
            self.model_server_changed(emitter).await?;
        }
        if changed.active {
            self.active_model_changed(emitter).await?;
        }
        if changed.models {
            self.models_changed(emitter).await?;
        }
        Ok(())
    }
}

/// Keeps the model properties up to date: the list, the choice, and whether its server answers.
fn watch_model(connection: &Connection) {
    loop {
        // Asking the server takes a while, and nobody who chooses meanwhile waits for that.
        let asked = ModelState::read(true);
        let same = tell_models(connection, |now, _| {
            let same = (&asked.active, &asked.server) == (&now.active, &now.server);
            if same {
                now.model.clone_from(&asked.model);
            }
            same
        });
        if same == Some(false) {
            // Another was chosen meanwhile: whether that one answers is asked at once.
            continue;
        }
        // The choice of agent may have changed too (`skyarch agent use`, `skyarch agent off`).
        harness::end_turned_off();
        agents::publish(connection, None);
        std::thread::sleep(MODEL_CHECK);
    }
}

/// Tells the bus the model list and choice, without asking the server whether it answers: after the
/// list changed. On a thread of its own, as methods ask for it.
/// The agents as `Agents1` tells them.
pub fn agents_told(connection: &Connection) -> zbus::Result<serde_json::Value> {
    let object = connection
        .object_server()
        .interface::<_, agents::Agents1>(agents::PATH)?;
    let told = object.get().told();
    Ok(serde_json::from_str(&told).unwrap_or_default())
}

/// What the agents use was changed: the bus is told, and with it every page that shows it.
pub fn models_changed(connection: &Connection) {
    refresh_models(connection.clone());
    agents::publish(connection, None);
}

/// Has every agent asked again which models it has.
pub fn agents_asked(connection: &Connection) {
    agents::refresh(connection.clone());
}

fn refresh_models(connection: Connection) {
    let refreshes = std::thread::Builder::new()
        .name("models".into())
        .spawn(move || {
            tell_models(&connection, |now, shown| {
                // Whether the server answers is the watcher's to say: keep what it last found.
                if (&shown.active_model, &shown.model_server) == (&now.active, &now.server) {
                    now.model.clone_from(&shown.model);
                }
            });
            // The agents' list has skyarch's models too.
            agents::publish(&connection, None);
        });
    if let Err(e) = refreshes {
        eprintln!("skyarchd: could not tell the bus the models: {e}");
    }
}

/// Reads the model list and choice and tells the bus, one at a time: of two at once, the last told
/// is the last read. `finish` has what was read and what is shown, and says which model answers.
/// None if the bus can't be told.
fn tell_models<T>(
    connection: &Connection,
    finish: impl FnOnce(&mut ModelState, &Shown) -> T,
) -> Option<T> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let outcome = (|| -> zbus::Result<T> {
        let agent = connection.object_server().interface::<_, Agent1>(PATH)?;
        let object = agent.get();
        let mut now = ModelState::read(false);
        let (finished, changed) = {
            let mut shown = object.shown();
            let finished = finish(&mut now, &shown);
            (finished, shown.apply(&now))
        };
        zbus::block_on(object.notify(&changed, agent.signal_emitter()))?;
        Ok(finished)
    })();
    outcome
        .inspect_err(|e| eprintln!("skyarchd: could not tell the bus the model: {e}"))
        .ok()
}

impl Agent1 {
    /// Queues a request in words for the desktop thread, numbered now.
    fn queue(
        &self,
        request: &str,
        chat: Option<&str>,
        choice: Option<Result<ChatChoice, String>>,
        peer: Peer,
    ) -> fdo::Result<u32> {
        let request = request.trim();
        if request.is_empty() {
            return Err(fdo::Error::InvalidArgs("the request is empty".into()));
        }
        if request.len() > MAX_REQUEST {
            return Err(fdo::Error::InvalidArgs("the request is too long".into()));
        }
        let asked = numbers::next();
        // Before anybody is told the number: a stop may come at once.
        self.running.queue(asked);
        if let Some(chat) = chat {
            self.running.messages.begins(asked, chat, &choice);
        }
        let chat = chat.map(str::to_owned);
        let job = Job::in_words(asked, request.to_owned(), peer, chat, choice);
        let sent = self.jobs.lock().is_ok_and(|jobs| jobs.send(job).is_ok());
        if !sent {
            self.running.drop_queued(asked);
            self.running.messages.over(asked);
            return Err(fdo::Error::Failed("the daemon is stopping".into()));
        }
        Ok(asked)
    }
}

/// Checks the name of a chat of the shell's, and what is to answer in it from now on.
fn chat_choice<'a>(
    chat: &'a str,
    agent: &str,
    model: &str,
    effort: &str,
) -> fdo::Result<(&'a str, Result<ChatChoice, String>)> {
    let chat = chat.trim();
    if chat.is_empty() || chat.len() > MAX_CHAT {
        return Err(fdo::Error::InvalidArgs(format!(
            "the chat's name is 1 to {MAX_CHAT} bytes"
        )));
    }
    let choice = harness::choose_for_chat(chat, agent.trim(), model, effort)
        .map_err(fdo::Error::InvalidArgs)?;
    Ok((chat, choice))
}

impl Status {
    /// Takes the name on the session bus and serves the object, idle. Requests asked over the
    /// bus go to `jobs`.
    pub fn start(
        jobs: Sender<Job>,
        waiting: Approvals,
        questions: Questions,
        running: Arc<Chats>,
        displays: Arc<Displays>,
        night: Night,
        locked: Locked,
    ) -> zbus::Result<Status> {
        let voice = Paths::user()
            .map(|paths| voice::Voice1::new(paths, jobs.clone(), running.clone(), waiting.clone()))
            .map_err(|e| zbus::Error::Failure(e.to_string()))?;
        let start_voice = voice.starter();
        let heard = voice.voice();
        heard.asks_with(questions.clone());
        let agent = Agent1 {
            shown: Mutex::new(Shown::new()),
            jobs: Mutex::new(jobs.clone()),
            waiting: waiting.clone(),
            questions: questions.clone(),
            running: running.clone(),
            voice: heard.clone(),
            locked: locked.clone(),
            keys: Keys::default(),
        };
        let connection = Builder::session()?
            .name(NAME)?
            .serve_at(PATH, agent)?
            .serve_at(
                questions::PATH,
                questions::Questions1::new(questions.clone(), locked),
            )?
            .serve_at(
                messages::PATH,
                messages::Messages1::new(jobs.clone(), running.clone()),
            )?
            .serve_at(models::PATH, models::Models1::default())?
            .serve_at(agents::PATH, agents::Agents1::new())?
            .serve_at(usage::PATH, usage::AgentUsage1::new())?
            .serve_at(settings::PATH, settings::Settings1::new(jobs.clone()))?
            .serve_at(skills::PATH, skills::Skills1::new(jobs))?
            .serve_at(voice::PATH, voice)?
            .serve_at(load::PATH, load::Load1::new(heard.clone()))?
            .serve_at(graphics::PATH, graphics::Graphics1::default())?
            .serve_at(coders::PATH, coders::CodingAgents1::default())?
            .serve_at(
                desktop::PATH,
                desktop::Desktop1::new(displays.clone(), night),
            )?
            .build()?;
        let heard_by = heard.clone();
        let chats = Arc::downgrade(&running);
        running.messages.when_spoken(Box::new(move |request| {
            heard_by.goes_on(request);
            if let Some(chats) = chats.upgrade().filter(|_| heard_by.will_say(request)) {
                chats.read_aloud(request);
            }
        }));
        messages::tell(connection.clone(), &running)
            .map_err(|e| zbus::Error::Failure(e.to_string()))?;
        start_voice(&connection);
        displays.tell(desktop::tell(&connection));
        let watched = connection.clone();
        std::thread::Builder::new()
            .name("model".into())
            .spawn(move || watch_model(&watched))
            .map_err(|e| zbus::Error::Failure(e.to_string()))?;
        // What each agent offers, asked once at start: it takes a few seconds.
        agents::refresh(connection.clone());
        Ok(Status::of(connection, &waiting, &questions, heard))
    }

    /// Of the `connection` that serves the object; tells it, and who speaks, of every change of the
    /// approvals `waiting`, and it of the `questions`.
    fn of(
        connection: Connection,
        waiting: &Approvals,
        questions: &Questions,
        voice: Arc<Voice>,
    ) -> Status {
        let status = Status { connection, voice };
        let told = status.clone();
        waiting.tell(Box::new(move |list| {
            if let Err(e) = told.try_approvals(list) {
                eprintln!("skyarchd: could not tell the bus the approvals: {e}");
            }
            told.voice.approvals(list);
        }));
        let told = status.clone();
        questions.tell(Box::new(move |list| {
            if let Err(e) = told.try_questions(list) {
                eprintln!("skyarchd: could not tell the bus the agent's questions: {e}");
            }
            told.voice.asked(list);
        }));
        status
    }

    /// Talking with the agent, for the talk key.
    pub fn voice(&self) -> &Arc<Voice> {
        &self.voice
    }

    /// The connection, for what tells the bus something of its own.
    pub fn connection(&self) -> Connection {
        self.connection.clone()
    }

    /// Tells the approvals waiting, and that the agent waits while there are any.
    fn try_approvals(&self, list: &[Value]) -> zbus::Result<()> {
        let agent = self.agent()?;
        let a = agent.get();
        let changed = {
            let mut shown = a.shown();
            shown.approval = list.first().map(Value::to_string).unwrap_or_default();
            shown.approvals = json!(list).to_string();
            shown.settle_state()
        };
        let emitter = agent.signal_emitter();
        zbus::block_on(async {
            a.approval_changed(emitter).await?;
            a.approvals_changed(emitter).await?;
            a.notify_state(changed, emitter).await
        })
    }

    /// Tells the questions waiting, and that the agent waits while there are any.
    fn try_questions(&self, list: &[Value]) -> zbus::Result<()> {
        questions::publish(&self.connection, list)?;
        let agent = self.agent()?;
        let a = agent.get();
        let changed = {
            let mut shown = a.shown();
            shown.questions = list.to_vec();
            shown.settle_state()
        };
        zbus::block_on(a.notify_state(changed, agent.signal_emitter()))
    }

    /// Sets the state and goal, and announces the change.
    pub fn set(&self, state: &str, goal: &str) {
        if let Err(e) = self.try_set(state, goal) {
            eprintln!("skyarchd: could not update the bus status: {e}");
        }
    }

    /// What tells the bus of a changed setting (`Settings1`'s `Changed`), for the settings.
    pub fn setting_changed(&self) -> crate::settings::Tell {
        let connection = self.connection.clone();
        Box::new(move |setting, value| {
            let outcome = connection
                .object_server()
                .interface::<_, settings::Settings1>(settings::PATH)
                .and_then(|i| {
                    zbus::block_on(settings::Settings1::changed(
                        i.signal_emitter(),
                        setting,
                        value,
                    ))
                });
            if let Err(e) = outcome {
                eprintln!("skyarchd: could not tell the bus of a setting: {e}");
            }
        })
    }

    /// What tells the bus where the agent acts, for the desktop. Whoever acts doesn't wait for the bus.
    pub fn pointed(&self) -> pointed::Tell {
        let (sender, places) = mpsc::channel::<Option<(u32, Pointed)>>();
        let status = self.clone();
        let tell = move || {
            for told in places {
                let (id, place) = match told {
                    Some((id, place)) => (id, json!(place).to_string()),
                    None => (0, String::new()),
                };
                status.emit(|emitter| async move { Agent1::pointed(&emitter, id, &place).await });
            }
        };
        if let Err(e) = thread::Builder::new().name("pointed".into()).spawn(tell) {
            eprintln!("skyarchd: the agent's pointer isn't shown: {e}");
        }
        Box::new(move |told| {
            // Without the thread nobody hears it.
            let _ = sender.send(told);
        })
    }

    /// Tells the chats, as JSON.
    pub fn chats_changed(&self, json: &str) {
        let outcome = self.agent().and_then(|agent| {
            let object = agent.get();
            object.shown().chats = json.to_owned();
            zbus::block_on(object.chats_changed(agent.signal_emitter()))
        });
        if let Err(e) = outcome {
            eprintln!("skyarchd: could not tell the bus the chats: {e}");
        }
    }

    /// Announces that request `id` started.
    pub fn started(&self, id: u32, request: &str, actor: &str) {
        self.emit(|emitter| async move { Agent1::started(&emitter, id, request, actor).await });
    }

    /// Announces a step of request `id`. Its words are for showing: what no line breaks in is written
    /// out in them. An answer stays as it is, since it can be copied where it's shown.
    pub fn step(&self, id: u32, step: &Value) {
        let mut step = step.clone();
        if let Some(said) = step["said"].as_str().map(settled::breakable) {
            step["said"] = said.into();
        }
        let step = step.to_string();
        self.emit(|emitter| async move { Agent1::step(&emitter, id, &step).await });
    }

    /// Announces that request `id` is done.
    pub fn finished(&self, id: u32, outcome: &Result<Value, Stopped>) {
        let (state, ok, result) = match outcome {
            Ok(value) => (State::Done, true, value.to_string()),
            Err(stopped) => (stopped.state, false, stopped.why.clone()),
        };
        let state = json!(state);
        let state = state.as_str().unwrap_or_default();
        self.emit(|emitter| async move { Agent1::ended(&emitter, id, state).await });
        self.emit(|emitter| async move { Agent1::finished(&emitter, id, ok, &result).await });
    }

    fn emit<F, Fut>(&self, signal: F)
    where
        F: FnOnce(SignalEmitter<'static>) -> Fut,
        Fut: Future<Output = zbus::Result<()>>,
    {
        let outcome = self
            .agent()
            .and_then(|agent| zbus::block_on(signal(agent.signal_emitter().clone())));
        if let Err(e) = outcome {
            eprintln!("skyarchd: could not tell the bus: {e}");
        }
    }

    fn agent(&self) -> zbus::Result<InterfaceRef<Agent1>> {
        self.connection.object_server().interface::<_, Agent1>(PATH)
    }

    fn try_set(&self, state: &str, goal: &str) -> zbus::Result<()> {
        let agent = self.agent()?;
        let object = agent.get();
        let changed = {
            let mut shown = object.shown();
            shown.now = (state.to_owned(), goal.to_owned());
            shown.settle_state()
        };
        zbus::block_on(object.notify_state(changed, agent.signal_emitter()))
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixStream;
    use std::process::{Child, Command, Stdio};

    use zbus::blocking::{MessageIterator, Proxy};

    use super::*;

    /// Longer than anything here takes, unless it hangs.
    const HANGS: Duration = Duration::from_secs(20);

    /// A session bus of the test's own.
    struct Bus(Child, String);

    impl Bus {
        fn new() -> Option<Bus> {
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

        fn connect<'a>(&'a self, name: &'a str) -> Builder<'a> {
            Builder::address(&*self.1)
                .and_then(|bus| bus.name(name))
                .unwrap()
                .method_timeout(HANGS)
        }
    }

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// The object without anything behind it, its approvals and its voice.
    fn agent() -> (Agent1, Approvals, Arc<Voice>) {
        // Nothing of it is on the disk: the folder is never made.
        let folder = std::env::temp_dir().join(format!("skyarch-bus-{}", std::process::id()));
        let voice = Arc::new(Voice::new(Paths::under(&folder), None, |_| ()));
        let running = Arc::<Chats>::default();
        let waiting = Approvals::new(running.clone());
        let agent = Agent1 {
            shown: Mutex::new(Shown::new()),
            jobs: Mutex::new(mpsc::channel().0),
            waiting: waiting.clone(),
            questions: Questions::new(running.clone()),
            running,
            voice: voice.clone(),
            locked: Locked::default(),
            // The tests start dbus-send.
            keys: Keys {
                compositor: Some(std::process::id()),
                program: fs::canonicalize("/usr/bin/dbus-send").ok(),
            },
        };
        (agent, waiting, voice)
    }

    /// What a program that the agent started asks for isn't done: this process is the daemon, and `busctl` its
    /// child. (Nothing is there under these names, were one done after all.)
    #[test]
    fn what_only_the_person_changes_isnt_changed_for_what_the_agent_started() {
        let Some(bus) = Bus::new() else {
            let needed = std::env::var_os("SKYARCH_TEST_DBUS").is_some();
            assert!(!needed, "this test needs dbus-daemon");
            eprintln!("skipped: there is no dbus-daemon here");
            return;
        };
        let daemon = bus
            .connect(NAME)
            .serve_at(PATH, agent().0)
            .and_then(|bus| bus.serve_at(models::PATH, models::Models1::default()))
            .and_then(|bus| bus.serve_at(agents::PATH, agents::Agents1::default()))
            .and_then(|bus| {
                let jobs = mpsc::channel().0;
                bus.serve_at(skills::PATH, skills::Skills1::new(jobs))
            })
            .and_then(|bus| bus.serve_at(graphics::PATH, graphics::Graphics1::default()))
            .unwrap()
            .build()
            .unwrap();
        for (path, interface, call) in [
            (PATH, NAME, "SetModel s nobody/x"),
            (PATH, NAME, "AskIn sssss chat words pi nobody/x high"),
            (models::PATH, models::INTERFACE, "Pull ss x x"),
            (models::PATH, models::INTERFACE, "Cancel u 99"),
            (models::PATH, models::INTERFACE, "Import ss /none x"),
            (models::PATH, models::INTERFACE, "Remove s nobody/x"),
            (models::PATH, models::INTERFACE, "Forget s nobody"),
            (models::PATH, models::INTERFACE, "Rest s nobody"),
            (models::PATH, models::INTERFACE, "StopProgram"),
            (models::PATH, models::INTERFACE, "RemoveProgram"),
            (models::PATH, models::INTERFACE, "InstallProgram"),
            (
                models::PATH,
                models::INTERFACE,
                "SetUp sssssb nobody x x openai x false",
            ),
            (models::PATH, models::INTERFACE, "Refresh"),
            (models::PATH, models::INTERFACE, "AddHosted st nobody/x 0"),
            (models::PATH, models::INTERFACE, "Offered s nobody"),
            (models::PATH, models::INTERFACE, "SetKey sss nobody x x"),
            (models::PATH, models::INTERFACE, "Confirm ss nobody x"),
            (models::PATH, models::INTERFACE, "Forget s nobody"),
            (agents::PATH, agents::INTERFACE, "SetDefaultAgent s nobody"),
            (
                agents::PATH,
                agents::INTERFACE,
                "SetAgentDefaults sss nobody x x",
            ),
            (
                agents::PATH,
                agents::INTERFACE,
                "SetChatChoice ssss x nobody x x",
            ),
            (
                agents::PATH,
                agents::INTERFACE,
                "ShareInTerminal sb nobody true",
            ),
            (
                agents::PATH,
                agents::INTERFACE,
                "SetDeveloper sb nobody true",
            ),
            (agents::PATH, agents::INTERFACE, "Install s nobody"),
            (agents::PATH, agents::INTERFACE, "SignIn s nobody"),
            (agents::PATH, agents::INTERFACE, "SignOut ss nobody x"),
            (agents::PATH, agents::INTERFACE, "AddProvider sss x x x"),
            (skills::PATH, skills::INTERFACE, "Turn sb nobody true"),
            (graphics::PATH, graphics::INTERFACE, "InstallDriver"),
            (graphics::PATH, graphics::INTERFACE, "StopDriver"),
        ] {
            let Ok(asked) = Command::new("busctl")
                .arg(format!("--address={}", bus.1))
                .args(["call", NAME, path, interface])
                .args(call.split(' '))
                .output()
            else {
                eprintln!("skipped: there is no busctl here");
                return;
            };
            let said = String::from_utf8_lossy(&asked.stderr);
            assert!(said.contains("Access denied"), "{call}: {said}");
        }
        // One that nobody started any more, as an app the compositor opened: it is refused what only the settings may.
        let folder = tempfile::tempdir().unwrap();
        for (at, (call, refused)) in [
            ("Forget s nobody", true),
            ("Confirm ss nobody x", true),
            ("SetKey sss nobody x x", true),
            ("Cancel u 99", false),
        ]
        .into_iter()
        .enumerate()
        {
            let (part, whole) = (
                folder.path().join("part"),
                folder.path().join(at.to_string()),
            );
            let left = format!(
                "(sleep 0.2; busctl --address={} call {NAME} {} {} {call} >{part} 2>&1; mv {part} {whole}) &",
                bus.1,
                models::PATH,
                models::INTERFACE,
                part = part.display(),
                whole = whole.display(),
            );
            let started = Command::new("setsid").args(["sh", "-c", &left]).status();
            assert!(started.unwrap().success());
            let since = Instant::now();
            while !whole.exists() {
                assert!(since.elapsed() < Duration::from_secs(20), "{call}");
                std::thread::sleep(Duration::from_millis(20));
            }
            let said = std::fs::read_to_string(&whole).unwrap();
            assert_eq!(said.contains("Access denied"), refused, "{call}: {said}");
        }
        // Any other program is the person's.
        let settings = bus.connect("ai.skyarch.Settings").build().unwrap();
        let models = Proxy::new(&settings, NAME, models::PATH, models::INTERFACE).unwrap();
        let none = models.call::<_, _, ()>("Cancel", &99u32).unwrap_err();
        assert!(!none.to_string().contains("only the person"), "{none}");
        drop(daemon);
    }

    #[test]
    fn a_card_to_practise_on_comes_and_the_bus_answers_meanwhile() {
        let Some(bus) = Bus::new() else {
            // Set where the tests have to be complete: by `cargo xtask ci` and the package's check().
            let needed = std::env::var_os("SKYARCH_TEST_DBUS").is_some();
            assert!(!needed, "this test needs dbus-daemon");
            eprintln!("skipped: there is no dbus-daemon here");
            return;
        };
        let (agent, waiting, voice) = agent();
        let daemon = bus.connect(NAME).serve_at(PATH, agent).unwrap();
        let _status = Status::of(
            daemon.build().unwrap(),
            &waiting,
            &Questions::new(Arc::default()),
            voice,
        );
        // Only the shell practises. That is no word for the person: it has the bus's name for it.
        let nobody = bus.connect("ai.skyarch.Nobody").build().unwrap();
        let nobody = Proxy::new(&nobody, NAME, PATH, NAME).unwrap();
        let refused = nobody.call::<_, _, u32>("Practice", &()).unwrap_err();
        let zbus::Error::MethodError(name, ..) = refused else {
            panic!("{refused}");
        };
        assert_eq!(name.as_str(), "org.freedesktop.DBus.Error.AccessDenied");
        let shell = bus.connect(SHELL_CLASS).build().unwrap();
        let agent = Proxy::new(&shell, NAME, PATH, NAME).unwrap();
        let mut practised = agent.receive_signal("Practised").unwrap();
        // It hung each time; more than once in case that takes luck.
        for (approve, answer) in [(false, "denied"), (true, "approved"), (false, "denied")] {
            let id: u32 = agent.call("Practice", &()).unwrap();
            // It's told by another thread, so in a moment.
            let since = Instant::now();
            let card = loop {
                let list: String = shell
                    .call_method(
                        Some(NAME),
                        PATH,
                        Some("org.freedesktop.DBus.Properties"),
                        "Get",
                        &(NAME, "Approvals"),
                    )
                    .unwrap()
                    .body()
                    .deserialize::<zbus::zvariant::OwnedValue>()
                    .unwrap()
                    .try_into()
                    .unwrap();
                let list: Vec<Value> = serde_json::from_str(&list).unwrap();
                if let Some(card) = list.into_iter().next() {
                    break card;
                }
                assert!(since.elapsed() < HANGS, "no card came");
                std::thread::sleep(Duration::from_millis(10));
            };
            assert_eq!(card["id"], id);
            assert_eq!(card["practice"], true);
            // Meanwhile.
            let stop = agent.call::<_, _, ()>("Stop", &7u32).unwrap_err();
            assert!(stop.to_string().contains("no request 7 is running"));
            let again = agent.call::<_, _, u32>("Practice", &()).unwrap_err();
            let zbus::Error::MethodError(name, Some(why), _) = again else {
                panic!("{again}");
            };
            // The shell shows what comes under this name.
            assert_eq!(name.as_str(), PRACTICE_ERROR);
            assert!(why.contains("another approval waits"), "{why}");
            agent
                .call::<_, _, ()>("Decide", &(id, approve, "key"))
                .unwrap();
            let over = practised.next().unwrap();
            assert_eq!(
                over.body().deserialize::<(u32, String)>().unwrap(),
                (id, answer.to_owned())
            );
        }
    }

    #[test]
    fn a_yes_comes_from_the_shell_and_no_other_program() {
        let Some(bus) = Bus::new() else {
            let needed = std::env::var_os("SKYARCH_TEST_DBUS").is_some();
            assert!(!needed, "this test needs dbus-daemon");
            return;
        };
        let (agent, waiting, voice) = agent();
        let daemon = bus.connect(NAME).serve_at(PATH, agent).unwrap();
        let _status = Status::of(
            daemon.build().unwrap(),
            &waiting,
            &Questions::new(Arc::default()),
            voice,
        );
        let send = |method: &str, arguments: &[&str]| {
            let mut command = Command::new("dbus-send");
            command
                .arg(format!("--bus={}", bus.1))
                .args(["--print-reply", &format!("--dest={NAME}"), PATH])
                .arg(format!("{NAME}.{method}"))
                .args(arguments);
            command
        };
        let shell = bus.connect(SHELL_CLASS).build().unwrap();
        let agent = Proxy::new(&shell, NAME, PATH, NAME).unwrap();
        let mut practised = agent.receive_signal("Practised").unwrap();
        for (approve, taken) in [("true", false), ("false", true)] {
            let id: u32 = agent.call("Practice", &()).unwrap();
            let id = format!("uint32:{id}");
            let approve = format!("boolean:{approve}");
            // Any other program that finds the bus.
            let said = send("Decide", &[&id, &approve, "string:key"])
                .output()
                .unwrap();
            assert_eq!(said.status.success(), taken, "{said:?}");
            if !taken {
                let refused = String::from_utf8_lossy(&said.stderr);
                assert!(refused.contains("only the running shell"), "{refused}");
                let id: u32 = id.trim_start_matches("uint32:").parse().unwrap();
                agent
                    .call::<_, _, ()>("Decide", &(id, true, "key"))
                    .unwrap();
            }
            practised.next().unwrap();
        }
        // The key: from the program that the compositor started, which here are dbus-send and this test.
        let mut pressed = agent.receive_signal("Pressed").unwrap();
        let far = format!("uint64:{}", u64::MAX);
        let said = send("Press", &["boolean:true", &far]).output().unwrap();
        assert!(String::from_utf8_lossy(&said.stderr).contains("still to come"));
        // Not by way of another program, which has been let go of or not.
        let words = send("Press", &["boolean:true", "uint64:1"]);
        let words: Vec<_> = words.get_args().map(|a| a.to_string_lossy()).collect();
        let words = format!("dbus-send '{}'", words.join("' '"));
        let by_another = |script: String| {
            let said = Command::new("sh").args(["-c", &script]).output().unwrap();
            assert!(!said.status.success(), "{said:?}");
        };
        by_another(format!("{words}; exit $?"));
        by_another(format!("(sleep 0.3; {words}; echo $? >&2) | cat; false"));
        // When it was pressed is what the kernel says, whatever the caller does.
        let said = send("Press", &["boolean:true", "uint64:77"])
            .output()
            .unwrap();
        assert!(said.status.success(), "{said:?}");
        let told = pressed.next().unwrap();
        let (approve, at) = told.body().deserialize::<(bool, u64)>().unwrap();
        let up = fs::read_to_string("/proc/uptime").unwrap();
        let up: f64 = up.split(' ').next().unwrap().parse().unwrap();
        let ago = up * 1000.0 - at as f64;
        assert!(approve && (-50.0..60_000.0).contains(&ago), "{ago}");
    }

    #[test]
    fn a_key_is_the_shells_program_started_by_the_compositor() {
        let own = std::process::id();
        let mut child = Command::new("sleep").arg("5").spawn().unwrap();
        let exe = fs::canonicalize("/usr/bin/sleep").ok();
        let peer = |pid, exe: &Option<PathBuf>| Peer {
            pid,
            exe: exe.clone(),
        };
        let keys = |compositor, program: &Option<PathBuf>| Keys {
            compositor: Some(compositor),
            program: program.clone(),
        };
        // Until it is what it was started as.
        while fs::read_link(format!("/proc/{}/exe", child.id())).ok() != exe {
            std::thread::sleep(Duration::from_millis(5));
        }
        let its = peer(child.id(), &exe);
        assert!(keys(own, &exe).pressed(&its, 0).is_ok());
        assert!(keys(own, &exe).pressed(&its, u64::MAX).is_err());
        assert!(keys(1, &exe).pressed(&its, 0).is_err());
        assert!(
            keys(own, &Some("/usr/bin/skyarch-shell".into()))
                .pressed(&its, 0)
                .is_err()
        );
        assert!(
            keys(own, &None)
                .pressed(&peer(child.id(), &None), 0)
                .is_err()
        );
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn nobody_who_tells_the_bus_waits_for_a_method_that_runs() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (agent, waiting, voice) = agent();
        let serving = std::thread::spawn(move || {
            Builder::async_io_unix_stream(ours)
                .server(zbus::Guid::generate())
                .and_then(|peer| peer.p2p().serve_at(PATH, agent))
                .and_then(|peer| peer.serve_at(usage::PATH, usage::AgentUsage1::new()))
                .and_then(Builder::build)
                .unwrap()
        });
        let shell = Builder::async_io_unix_stream(theirs).p2p().build().unwrap();
        let connection = serving.join().unwrap();
        let mut heard = MessageIterator::from(&shell);
        let status = Status::of(
            connection.clone(),
            &waiting,
            &Questions::new(Arc::default()),
            voice,
        );
        // As a method does while it runs.
        let agent = status.agent().unwrap();
        let running = agent.get();
        let (done, told) = mpsc::channel();
        std::thread::spawn(move || {
            status.set("acting", "tidy up");
            status.chats_changed("[1]");
            status.try_approvals(&[json!({ "id": 1 })]).unwrap();
            tell_models(&connection, |now, _| *now = ModelState::default());
            let object = connection.object_server();
            let object = object.interface::<_, usage::AgentUsage1>(usage::PATH);
            let object = object.unwrap();
            let _running = object.get();
            usage::publish(&connection, "[2]".into(), "{}".into());
            done.send(()).unwrap();
        });
        assert_eq!(told.recv_timeout(HANGS), Ok(()), "it waits for the method");
        assert_eq!(running.state(), "waiting");
        assert_eq!(running.chats(), "[1]");
        let first = heard.next().unwrap().unwrap();
        assert_eq!(
            first.header().member().unwrap().as_str(),
            "PropertiesChanged"
        );
    }

    #[test]
    fn a_question_keeps_the_agent_waiting_and_only_the_shell_answers_it() {
        let (agent, _, voice) = agent();
        {
            let mut shown = agent.shown();
            shown.now = ("acting".into(), "another".into());
            shown.questions = vec![json!({ "id": 3, "goal": "make a poster" })];
            assert_eq!(shown.settle_state(), (true, true));
            assert_eq!((&*shown.state, &*shown.goal), ("waiting", "make a poster"));
            shown.questions.clear();
            shown.settle_state();
            assert_eq!(shown.state, "acting");
        }
        let Some(bus) = Bus::new() else {
            let needed = std::env::var_os("SKYARCH_TEST_DBUS").is_some();
            assert!(!needed, "this test needs dbus-daemon");
            return;
        };
        let running = Arc::<Chats>::default();
        running.begin(1, Some("a"), (1, "1"), "make a poster");
        let asking = Questions::new(running);
        let served = questions::Questions1::new(asking.clone(), Locked::default());
        let daemon = bus.connect(NAME).serve_at(PATH, agent).unwrap();
        let daemon = daemon.serve_at(questions::PATH, served).unwrap();
        let _status = Status::of(
            daemon.build().unwrap(),
            &Approvals::new(Arc::default()),
            &asking,
            voice,
        );
        let asks = asking.clone();
        let waits = std::thread::spawn(move || {
            let question = skyarch_tools::control::Question {
                question: "Which?".into(),
                text: true,
                ..Default::default()
            };
            asks.ask(1, &[question], &|| false)
        });
        // Even what has the shell's name on the bus: the agent could take that in a terminal.
        let other = bus.connect(SHELL_CLASS).build().unwrap();
        let object = "ai.skyarch.Questions1";
        let proxy = Proxy::new(&other, NAME, questions::PATH, object).unwrap();
        let since = Instant::now();
        let id = loop {
            let asked: String = proxy.get_property("Asked").unwrap();
            let asked: Vec<Value> = serde_json::from_str(&asked).unwrap();
            if let Some(card) = asked.first() {
                break card["id"].as_u64().unwrap() as u32;
            }
            assert!(since.elapsed() < HANGS, "no card came");
            std::thread::sleep(Duration::from_millis(10));
        };
        for refused in [
            proxy.call::<_, _, ()>("Answer", &(id, r#"[{"text":"me"}]"#)),
            proxy.call::<_, _, ()>("Close", &(id,)),
        ] {
            let why = refused.unwrap_err().to_string();
            assert!(why.contains("only the running shell"), "{why}");
        }
        asking.stop(1);
        assert_eq!(
            waits.join().unwrap().outcome,
            crate::questions::Outcome::Stopped
        );
    }

    #[test]
    fn a_practice_card_keeps_nobody_waiting() {
        let real = r#"{"id":2,"practice":false,"goal":"tidy up"}"#;
        let practice = r#"{"id":1,"practice":true,"goal":null}"#;
        assert_eq!(first_real("[]"), None);
        assert_eq!(first_real(&format!("[{practice}]")), None);
        let first = first_real(&format!("[{practice},{real}]")).unwrap();
        assert_eq!(first["goal"], "tidy up");
    }
}
