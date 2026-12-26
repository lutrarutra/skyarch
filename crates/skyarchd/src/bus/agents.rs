//! `ai.skyarch.Agents1` at `/ai/skyarch/Agents1`: the agents that can answer (skyarch's own,
//! Claude Code, Codex, Pi, OpenCode, Antigravity), for the chat's picker and the settings.
//!
//! - `Agents` (property, JSON): each agent as [`probe::Info`] has it (installed, version, signed
//!   in, its models and the efforts each takes, Codex's providers), with `defaults`: its default
//!   model and effort. Asked of the agents at start and on `Refresh()`; skyarch's own entry and
//!   the defaults are read again whenever the model list or a choice changes. `Asked()` tells
//!   that they have all answered, whether or not anything changed.
//!   The person's own models that an agent can ask are among its `models`, marked `shared`; `unfit` has the
//!   others, each with why.
//!   One the user turned off (`skyarch agent off`) is never started: it says `off`, and nothing else
//!   of it is known.
//! - `DefaultAgent` (property): the agent of chats not given their own.
//! - `SetDefaultAgent(agent)`: the agent of chats not given their own, as `skyarch agent use`
//!   does. `SetAgentDefaults(agent, model, effort)`: an agent's default model and effort (empty:
//!   its own default, auto). Only the window sets them.
//! - `Reread()`: the choices were changed in the catalog (`skyarch agent off`): it is read now, not at
//!   the next look, and what an agent turned off has running ends before this returns. No agent is asked.
//! - `SetChatChoice(chat, agent, model, effort)`: what answers in one of the shell's chats; an empty
//!   `agent` has the chat follow the default. The shell sets it again before each request.
//! - `Install(agent)` → job: downloads the agent and checks it against its vendor's checksum
//!   (`skyarch_models::install`). `Progress(job, done, total)` and `Done(job, ok, message)` tell
//!   how it goes.
//! - `SignIn(agent)` → JSON: how the user signs in, themselves: `{"url": …}` to open (Codex's own
//!   login, which the daemon keeps waiting for its answer), or `{"terminal": [argv]}` to run in a
//!   terminal (`skyarch agent sign-in claude-code`, which starts Claude Code's own, and so for the
//!   others). It is a sign-in of skyarch's copy alone, and skyarch never sees the credentials.
//! - `SignOut(agent, provider)`: signs an agent out of one of the `accounts` that `Agents` has for it,
//!   with the agent's own command, and ends its chats' processes; they begin anew with their next
//!   request. A copy that the user installed stays signed in.
//! - `AddProvider(name, base_url, env_key)` → ID: an OpenAI-compatible server added to the providers of
//!   skyarch's Codex (`modelProvider/config/write`); its models then show under Codex. `env_key` names
//!   the variable of skyarchd's environment that has the key, the only one that Codex is given.
//!
//! Each harness's `terminal` in `Agents` is what the person has of it for their own work
//! ([`crate::develop::in_terminal`]). `ShareInTerminal(agent, on)`: whether skyarch's copy is theirs to start in the
//! terminal. `SetDeveloper(agent, own)`: what programs for them, their own installation or skyarch's copy; without an
//! agent they are asked when it matters.
//!
//! `OfferDesktop(start)` → word, `TakeDesktop(word)` → start: a developer agent that may use the desktop
//! ([`crate::granted`]). Only the shell offers it, and only `skyarch agent begin` takes it.
//!
//! What changes something isn't taken from what the agent started ([`person`]).

use std::io::{BufRead, BufReader, Write};
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use skyarch_models::agents::{self, Agent};
use skyarch_models::own::Passing;
use skyarch_models::terminal::{self, Developer};
use skyarch_models::{Paths, services, shared};
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::{fdo, interface};

use super::person;
use crate::away::KeepsGoing;
use crate::granted;
use crate::harness::{self, probe};
use crate::start;

pub const PATH: &str = "/ai/skyarch/Agents1";
pub const INTERFACE: &str = "ai.skyarch.Agents1";
/// The least time between two `Progress` signals of an install.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);
/// How long Codex's login waits for the user in the browser.
const LOGIN_LIMIT: Duration = Duration::from_secs(15 * 60);

type Result<T> = std::result::Result<T, fdo::Error>;

fn failed(e: impl std::fmt::Display) -> fdo::Error {
    fdo::Error::Failed(e.to_string())
}

/// The object on the bus.
#[derive(Debug, Default)]
pub struct Agents1 {
    shown: Mutex<Shown>,
    /// Held while they are told: of two changes at once, the last one told is the last one made. No
    /// method takes it.
    telling: Mutex<()>,
    next: AtomicU32,
    /// The agents being installed.
    installing: Arc<Mutex<Vec<String>>>,
}

/// What its properties say.
#[derive(Debug, Default)]
struct Shown {
    /// The agents as last asked.
    infos: Vec<probe::Info>,
    /// The same with their defaults, as JSON.
    agents: String,
    default_agent: String,
}

impl Agents1 {
    pub fn new() -> Agents1 {
        Agents1 {
            shown: Mutex::new(Shown {
                agents: "[]".into(),
                default_agent: agents::SKYARCH.into(),
                ..Shown::default()
            }),
            ..Agents1::default()
        }
    }

    /// The agents, as the property has them.
    pub fn told(&self) -> String {
        self.shown().agents.clone()
    }

    /// What the properties say, for a moment: not to be held while anything is told or waited for.
    fn shown(&self) -> MutexGuard<'_, Shown> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn known(id: &str) -> Result<&'static Agent> {
    Agent::find(id).ok_or_else(|| fdo::Error::InvalidArgs(format!("no agent {id:?}")))
}

/// The agents as the property has them: each probed, with its defaults. `paths`: where the choices
/// are kept.
fn listing(infos: &[probe::Info], paths: Option<&Paths>) -> (String, String) {
    let default = paths
        .and_then(|p| agents::chosen(p).ok())
        .map_or(agents::SKYARCH, |a| a.id);
    let listed: Vec<Value> = infos
        .iter()
        .map(|info| {
            let agent = paths.zip(Agent::find(&info.id));
            // Turned off since it was asked, perhaps: the choice is read each time.
            let off = agent.filter(|(p, a)| agents::is_off(p, a).is_ok_and(|off| off));
            let info = off.map_or_else(|| info.clone(), |(_, a)| info.turned_off(a));
            let mut value = serde_json::to_value(info).unwrap_or_default();
            let defaults = agent
                .and_then(|(p, a)| agents::defaults_of(p, a).ok())
                .unwrap_or_default();
            value["defaults"] = json!({ "model": defaults.model, "effort": defaults.effort });
            if let Some((paths, agent)) = agent.filter(|(_, a)| a.is_harness()) {
                value["terminal"] = crate::develop::in_terminal(paths, agent);
            }
            if let Some((paths, agent)) = agent.filter(|(_, a)| a.is_harness())
                && value["installed"] == true
                && value["off"] != true
            {
                add_shared(&mut value, paths, agent);
            }
            value
        })
        .collect();
    (Value::Array(listed).to_string(), default.to_owned())
}

/// Adds the person's own models to an agent's: those it can ask through skyarch's gateway to its `models`, and
/// why it can't ask the others as `unfit`.
fn add_shared(value: &mut Value, paths: &Paths, agent: &Agent) {
    let Ok(offers) = shared::offers(paths, agent) else {
        return;
    };
    let mut unfit = Vec::new();
    let mut fit = Vec::new();
    for offer in offers {
        let model = &offer.entry.model;
        if let Err(why) = offer.fits {
            unfit.push(json!({ "name": offer.entry.shown(), "why": why }));
            continue;
        }
        let efforts = shared::efforts(agent, &offer.server, model, &offer.entry.about);
        let info = probe::ModelInfo {
            id: shared::id(&offer.entry.name),
            name: offer.entry.shown().to_owned(),
            description: services::name(&offer.server.id).to_owned(),
            efforts: efforts.iter().map(|e| e.as_str().to_owned()).collect(),
            pictures: offer.entry.vision,
            ..probe::ModelInfo::default()
        };
        let mut info = serde_json::to_value(info).unwrap_or_default();
        info["shared"] = json!(true);
        fit.push(info);
    }
    if let Some(models) = value["models"].as_array_mut() {
        models.extend(fit);
    }
    value["unfit"] = Value::Array(unfit);
}

/// Asks every agent again, off the bus's thread, and tells the bus.
pub fn refresh(connection: zbus::blocking::Connection) {
    std::thread::Builder::new()
        .name("agents".into())
        .spawn(move || {
            keep_names();
            crate::develop::ask_versions();
            publish(&connection, Some(probe::all()));
            let _ = connection.emit_signal(None::<()>, PATH, INTERFACE, "Asked", &());
        })
        .ok();
}

/// Has the terminal's folder name the copies that are there ([`skyarch_models::terminal::keep`]).
fn keep_names() {
    // Not from where a daemon is only tested.
    let Ok(skyarch) = harness::skyarch_program() else {
        return;
    };
    let kept = Paths::user().and_then(|paths| terminal::keep(&paths, &skyarch));
    if let Err(e) = kept {
        eprintln!("skyarchd: the agents' names for the terminal: {e}");
    }
}

/// `infos` with skyarch's own entry as `own`, first if it had none.
fn with_own(mut infos: Vec<probe::Info>, own: probe::Info) -> Vec<probe::Info> {
    match infos.iter().position(|info| info.id == own.id) {
        Some(at) => infos[at] = own,
        None => infos.insert(0, own),
    }
    infos
}

/// Tells the bus the agents `infos`, or those last asked, with skyarch's own as it is now.
pub fn publish(connection: &zbus::blocking::Connection, infos: Option<Vec<probe::Info>>) {
    let outcome = (|| -> zbus::Result<()> {
        let object = connection.object_server().interface::<_, Agents1>(PATH)?;
        let agents = object.get();
        let _telling = agents
            .telling
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let infos = infos.unwrap_or_else(|| agents.shown().infos.clone());
        let infos = with_own(infos, probe::probe(&agents::AGENTS[0]));
        let (listed, default) = listing(&infos, Paths::user().ok().as_ref());
        let (agents_changed, default_changed) = {
            let mut shown = agents.shown();
            let changed = (shown.agents != listed, shown.default_agent != default);
            *shown = Shown {
                infos,
                agents: listed,
                default_agent: default,
            };
            changed
        };
        let emitter = object.signal_emitter();
        zbus::block_on(async {
            if agents_changed {
                agents.agents_changed(emitter).await?;
            }
            if default_changed {
                agents.default_agent_changed(emitter).await?;
            }
            Ok(())
        })
    })();
    if let Err(e) = outcome {
        eprintln!("skyarchd: could not tell the bus the agents: {e}");
    }
}

#[interface(name = "ai.skyarch.Agents1")]
impl Agents1 {
    /// The agents, as JSON.
    #[zbus(property)]
    fn agents(&self) -> String {
        self.shown().agents.clone()
    }

    /// The default agent's ID.
    #[zbus(property)]
    fn default_agent(&self) -> String {
        self.shown().default_agent.clone()
    }

    /// Asks every agent again.
    async fn refresh(&self, #[zbus(connection)] connection: &zbus::Connection) {
        refresh(zbus::blocking::Connection::from(connection.clone()));
    }

    /// Reads the choices again, and ends what an agent turned off has running.
    async fn reread(&self, #[zbus(connection)] connection: &zbus::Connection) {
        let bus = zbus::blocking::Connection::from(connection.clone());
        blocking::unblock(harness::end_turned_off).await;
        super::refresh_models(bus);
    }

    /// Makes `agent` the default for chats not given their own.
    async fn set_default_agent(
        &self,
        agent: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::decides(&header, connection).await?;
        let paths = Paths::user().map_err(failed)?;
        agents::choose(&paths, agent.trim()).map_err(|e| fdo::Error::InvalidArgs(e.to_string()))?;
        refresh(zbus::blocking::Connection::from(connection.clone()));
        Ok(())
    }

    /// Sets `agent`'s default `model` and `effort` (empty: its own default, auto).
    async fn set_agent_defaults(
        &self,
        agent: String,
        model: String,
        effort: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::decides(&header, connection).await?;
        let paths = Paths::user().map_err(failed)?;
        let named = |s: &str| Some(s.trim().to_owned()).filter(|s| !s.is_empty());
        agents::set_defaults(
            &paths,
            agent.trim(),
            named(&model).as_deref(),
            named(&effort).as_deref(),
        )
        .map_err(|e| fdo::Error::InvalidArgs(e.to_string()))?;
        let bus = zbus::blocking::Connection::from(connection.clone());
        super::refresh_models(bus.clone());
        refresh(bus);
        Ok(())
    }

    /// What answers in the shell's chat `chat`: `agent` with `model` and `effort` (empty: the
    /// agent's default, auto); an empty `agent` follows the default.
    async fn set_chat_choice(
        &self,
        chat: String,
        agent: String,
        model: String,
        effort: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::decides(&header, connection).await?;
        let chat = chat.trim();
        if chat.is_empty() || chat.len() > super::MAX_CHAT {
            return Err(fdo::Error::InvalidArgs(format!(
                "the chat's name is 1 to {} bytes",
                super::MAX_CHAT
            )));
        }
        harness::choose_for_chat(chat, agent.trim(), &model, &effort)
            .map(|_| ())
            .map_err(fdo::Error::InvalidArgs)
    }

    /// Installs `agent`. Returns the job `Progress` and `Done` name.
    async fn install(
        &self,
        agent: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<u32> {
        person::asks(&header, connection).await?;
        let agent = known(&agent)?;
        if !agent.is_harness() {
            return Err(fdo::Error::InvalidArgs("skyarch is installed".into()));
        }
        {
            let mut installing = self.installing.lock().map_err(failed)?;
            if installing.iter().any(|a| a == agent.id) {
                return Err(fdo::Error::Failed(format!(
                    "{} is being installed already",
                    agent.name
                )));
            }
            installing.push(agent.id.to_owned());
        }
        let job = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let installing = self.installing.clone();
        let bus = zbus::blocking::Connection::from(connection.clone());
        std::thread::Builder::new()
            .name(format!("install {}", agent.id))
            .spawn(move || {
                let going = KeepsGoing::start("An agent is being installed");
                let mut last: Option<Instant> = None;
                let installed = skyarch_models::install::install(agent, &mut |done, total| {
                    if last.is_none_or(|t| t.elapsed() >= PROGRESS_EVERY) || done == total {
                        last = Some(Instant::now());
                        going.gets_on();
                        let _ = bus.emit_signal(
                            None::<()>,
                            PATH,
                            INTERFACE,
                            "Progress",
                            &(job, done, total),
                        );
                    }
                    true
                });
                if let Ok(mut installing) = installing.lock() {
                    installing.retain(|a| a != agent.id);
                }
                keep_names();
                let (ok, message) = match installed {
                    Ok(path) => (true, path.display().to_string()),
                    Err(e) => (false, e.to_string()),
                };
                let _ = bus.emit_signal(None::<()>, PATH, INTERFACE, "Done", &(job, ok, message));
                publish(&bus, Some(probe::all()));
            })
            .map_err(failed)?;
        Ok(job)
    }

    /// Deletes skyarch's copy of `agent`, once what runs of it has ended; with `everything` its sign-in too.
    async fn uninstall(
        &self,
        agent: String,
        everything: bool,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::asks(&header, connection).await?;
        let agent = known(&agent)?;
        {
            let mut busy = self.installing.lock().map_err(failed)?;
            if busy.iter().any(|a| a == agent.id) {
                let why = format!("{} is being installed", agent.name);
                return Err(fdo::Error::Failed(why));
            }
            // Nor is it installed meanwhile.
            busy.push(agent.id.to_owned());
        }
        let done = blocking::unblock(move || harness::uninstall(agent, everything)).await;
        if let Ok(mut busy) = self.installing.lock() {
            busy.retain(|a| a != agent.id);
        }
        refresh(zbus::blocking::Connection::from(connection.clone()));
        done.map_err(failed)
    }

    /// How the user signs in to `agent`, themselves, as JSON.
    async fn sign_in(
        &self,
        agent: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<String> {
        person::asks(&header, connection).await?;
        let agent = known(&agent)?;
        if !agent.is_harness() {
            return Err(fdo::Error::InvalidArgs(format!(
                "{} needs no sign-in",
                agent.name
            )));
        }
        harness::program(agent).map_err(fdo::Error::Failed)?;
        match agent.id {
            "codex" => {
                let bus = zbus::blocking::Connection::from(connection.clone());
                let url = blocking::unblock(move || codex_login(bus)).await?;
                Ok(json!({ "url": url }).to_string())
            }
            skyarch_models::claude_code::ID
            | skyarch_models::pi::ID
            | skyarch_models::opencode::ID
            | skyarch_models::antigravity::ID => {
                let skyarch = harness::skyarch_program().map_err(failed)?;
                Ok(json!({
                    "terminal": [skyarch.display().to_string(), "agent", "sign-in", agent.id],
                })
                .to_string())
            }
            _ => Err(fdo::Error::InvalidArgs(format!(
                "{} needs no sign-in",
                agent.name
            ))),
        }
    }

    /// Signs `agent` out of `provider`, by the agent's own command.
    async fn sign_out(
        &self,
        agent: String,
        provider: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::asks(&header, connection).await?;
        let agent = known(&agent)?;
        harness::program(agent).map_err(fdo::Error::Failed)?;
        let done = blocking::unblock(move || harness::sign_out(agent, provider.trim())).await;
        refresh(zbus::blocking::Connection::from(connection.clone()));
        done.map_err(failed)
    }

    /// Adds an OpenAI-compatible server to Codex's providers. Returns its ID.
    async fn add_provider(
        &self,
        name: String,
        base_url: String,
        env_key: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<String> {
        person::decides(&header, connection).await?;
        let name = name.trim().to_owned();
        let base_url = base_url.trim().to_owned();
        if name.is_empty() || !(base_url.starts_with("http://") || base_url.starts_with("https://"))
        {
            return Err(fdo::Error::InvalidArgs(
                "a provider needs a name and an http(s) address".into(),
            ));
        }
        harness::program(known("codex")?).map_err(fdo::Error::Failed)?;
        let env_key = Some(env_key.trim().to_owned()).filter(|k| !k.is_empty());
        if let Some(name) = &env_key {
            skyarch_models::codex::key_variable(name)
                .map_err(|e| fdo::Error::InvalidArgs(e.to_string()))?;
        }
        let id = blocking::unblock(move || codex_add_provider(&name, &base_url, env_key)).await?;
        refresh(zbus::blocking::Connection::from(connection.clone()));
        Ok(id)
    }

    /// Whether the person uses skyarch's copy of `agent` in the terminal too.
    async fn share_in_terminal(
        &self,
        agent: String,
        on: bool,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::decides(&header, connection).await?;
        let paths = Paths::user().map_err(failed)?;
        terminal::share(&paths, agent.trim(), on)
            .map_err(|e| fdo::Error::InvalidArgs(e.to_string()))?;
        blocking::unblock(keep_names).await;
        super::refresh_models(zbus::blocking::Connection::from(connection.clone()));
        Ok(())
    }

    /// What programs for the person: their `own` installation of `agent`, or skyarch's copy. Empty: not chosen.
    async fn set_developer(
        &self,
        agent: String,
        own: bool,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::decides(&header, connection).await?;
        let paths = Paths::user().map_err(failed)?;
        let agent = Some(agent.trim().to_owned()).filter(|agent| !agent.is_empty());
        terminal::choose_developer(&paths, agent.map(|agent| Developer { agent, own }))
            .map_err(|e| fdo::Error::InvalidArgs(e.to_string()))?;
        super::refresh_models(zbus::blocking::Connection::from(connection.clone()));
        Ok(())
    }

    /// The person starts a developer agent that may use the desktop: `start` is the whole of it, as JSON. Returns the word
    /// that `TakeDesktop` takes once.
    async fn offer_desktop(
        &self,
        start: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<String> {
        person::in_the_shell(&header, connection).await?;
        granted::offer(&start).map_err(failed)
    }

    /// The caller becomes the developer agent that was offered the desktop with `word`. Returns what it is to start.
    async fn take_desktop(
        &self,
        word: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<String> {
        let pid = person::of_skyarch(&header, connection).await?;
        granted::take(&word, pid).map_err(failed)
    }

    /// Every agent has been asked again: what changed is in the properties.
    #[zbus(signal)]
    async fn asked(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    /// An install's progress: bytes so far and in all.
    #[zbus(signal)]
    async fn progress(
        emitter: &SignalEmitter<'_>,
        job: u32,
        done: u64,
        total: u64,
    ) -> zbus::Result<()>;

    /// An install ended: `message` is where the program is, or what went wrong.
    #[zbus(signal)]
    async fn done(
        emitter: &SignalEmitter<'_>,
        job: u32,
        ok: bool,
        message: &str,
    ) -> zbus::Result<()>;
}

/// A `codex app-server` spoken to in lines of JSON-RPC.
struct AppServer {
    child: std::process::Child,
    running: harness::Running,
    input: std::process::ChildStdin,
    output: std::io::Lines<BufReader<std::process::ChildStdout>>,
    /// Its folder in memory, deleted once it has ended.
    _passing: Passing,
}

impl AppServer {
    fn start() -> Result<AppServer> {
        let codex = known("codex")?;
        let (passing, mut command) = harness::ask_codex().map_err(fdo::Error::Failed)?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = start::spawn(&mut command)
            .map_err(|e| failed(format!("could not start Codex: {e}")))?;
        let running = harness::Running::of(codex, &mut child).map_err(fdo::Error::Failed)?;
        let input = child.stdin.take().expect("piped");
        let output = BufReader::new(child.stdout.take().expect("piped")).lines();
        let mut server = AppServer {
            child,
            running,
            input,
            output,
            _passing: passing,
        };
        server.call(
            1,
            "initialize",
            json!({ "clientInfo": {
                "name": "skyarch", "title": "skyarch", "version": env!("CARGO_PKG_VERSION"),
            } }),
        )?;
        server.send(&json!({ "method": "initialized" }))?;
        Ok(server)
    }

    fn send(&mut self, message: &Value) -> Result<()> {
        let mut line = message.to_string();
        line.push('\n');
        self.input
            .write_all(line.as_bytes())
            .and_then(|()| self.input.flush())
            .map_err(|e| failed(format!("Codex stopped listening: {e}")))
    }

    /// The next message `wanted` picks.
    fn wait(&mut self, wanted: impl Fn(&Value) -> bool) -> Result<Value> {
        for line in self.output.by_ref() {
            let line = line.map_err(failed)?;
            if let Ok(message) = serde_json::from_str::<Value>(&line)
                && wanted(&message)
            {
                return Ok(message);
            }
        }
        Err(failed("Codex stopped"))
    }

    /// Calls `method`; its result.
    fn call(&mut self, id: u64, method: &str, params: Value) -> Result<Value> {
        self.send(&json!({ "id": id, "method": method, "params": params }))?;
        let answer = self.wait(|m| m["id"] == id && m.get("method").is_none())?;
        match answer.get("error") {
            Some(error) => Err(failed(format!(
                "Codex: {}",
                error["message"].as_str().unwrap_or("no reason given")
            ))),
            None => Ok(answer["result"].clone()),
        }
    }
}

impl Drop for AppServer {
    fn drop(&mut self) {
        self.running.forget();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Starts Codex's own ChatGPT login: returns the address to open. Codex waits for the browser's
/// answer itself; the process is kept until it comes (or [`LOGIN_LIMIT`]), then the agents are
/// asked again.
fn codex_login(bus: zbus::blocking::Connection) -> Result<String> {
    let mut server = AppServer::start()?;
    let started = server.call(2, "account/login/start", json!({ "type": "chatgpt" }))?;
    let url = started["authUrl"]
        .as_str()
        .filter(|u| u.starts_with("https://"))
        .ok_or_else(|| failed("Codex gave no address to sign in at"))?
        .to_owned();
    std::thread::Builder::new()
        .name("codex login".into())
        .spawn(move || {
            let (stop, stopped) = std::sync::mpsc::channel::<()>();
            let pid = rustix::process::Pid::from_raw(server.child.id() as i32);
            std::thread::spawn(move || {
                if stopped.recv_timeout(LOGIN_LIMIT).is_err()
                    && let Some(pid) = pid
                {
                    // Still waiting at the limit: stop Codex, which ends the wait below.
                    let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
                }
            });
            let _ = server.wait(|m| m["method"] == "account/login/completed");
            let _ = stop.send(());
            drop(server);
            publish(&bus, Some(probe::all()));
        })
        .map_err(failed)?;
    Ok(url)
}

/// Adds an OpenAI-compatible server to Codex's providers; its ID.
fn codex_add_provider(name: &str, base_url: &str, env_key: Option<String>) -> Result<String> {
    let mut server = AppServer::start()?;
    let written = server.call(
        2,
        "modelProvider/config/write",
        json!({ "settings": {
            "type": "customGateway",
            "name": name,
            "baseUrl": base_url,
            "envKey": env_key,
        } }),
    )?;
    Ok(written["provider"]["id"]
        .as_str()
        .unwrap_or(name)
        .to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_lists_the_persons_own_models_it_can_ask() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path());
        std::fs::write(
            &paths.catalog,
            r#"{"hosted": [{"server": "openai", "model": "gpt-6-luna"},
                {"server": "anthropic", "model": "claude-sonnet-5-5"}]}"#,
        )
        .unwrap();
        let info = |id: &str, installed| probe::Info {
            id: id.into(),
            name: id.into(),
            installed,
            ..probe::Info::default()
        };
        let infos = [
            info("codex", true),
            info("pi", true),
            info("claude-code", false),
        ];
        let (listed, _) = listing(&infos, Some(&paths));
        let listed: Vec<Value> = serde_json::from_str(&listed).unwrap();
        let ids = |at: usize| -> Vec<&str> {
            let models = listed[at]["models"].as_array().unwrap();
            models.iter().map(|m| m["id"].as_str().unwrap()).collect()
        };
        assert_eq!(ids(0), ["skyarch/openai/gpt-6-luna"]);
        assert_eq!(listed[0]["models"][0]["shared"], true);
        assert_eq!(listed[0]["unfit"][0]["name"], "claude-sonnet-5-5");
        assert_eq!(ids(1).len(), 2);
        assert!(ids(2).is_empty());
    }

    #[test]
    fn skyarchs_own_entry_is_replaced_and_the_others_kept() {
        let info = |id: &str, version: &str| probe::Info {
            id: id.into(),
            version: Some(version.into()),
            ..probe::Info::default()
        };
        let own = info(agents::SKYARCH, "2");
        assert_eq!(with_own(Vec::new(), own.clone()), vec![own.clone()]);
        let listed = vec![info(agents::SKYARCH, "1"), info("codex", "1")];
        assert_eq!(with_own(listed, own.clone()), vec![own, info("codex", "1")]);
    }

    #[test]
    fn an_agent_turned_off_is_listed_as_that_and_nothing_more() {
        let root = std::env::temp_dir().join(format!("skyarchd-off-{}", std::process::id()));
        let paths = Paths::under(&root);
        let asked = probe::Info {
            id: "codex".into(),
            installed: true,
            signed_in: Some(true),
            account: Some("ChatGPT Plus".into()),
            ..probe::Info::default()
        };
        let listed = || -> Value {
            let (listed, _) = listing(std::slice::from_ref(&asked), Some(&paths));
            serde_json::from_str::<Value>(&listed).unwrap()[0].clone()
        };
        assert_eq!(listed()["signed_in"], true);
        assert!(listed().get("off").is_none());
        agents::turn(&paths, "codex", false).unwrap();
        let off = listed();
        assert_eq!(
            (&off["off"], &off["installed"]),
            (&json!(true), &json!(true))
        );
        assert!(off["error"].as_str().unwrap().contains("turned off"));
        assert!(off.get("account").is_none());
        agents::turn(&paths, "codex", true).unwrap();
        assert_eq!(listed()["account"], "ChatGPT Plus");
        let _ = std::fs::remove_dir_all(&root);
    }
}
