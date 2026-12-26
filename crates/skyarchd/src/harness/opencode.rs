//! OpenCode, headless: `opencode acp`, the Agent Client Protocol (JSON-RPC, a message a line) on its
//! standard input and output. One session per process: `initialize`, `session/new`, the model and
//! effort (`session/set_config_option`), then a `session/prompt` for each request, whose answer ends
//! the turn. Where it lies and how it is started: `skyarch_models::opencode`.
//!
//! **Tools.** Its configuration leaves it skyarch's tools alone. Before the first request goes out,
//! other processes of it, started the same way, say what configuration and agents it has
//! ([`Checks`]); it is stopped if that isn't skyarch's. So it is when it tells that another tool than
//! skyarch's was called all the same, which it doesn't have and denies. They answer before OpenCode has
//! fetched the settings of an organisation, which may bring other tools, so it isn't used while it is
//! signed in where there are such (`skyarch_models::opencode::brings_settings`).
//!
//! **Signing in.** A person signs in to providers, each with an account or an API key. `opencode auth
//! list` says which and how, and shows no key. The sign-ins are in its database
//! (`~/.local/share/skyarch/opencode/private/opencode.db`), and so are its sessions: the file's time
//! changes with each conversation, so it doesn't tell when a sign-in was made or renewed. How long one
//! lasts isn't known: each provider sets it, and OpenCode renews it by itself, minutes before it ends.
//!
//! **What stays.** It keeps a session in its database, on disk with its sign-ins. The session is
//! deleted when its process ends ([`forget`]), or by the next skyarchd.
//!
//! **Spend.** It says what a session cost so far, by its own list of prices, and the tokens of each
//! turn. That counts unless the provider is signed in to with a plan. Of a turn that failed, or whose
//! process was stopped, it says nothing by itself: the session knows what its finished requests used, and
//! is asked before it is deleted ([`uncounted`]). The request that was cut off isn't in there; nobody
//! tells what it cost, so it is recorded as one at an unknown price.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use skyarch_model::{Effort, Use};
use skyarch_models::agents::Agent;
use skyarch_models::opencode::{self, ID, KEY_ONLY, PROGRAM, Places, Server};
use skyarch_models::own::Passing;
use skyarch_models::prices;
use skyarch_models::shared::Speaks;

use super::Limits;
use super::probe::{Account, Info, SIGN_OUT_LIMIT, Said, Talk, run, run_within};
use super::providers::{self, Offer, Offered, SignedInTo};
use super::{Driver, Event, TOOL_TIMEOUT, instructions, send};
use crate::attachments::Given;
use crate::gateway::{TOKEN, Way};
use crate::limits::Reading;
use crate::meter;
use skyarch_model::PDF;

/// The numbers of the requests that set a session up; those of prompts follow.
const INITIALIZE: u64 = 1;
const NEW_SESSION: u64 = 2;
const SET_MODEL: u64 = 3;
const SET_EFFORT: u64 = 4;

/// How long the probe asks for the efforts of its models: a provider of many has hundreds.
const EFFORTS_LIMIT: Duration = Duration::from_secs(8);

/// The sessions whose process runs, which aren't to be deleted yet.
static LIVE: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn live() -> MutexGuard<'static, BTreeSet<String>> {
    LIVE.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct OpenCode {
    /// The service it asks with a key of the person's, through skyarch's gateway.
    by_key: Option<String>,
    places: Places,
    /// Its folder in memory, deleted with this.
    passing: Option<Passing>,
    /// What it says of itself, until that was looked at.
    checks: Option<Checks>,
    /// The model and effort to set before the first request.
    model: Option<String>,
    effort: Option<String>,
    /// The number of the request sent last.
    number: u64,
    session: Option<String>,
    /// The request that waits for all that. None once it was sent.
    waiting: Option<Given>,
    /// Whether setting it up has begun, and is done.
    started: bool,
    ready: bool,
    /// The model it took and its options, while it is still being checked.
    settling: Option<(String, Value)>,
    /// The provider's ID and name and the model asked, and whether that is paid by use.
    provider: (String, String),
    asked: String,
    /// The model it took as it names it, `provider/model`, and as skyarch lists it.
    runs_on: Option<String>,
    paid: bool,
    /// The turn that runs: its prompt's number.
    turn: Option<u64>,
    /// The number of the message handed to it last, and whether the turn took that, once told.
    steer: Option<u64>,
    took: Option<bool>,
    /// Whether it did anything in this turn.
    began: bool,
    /// The reply that is being written, and the message it is of.
    text: String,
    message: String,
    /// skyarch's tools, as it names them: the only ones it may use.
    allowed: BTreeSet<String>,
    /// The tools called in this turn, by the call.
    tools: BTreeMap<String, String>,
    /// What the session cost so far, as it last said, and whether it said so in this turn: it doesn't
    /// for a model whose context size it doesn't know.
    cost: f64,
    told: bool,
    /// What of it all is recorded; its cost with skyarch's own estimates, where there was no other.
    counted: Totals,
    /// A paid turn was cut off: what it used isn't recorded yet.
    cut_off: bool,
    /// The chat it was asked in.
    chat: Option<String>,
    /// Records what is only known once its process has ended, for the chat it was asked in.
    record: Record,
}

/// Records an [`Event::Spent`] for a chat.
type Record = Arc<dyn Fn(Option<&str>, Event) + Send + Sync>;

/// What a session used in all.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Totals {
    input: u64,
    cache_read: u64,
    cache_write: u64,
    /// Without the reasoning.
    output: u64,
    reasoning: u64,
    cost: f64,
}

impl Totals {
    /// As the session itself has them.
    fn of(session: &Value) -> Totals {
        let tokens = &session["tokens"];
        let count = |value: &Value| value.as_f64().unwrap_or(0.0) as u64;
        Totals {
            input: count(&tokens["input"]),
            cache_read: count(&tokens["cache"]["read"]),
            cache_write: count(&tokens["cache"]["write"]),
            output: count(&tokens["output"]),
            reasoning: count(&tokens["reasoning"]),
            cost: session["cost"].as_f64().unwrap_or(0.0),
        }
    }

    /// As the answer to a prompt has its turn's tokens.
    fn of_turn(usage: &Value) -> Totals {
        let count = |field: &str| usage[field].as_u64().unwrap_or(0);
        Totals {
            input: count("inputTokens"),
            cache_read: count("cachedReadTokens"),
            cache_write: count("cachedWriteTokens"),
            output: count("outputTokens"),
            reasoning: count("thoughtTokens"),
            cost: 0.0,
        }
    }

    fn add(&mut self, more: &Totals) {
        self.input += more.input;
        self.cache_read += more.cache_read;
        self.cache_write += more.cache_write;
        self.output += more.output;
        self.reasoning += more.reasoning;
        self.cost += more.cost;
    }

    /// What of it isn't in `counted`.
    fn beyond(&self, counted: &Totals) -> Totals {
        Totals {
            input: self.input.saturating_sub(counted.input),
            cache_read: self.cache_read.saturating_sub(counted.cache_read),
            cache_write: self.cache_write.saturating_sub(counted.cache_write),
            output: self.output.saturating_sub(counted.output),
            reasoning: self.reasoning.saturating_sub(counted.reasoning),
            // Sums of fractions: less than a millionth of a dollar is how they were added up.
            cost: Some(self.cost - counted.cost)
                .filter(|&cost| cost > 1e-6)
                .unwrap_or(0.0),
        }
    }

    /// As one use of `model`, unless it is nothing. `priced`: the session has a cost, so what is left
    /// of it is this one's, be it nothing. OpenCode has no price for some models, and says that they
    /// cost nothing: then skyarch's own list may have one.
    fn used(&self, model: &str, priced: bool) -> Option<Use> {
        if *self == Totals::default() {
            return None;
        }
        Some(Use {
            model: model.to_owned(),
            input: self.input,
            cache_read: self.cache_read,
            cache_write: self.cache_write,
            output: self.output + self.reasoning,
            reasoning: self.reasoning,
            cost: priced.then_some(self.cost),
            ..Use::default()
        })
    }
}

/// This harness, as skyarch lists it.
fn this() -> &'static Agent {
    Agent::find(ID).expect("one of skyarch's agents")
}

/// The command and the driver of a conversation with `model` at `effort`.
pub fn start(
    skyarch: &Path,
    model: Option<&str>,
    effort: Option<&str>,
    way: Option<&Way>,
) -> Result<(Command, OpenCode), String> {
    let places = Places::user().map_err(|e| e.to_string())?;
    let passing = Passing::new(ID).map_err(|e| e.to_string())?;
    let runtime = skyarch_models::own::runtime().map_err(|e| e.to_string())?;
    let tools = crate::mcp::names();
    let mut configuration = opencode::configuration(
        &instructions(false),
        Some(Server {
            skyarch,
            runtime: &runtime,
            tools: &tools,
            timeout: TOOL_TIMEOUT.as_millis() as u64,
        }),
    );
    let shared = way.map(|way| format!("{SHARED}/{}", way.model));
    if let Some(way) = way {
        configuration["providers"] = json!({ SHARED: provider(way) });
    }
    let model = shared.as_deref().or(model);
    let (mut command, mut driver) = session(places, passing, configuration, model, effort)?;
    if let Some(way) = way {
        command.env(TOKEN, &way.token);
        driver.by_key = Some(way.service().to_owned());
    }
    Ok((command, driver))
}

/// The longest answer it asks for by itself.
const LONGEST: u64 = 32_000;

/// What the way to the person's own model is called among its providers.
const SHARED: &str = "skyarch";

/// The way to the person's own model as one of its providers (<https://opencode.ai/docs/providers/>).
fn provider(way: &Way) -> Value {
    let (package, path) = match way.speaks {
        Speaks::Messages => ("anthropic", "/v1"),
        Speaks::Responses => ("openai", "/v1"),
        Speaks::Chat => ("openai-compatible", "/v1"),
        Speaks::Gemini => ("google", "/v1beta"),
    };
    let mut model = json!({ "name": way.model });
    // Of what isn't told, OpenCode has its own idea (<https://opencode.ai/docs/models/>).
    let limits = Limits::of(&way.about, LONGEST);
    if let Some(window) = limits.window {
        model["limit"]["context"] = json!(window);
    }
    if let Some(longest) = limits.longest {
        model["limit"]["output"] = json!(longest);
    }
    if let Some(sees) = way.about.pictures {
        let takes = if sees {
            &["text", "image"][..]
        } else {
            &["text"]
        };
        model["capabilities"]["input"] = json!(takes);
    }
    json!({
        "name": way.service(),
        "env": [TOKEN],
        "package": format!("@opencode/ai/providers/{package}"),
        "settings": { "baseURL": format!("{}{path}", way.address()) },
        "models": { (way.model.as_str()): model },
    })
}

fn session(
    places: Places,
    passing: Passing,
    configuration: Value,
    model: Option<&str>,
    effort: Option<&str>,
) -> Result<(Command, OpenCode), String> {
    let command = places
        .converse(&passing, &configuration)
        .map_err(|e| format!("could not set up OpenCode: {e}"))?;
    let checks = Checks::start(&places, &passing, configuration)?;
    let driver = OpenCode {
        by_key: None,
        places,
        passing: Some(passing),
        checks: Some(checks),
        model: model.map(str::to_owned),
        effort: effort.map(str::to_owned),
        number: SET_EFFORT,
        session: None,
        waiting: None,
        started: false,
        ready: false,
        settling: None,
        provider: Default::default(),
        asked: String::new(),
        runs_on: None,
        paid: false,
        turn: None,
        steer: None,
        took: None,
        began: false,
        text: String::new(),
        message: String::new(),
        allowed: crate::mcp::names()
            .iter()
            .map(|name| opencode::tool(name))
            .collect(),
        tools: BTreeMap::new(),
        cost: 0.0,
        told: false,
        counted: Totals::default(),
        cut_off: false,
        chat: None,
        record: Arc::new(|chat, event| {
            meter::in_chat(chat);
            event.count(this());
        }),
    };
    Ok((command, driver))
}

fn request(id: u64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

fn initialize() -> Value {
    let client = json!({ "name": "skyarch", "version": env!("CARGO_PKG_VERSION") });
    // It gets none of a client's own files or terminals.
    let params = json!({ "protocolVersion": 1, "clientCapabilities": {}, "clientInfo": client });
    request(INITIALIZE, "initialize", params)
}

fn set(id: u64, session: &str, option: &str, value: &str) -> Value {
    let params = json!({ "sessionId": session, "configId": option, "value": value });
    request(id, "session/set_config_option", params)
}

impl Driver for OpenCode {
    fn begin(&mut self, input: &mut ChildStdin, prompt: &Given) -> io::Result<()> {
        if self.ready {
            return self.prompt(input, prompt);
        }
        self.waiting = Some(prompt.clone());
        // It goes on being set up, if a request was stopped meanwhile.
        if std::mem::replace(&mut self.started, true) {
            return Ok(());
        }
        send(input, &initialize())
    }

    fn message(&mut self, input: &mut ChildStdin, message: Value) -> io::Result<Vec<Event>> {
        match (message["method"].as_str(), message.get("id")) {
            (Some("session/update"), None) => {
                return Ok(self.update(&message["params"]["update"]));
            }
            // Its own tools would ask; none of them may be used.
            (Some("session/request_permission"), Some(id)) => {
                let outcome = json!({ "outcome": { "outcome": "cancelled" } });
                send(
                    input,
                    &json!({ "jsonrpc": "2.0", "id": id, "result": outcome }),
                )?;
                return Ok(Vec::new());
            }
            (Some(_), Some(id)) => {
                let error = json!({ "code": -32601, "message": "not offered" });
                send(
                    input,
                    &json!({ "jsonrpc": "2.0", "id": id, "error": error }),
                )?;
                return Ok(Vec::new());
            }
            (Some(_), None) => return Ok(Vec::new()),
            (None, _) => {}
        }
        let id = message["id"].as_u64().unwrap_or_default();
        let answer = match message.get("error") {
            Some(error) => Err(error["message"].as_str().unwrap_or("it gave no reason")),
            None => Ok(&message["result"]),
        };
        if self.steer == Some(id) {
            self.took = Some(answer.is_ok_and(|answer| answer["outcome"] == "injected"));
            return Ok(Vec::new());
        }
        if self.turn == Some(id) {
            self.turn = None;
            return Ok(self.ended(answer));
        }
        if self.ready || id > SET_EFFORT {
            return Ok(Vec::new());
        }
        match self.set_up(input, id, answer)? {
            Ok(()) => self.go_on(input),
            Err(why) => Ok(vec![Event::Done(Err(why))]),
        }
    }

    /// Sends the prompt that waits, once it is known that it may be asked. That takes a second or two,
    /// thirty at most, in which the request can be stopped.
    fn go_on(&mut self, input: &mut ChildStdin) -> io::Result<Vec<Event>> {
        if self.checks.as_ref().is_some_and(|checks| !checks.done()) {
            return Ok(Vec::new());
        }
        let Some((model, options)) = self.settling.take() else {
            return Ok(Vec::new());
        };
        if let Err(why) = self.settle(&model, &options) {
            return Ok(vec![Event::Done(Err(why))]);
        }
        self.ready = true;
        if let Some(prompt) = self.waiting.take() {
            self.prompt(input, &prompt)?;
        }
        Ok(Vec::new())
    }

    fn steer(&mut self, input: &mut ChildStdin, message: &Given) -> io::Result<bool> {
        if self.turn.is_none() {
            return Ok(false);
        }
        self.number += 1;
        (self.steer, self.took) = (Some(self.number), None);
        let params = json!({
            "sessionId": self.session,
            "prompt": content(message),
        });
        // OpenCode's own addition to the protocol, which has nothing for this yet. An older one refuses it.
        send(input, &request(self.number, "_session/steering", params))?;
        Ok(true)
    }

    fn steered(&mut self) -> Option<bool> {
        self.took
    }

    fn interrupt(&mut self, input: &mut ChildStdin, _process: u32) -> io::Result<bool> {
        // Still being set up: the request wasn't sent, and now isn't.
        if self.waiting.take().is_some() || self.turn.is_none() {
            return Ok(false);
        }
        let params = json!({ "sessionId": self.session });
        let cancel = json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": params });
        send(input, &cancel)?;
        Ok(true)
    }

    fn model(&self) -> Option<&str> {
        self.runs_on.as_deref()
    }

    fn has_sign_in(&self) -> bool {
        true
    }

    fn stopped(&mut self) -> Vec<Event> {
        // The session is asked for it once this is dropped.
        self.cut_off |= self.turn.take().is_some() && self.paid;
        Vec::new()
    }
}

impl OpenCode {
    fn prompt(&mut self, input: &mut ChildStdin, prompt: &Given) -> io::Result<()> {
        self.number += 1;
        self.chat = meter::chat();
        self.began = false;
        // A cost told after the turn before is none of this one's.
        self.told = false;
        self.text.clear();
        self.message.clear();
        self.tools.clear();
        let params = json!({
            "sessionId": self.session,
            "prompt": content(prompt),
        });
        send(input, &request(self.number, "session/prompt", params))?;
        // Only now: one that couldn't be sent, its process being gone, costs nothing.
        self.turn = Some(self.number);
        Ok(())
    }

    /// Takes in the answer to the request `id` that sets the session up, and sends the next. After the
    /// last it is `settling`.
    fn set_up(
        &mut self,
        input: &mut ChildStdin,
        id: u64,
        answer: Result<&Value, &str>,
    ) -> io::Result<Result<(), String>> {
        let answer = match (answer, id) {
            (Ok(answer), _) => answer,
            // It may have been signed out of since it was chosen.
            (Err(why), SET_MODEL) => {
                return Ok(Err(format!("OpenCode can't use this model now: {why}")));
            }
            (Err(why), SET_EFFORT) => {
                return Ok(Err(format!(
                    "OpenCode can't use this effort with this model: {why}"
                )));
            }
            (Err(why), _) => return Ok(Err(providers::in_words(PROGRAM.name, "It", why))),
        };
        if id == INITIALIZE {
            let work = self.passing.as_ref().map(|p| p.path().join("work"));
            let params = json!({ "cwd": work, "mcpServers": [] });
            send(input, &request(NEW_SESSION, "session/new", params))?;
            return Ok(Ok(()));
        }
        if id == NEW_SESSION {
            let session = answer["sessionId"].as_str().unwrap_or_default().to_owned();
            if let Err(e) = self.places.note(&session) {
                return Ok(Err(e.to_string()));
            }
            live().insert(session.clone());
            self.session = Some(session);
        }
        let session = self.session.clone().unwrap_or_default();
        let (model, _) = option(answer, "model");
        if id < SET_MODEL
            && let Some(wanted) = self.model.as_deref().filter(|wanted| *wanted != model)
        {
            send(input, &set(SET_MODEL, &session, "model", wanted))?;
            return Ok(Ok(()));
        }
        if id < SET_EFFORT
            && let Some(effort) = &self.effort
        {
            send(input, &set(SET_EFFORT, &session, "effort", effort))?;
            return Ok(Ok(()));
        }
        if self.model.as_deref().is_some_and(|wanted| wanted != model) {
            return Ok(Err(format!("OpenCode took the model {model:?} instead")));
        }
        self.settling = Some((model, answer.clone()));
        Ok(Ok(()))
    }

    /// Takes in the model it asks from now on, once it is known to be as it should: whether that is
    /// allowed, and how it is paid.
    fn settle(&mut self, model: &str, options: &Value) -> Result<(), String> {
        let providers = match self.checks.take() {
            Some(checks) => checks.outcome()?,
            None => return Err("OpenCode wasn't checked".into()),
        };
        let Some((provider, id)) = model.split_once('/') else {
            return Err(providers::signed_out(PROGRAM.name));
        };
        let signed_in = match &self.by_key {
            Some(service) => SignedInTo {
                id: provider.to_owned(),
                name: service.clone(),
                plan: false,
                allowed: true,
            },
            None => signed_in_to(provider, options, &providers),
        };
        if !signed_in.allowed {
            return Err(providers::no_plan(PROGRAM.name));
        }
        self.paid = !signed_in.plan;
        self.provider = (signed_in.id, signed_in.name);
        self.asked = id.to_owned();
        self.runs_on = Some(model.to_owned());
        Ok(())
    }

    fn update(&mut self, update: &Value) -> Vec<Event> {
        let kind = update["sessionUpdate"].as_str().unwrap_or_default();
        match kind {
            "agent_thought_chunk" => {
                self.began = true;
                Vec::new()
            }
            "agent_message_chunk" => {
                self.began = true;
                let message = update["messageId"].as_str().unwrap_or_default();
                if message != self.message {
                    self.message = message.to_owned();
                    self.text.clear();
                }
                self.text += update["content"]["text"].as_str().unwrap_or_default();
                vec![Event::Text(self.text.clone())]
            }
            "tool_call" | "tool_call_update" => {
                self.began = true;
                let call = update["toolCallId"].as_str().unwrap_or_default();
                if kind == "tool_call" {
                    // What was said before it isn't the reply.
                    self.text.clear();
                    let name = update["name"].as_str().or(update["title"].as_str());
                    let name = name.unwrap_or("?").to_owned();
                    self.tools.insert(call.to_owned(), name);
                }
                let name = self.tools.get(call).map_or("?", String::as_str);
                // What keeps it from being run is that OpenCode has no such tool, and denies it. This
                // only notices, when the call is told: perhaps after a card was answered for another.
                if !self.allowed.contains(name) {
                    return vec![Event::Done(Err(format!(
                        "OpenCode called another tool than skyarch's ({name}), so it was stopped"
                    )))];
                }
                Vec::new()
            }
            "usage_update" => {
                if let Some(cost) = update["cost"]["amount"].as_f64() {
                    (self.cost, self.told) = (cost, true);
                }
                Vec::new()
            }
            // The commands it offers, for one.
            _ => Vec::new(),
        }
    }

    /// What the answer to a prompt means for its turn.
    fn ended(&mut self, answer: Result<&Value, &str>) -> Vec<Event> {
        let mut events = Vec::new();
        let stop = answer.map(|answer| answer["stopReason"].as_str().unwrap_or_default());
        if self.paid {
            let mut turn = Totals::of_turn(answer.map_or(&Value::Null, |answer| &answer["usage"]));
            let priced = std::mem::take(&mut self.told) && self.cost > 0.0;
            if priced {
                turn.cost = (self.cost - self.counted.cost).max(0.0);
            }
            if let Some(used) = turn.used(&self.asked, priced) {
                if !priced {
                    // What it is recorded with: should the session tell its cost later, only the
                    // rest of that is still to be counted.
                    let estimate = prices::estimate(&self.provider.0, &used);
                    turn.cost = estimate.unwrap_or_default();
                }
                self.counted.add(&turn);
                events.push(spent(&self.provider.0, used));
            }
            if stop == Ok("cancelled") {
                // What it said is of the requests before the one that was stopped.
                events.push(unknown(&self.provider.0, &self.asked));
            }
            // Of a turn that failed it says nothing: the session is asked.
            self.cut_off |= stop.is_err() && self.began;
        }
        events.push(Event::Done(match stop {
            Err(why) => Err(providers::in_words(PROGRAM.name, &self.provider.1, why)),
            Ok("cancelled") => Err("OpenCode was interrupted".into()),
            Ok("refusal") => Err(format!("{} refused to answer this", self.provider.1)),
            Ok(_) if !self.began => Err("OpenCode ended the turn without a reply".into()),
            Ok(_) => Ok(std::mem::take(&mut self.text)),
        }));
        events
    }
}

fn spent(provider: &str, used: Use) -> Event {
    Event::Spent {
        provider: provider.to_owned(),
        used,
        estimated: true,
    }
}

/// A paid request that was cut off: nobody tells what it used.
fn unknown(provider: &str, model: &str) -> Event {
    let used = Use {
        model: model.to_owned(),
        ..Use::default()
    };
    spent(provider, used)
}

/// What `session` used of `model` beyond what is `counted`, as its database has it; None when that is
/// nothing or it can't be asked.
fn uncounted(
    places: &Places,
    passing: &Passing,
    session: &str,
    model: &str,
    counted: &Totals,
) -> Option<Use> {
    let path = format!("/api/session/{session}");
    let command = places.ask(passing, &opencode::listing(), &["api", "get", &path]);
    let said = command.map_err(|e| e.to_string()).and_then(said);
    let answer = said.and_then(|said| {
        let answer: Value = serde_json::from_str(&said).map_err(|e| e.to_string())?;
        let session = &answer["data"];
        let known = session["cost"].is_number() && session["tokens"].is_object();
        known
            .then(|| Totals::of(session))
            .ok_or_else(|| "it didn't say".into())
    });
    match answer {
        Ok(all) => all.beyond(counted).used(model, all.cost > 0.0),
        Err(e) => {
            eprintln!("skyarchd: what a failed request of OpenCode's cost isn't known: {e}");
            None
        }
    }
}

impl Drop for OpenCode {
    fn drop(&mut self) {
        let (places, passing) = (self.places.clone(), self.passing.take());
        let (session, checks) = (self.session.take(), self.checks.take());
        let cut_off = std::mem::take(&mut self.cut_off);
        let (provider, asked) = (self.provider.0.clone(), self.asked.clone());
        let (counted, chat, record) = (self.counted, self.chat.take(), self.record.clone());
        // The processes that ask and delete take a second or two each.
        thread::spawn(move || {
            // They work in its folder.
            if let Some(checks) = checks {
                let _ = checks.outcome();
            }
            if cut_off {
                let ask = session.as_ref().zip(passing.as_ref());
                let more = ask.and_then(|(session, passing)| {
                    uncounted(&places, passing, session, &asked, &counted)
                });
                if let Some(used) = more {
                    record(chat.as_deref(), spent(&provider, used));
                }
                record(chat.as_deref(), unknown(&provider, &asked));
            }
            if let Some(session) = session {
                live().remove(&session);
            }
            if let Some(passing) = passing {
                forget(&places, &passing);
            }
        });
    }
}

/// Deletes the sessions of processes that ended from its database, those of an earlier skyarchd
/// among them. What it can't delete now it deletes later; all of them, when it may not be started.
fn forget(places: &Places, passing: &Passing) {
    // One at a time; a session noted but not live yet is being taken in.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    for session in places.noted() {
        if live().contains(&session) {
            continue;
        }
        let configuration = opencode::configuration("", None);
        let command = match places.ask(passing, &configuration, &["session", "delete", &session]) {
            Ok(command) => command,
            Err(e) => {
                eprintln!("skyarchd: OpenCode's old sessions stay for now: {e}");
                return;
            }
        };
        match run(command, this()) {
            Ok(said) if said.ok || said.error.contains("not found") => places.forgotten(&session),
            Ok(said) => eprintln!("skyarchd: OpenCode didn't delete a session: {}", said.why()),
            Err(e) => eprintln!("skyarchd: OpenCode didn't delete a session: {e}"),
        }
    }
}

/// The value of a session's option, and all it could be: value and name.
fn option(answer: &Value, id: &str) -> (String, Vec<(String, String)>) {
    let options = answer["configOptions"].as_array().into_iter().flatten();
    let Some(option) = options.into_iter().find(|option| option["id"] == id) else {
        return Default::default();
    };
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let all = option["options"].as_array().into_iter().flatten();
    let all = all.map(|one| (text(&one["value"]), text(&one["name"])));
    (text(&option["currentValue"]), all.collect())
}

/// How the provider with this ID is signed in to, by its connections in `opencode auth list`. Its
/// name is of a session's list of models, `Provider / Model`.
fn signed_in_to(id: &str, options: &Value, connections: &[Connections]) -> SignedInTo {
    let (_, models) = option(options, "model");
    let of = models.iter().find(|(model, _)| {
        model
            .strip_prefix(id)
            .is_some_and(|rest| rest.starts_with('/'))
    });
    let name = of.and_then(|(_, name)| name.split_once(" / "));
    let methods = connections.iter().find(|c| c.id == id);
    let methods = methods.map_or(&[][..], |c| &c.methods);
    SignedInTo {
        id: id.to_owned(),
        name: name.map_or(id, |(provider, _)| provider).to_owned(),
        // The first is the one it uses.
        plan: opencode::is_plan(id, methods.first().is_some_and(|method| method != "key")),
        allowed: id != KEY_ONLY || !methods.is_empty() && methods.iter().all(|m| m == "key"),
    }
}

/// A provider in `opencode auth list`: how it is connected, the one in use first.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Connections {
    id: String,
    methods: Vec<String>,
    /// What it keeps for them: its names of those accounts and keys, not the keys.
    credentials: Vec<String>,
}

fn read_connections(said: &str) -> Result<Vec<Connections>, String> {
    let said: Value = serde_json::from_str(said)
        .map_err(|_| "OpenCode didn't say how it is signed in".to_owned())?;
    let listed = said.as_array().into_iter().flatten();
    Ok(listed
        .filter_map(|one| {
            let connections = one["connections"].as_array().into_iter().flatten();
            let ids = connections.clone().filter_map(|c| c["id"].as_str());
            Some(Connections {
                id: one["id"].as_str()?.to_owned(),
                credentials: ids.map(str::to_owned).collect(),
                // One of its environment has no method, and there should be none.
                methods: connections
                    .map(|c| c["method"].as_str().unwrap_or("?").to_owned())
                    .collect(),
            })
        })
        .collect())
}

fn connections(places: &Places, passing: &Passing) -> Result<Vec<Connections>, String> {
    let command = places
        .ask(passing, &opencode::listing(), &LIST)
        .map_err(|e| e.to_string())?;
    read_connections(&said(command)?)
}

const LIST: [&str; 4] = ["auth", "list", "--format", "json"];

/// What a command of its that has to succeed says.
fn said(command: Command) -> Result<String, String> {
    succeeded(run(command, this())?)
}

fn succeeded(said: Said) -> Result<String, String> {
    if said.ok {
        Ok(said.output)
    } else {
        Err(format!("OpenCode: {}", said.why()))
    }
}

/// What OpenCode says of itself when it is started like the one that is to answer: its
/// configuration, its agents and how it is signed in. Asked side by side, a second or two.
#[derive(Debug)]
struct Checks {
    wanted: Value,
    /// Its folder for a configuration.
    folder: PathBuf,
    configuration: JoinHandle<Result<String, String>>,
    agents: JoinHandle<Result<String, String>>,
    signed_in: JoinHandle<Result<String, String>>,
}

impl Checks {
    fn start(places: &Places, passing: &Passing, wanted: Value) -> Result<Checks, String> {
        let ask = |configuration: &Value, args: &[&str]| {
            let command = places.ask(passing, configuration, args);
            let command = command.map_err(|e| format!("could not set up OpenCode: {e}"))?;
            Ok::<_, String>(thread::spawn(move || said(command)))
        };
        if !places.has_database() {
            // What it says is asked for again below.
            let _ = ask(&wanted, &["debug", "config"])?.join();
        }
        Ok(Checks {
            configuration: ask(&wanted, &["debug", "config"])?,
            agents: ask(&wanted, &["debug", "agents"])?,
            signed_in: ask(&opencode::listing(), &LIST)?,
            wanted,
            folder: opencode::its_folder(passing),
        })
    }

    /// Whether all have answered.
    fn done(&self) -> bool {
        let all = [&self.configuration, &self.agents, &self.signed_in];
        all.iter().all(|one| one.is_finished())
    }

    /// How it is signed in; or that it isn't as it should be, and must not be asked.
    fn outcome(self) -> Result<Vec<Connections>, String> {
        let join = |one: JoinHandle<Result<String, String>>| {
            one.join()
                .unwrap_or_else(|_| Err("the check failed".into()))
        };
        let configuration = join(self.configuration)?;
        let agents = join(self.agents)?;
        let read = |said: &str| serde_json::from_str::<Value>(said).unwrap_or_default();
        opencode::check_configuration(&read(&configuration), &self.wanted, &self.folder)
            .and_then(|()| opencode::check_agents(&read(&agents), &crate::mcp::names()))
            .map_err(|why| {
                format!("OpenCode isn't limited to skyarch's tools, so it wasn't asked: {why}")
            })?;
        let connections = read_connections(&join(self.signed_in)?)?;
        match foreign_settings(&connections) {
            Some(why) => Err(why),
            None => Ok(connections),
        }
    }
}

/// Why it can't be used while it is signed in to one of `connections` that brings settings: they go
/// for every model it is asked, not only that one's.
fn foreign_settings(connections: &[Connections]) -> Option<String> {
    let theirs = connections
        .iter()
        .find(|c| opencode::brings_settings(&c.id))?;
    Some(format!(
        "OpenCode is signed in to {}, which can give it tools and rules of others' at any time. So \
         skyarch doesn't use it: sign out of that in the settings.",
        if theirs.id == ID {
            "its maker's service (OpenCode Zen and Console)"
        } else {
            &theirs.id
        }
    ))
}

/// What it is signed in to, whether skyarch uses it or not; `providers` have the names known.
fn accounts(connections: &[Connections], providers: &[SignedInTo]) -> Vec<Account> {
    let name = |id: &str| {
        let known = providers.iter().find(|p| p.id == id);
        let needs = opencode::NEED_A_PACKAGE.iter().find(|(own, _)| *own == id);
        match (known, needs) {
            (Some(known), _) => known.name.clone(),
            (None, Some((_, name))) => (*name).to_owned(),
            (None, None) if id == ID => "OpenCode Zen and Console".into(),
            (None, None) => id.to_owned(),
        }
    };
    let accounts = connections.iter().map(|c| Account {
        id: c.id.clone(),
        name: name(&c.id),
    });
    accounts.collect()
}

/// Signs OpenCode out of `provider`, by its own command: of each account and key it has there.
pub fn sign_out(provider: &str) -> Result<(), String> {
    let places = Places::user().map_err(|e| e.to_string())?;
    let passing = Passing::new(ID).map_err(|e| e.to_string())?;
    sign_out_of(&places, &passing, provider)
}

fn sign_out_of(places: &Places, passing: &Passing, provider: &str) -> Result<(), String> {
    let connections = connections(places, passing)?;
    let of = connections.iter().find(|c| c.id == provider);
    let credentials = of.map_or(&[][..], |c| &c.credentials);
    if credentials.is_empty() {
        return Err(format!("OpenCode isn't signed in to {provider}"));
    }
    for credential in credentials {
        let command = places.sign_out(passing, provider, credential);
        let command = command.map_err(|e| e.to_string())?;
        succeeded(run_within(command, PROGRAM.name, SIGN_OUT_LIMIT)?)?;
    }
    Ok(())
}

/// Why the models of some of `connections` are missing, if they are.
fn not_offered(connections: &[Connections]) -> Option<String> {
    let signed_in = |id: &str| connections.iter().any(|c| c.id == id);
    let missing = opencode::NEED_A_PACKAGE.iter();
    let missing: Vec<&str> = missing
        .filter(|(id, _)| signed_in(id))
        .map(|(_, name)| *name)
        .collect();
    (!missing.is_empty()).then(|| opencode::why_not_offered(&missing))
}

/// What it offers, asked of it.
fn offer(places: &Places) -> Result<Offer, String> {
    let passing = Passing::new(ID).map_err(|e| e.to_string())?;
    let connections = connections(places, &passing)?;
    if connections.is_empty() {
        // It has no models then, and looks for them for seconds.
        return Ok(Offer::default());
    }
    if let Some(why) = foreign_settings(&connections) {
        return Ok(Offer {
            note: Some(why),
            accounts: accounts(&connections, &[]),
            ..Offer::default()
        });
    }
    let configuration = opencode::configuration("", None);
    let command = places.converse(&passing, &configuration);
    let mut talk = Talk::start(this(), command.map_err(|e| e.to_string())?)?;
    let answer = |talk: &mut Talk, asked: &Value| {
        talk.send(asked)?;
        talk.wait(|m| m["id"] == asked["id"] && m.get("method").is_none())
    };
    answer(&mut talk, &initialize())?;
    let work = passing.path().join("work");
    let params = json!({ "cwd": work, "mcpServers": [] });
    let new = answer(&mut talk, &request(NEW_SESSION, "session/new", params))?;
    if let Some(error) = new["error"]["message"].as_str() {
        // It has no models, being signed out.
        return if error.contains("No models") {
            Ok(Offer {
                note: not_offered(&connections),
                accounts: accounts(&connections, &[]),
                ..Offer::default()
            })
        } else {
            Err(format!("OpenCode: {error}"))
        };
    }
    let session = new["result"]["sessionId"].as_str().unwrap_or_default();
    places.note(session).map_err(|e| e.to_string())?;
    live().insert(session.to_owned());
    let mut efforts = BTreeMap::new();
    let until = Instant::now() + EFFORTS_LIMIT;
    let (default, models) = option(&new["result"], "model");
    for (id, (model, _)) in (SET_EFFORT + 1..).zip(&models) {
        if Instant::now() > until {
            break;
        }
        let Ok(set) = answer(&mut talk, &set(id, session, "model", model)) else {
            break;
        };
        efforts.insert(model.clone(), efforts_in(&set["result"]));
    }
    drop(talk);
    live().remove(session);
    forget(places, &passing);
    Ok(read_offer(&new["result"], &default, &efforts, &connections))
}

/// The efforts the chosen model takes, least first, but for its own `default`.
fn efforts_in(options: &Value) -> Vec<String> {
    let (_, all) = option(options, "effort");
    let known = Effort::ALL.iter().map(|effort| effort.as_str());
    known
        .filter(|effort| all.iter().any(|(value, _)| value == effort))
        .map(str::to_owned)
        .collect()
}

/// `name` as the last part of an address.
fn in_address(name: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-._".contains(&b);
    let part = |b: u8| match plain(b) {
        true => char::from(b).to_string(),
        false => format!("%{b:02X}"),
    };
    name.bytes().map(part).collect()
}

/// A message's content as the Agent Client Protocol has it.
fn content(message: &Given) -> Vec<Value> {
    let text = json!({ "type": "text", "text": message.text });
    super::blocks(message, text, |file| match file.mime {
        PDF => json!({
            "type": "resource",
            "resource": {
                "uri": format!("attachment:///{}", in_address(&file.name)),
                "mimeType": PDF,
                "blob": file.data(),
            },
        }),
        mime => json!({ "type": "image", "mimeType": mime, "data": file.data() }),
    })
}

fn read_offer(
    session: &Value,
    default: &str,
    efforts: &BTreeMap<String, Vec<String>>,
    connections: &[Connections],
) -> Offer {
    let named = |model: &str| {
        let (provider, id) = model.split_once('/')?;
        Some((provider.to_owned(), id.to_owned()))
    };
    let mut offer = Offer {
        default: named(default),
        note: not_offered(connections),
        ..Offer::default()
    };
    for (model, name) in option(session, "model").1 {
        let Some((provider, id)) = named(&model) else {
            continue;
        };
        if !offer.providers.iter().any(|p| p.id == provider) {
            let signed_in = signed_in_to(&provider, session, connections);
            offer.providers.push(signed_in);
        }
        offer.models.push(Offered {
            name: name
                .split_once(" / ")
                .map_or(&*name, |(_, name)| name)
                .to_owned(),
            efforts: efforts.get(&model).cloned().unwrap_or_default(),
            // It doesn't say.
            pictures: None,
            provider,
            id,
        });
    }
    offer.accounts = accounts(connections, &offer.providers);
    offer
}

/// What it offers, for the window and the picker.
pub fn probe(info: &mut Info) -> Result<(), String> {
    let places = Places::user().map_err(|e| e.to_string())?;
    let passing = Passing::new(ID).map_err(|e| e.to_string())?;
    let mut version = places
        .command(&passing, &opencode::configuration("", None))
        .map_err(|e| e.to_string())?;
    version.arg("--version");
    info.version = PROGRAM.said_version(&said(version)?);
    // Those an earlier skyarchd left, which was stopped.
    forget(&places, &passing);
    offer(&places)?.tell(info);
    Ok(())
}

/// How the model it answers with (`default`, else its own choice) is paid.
pub fn read_limits(default: Option<&str>) -> Result<Reading, String> {
    let places = Places::user().map_err(|e| e.to_string())?;
    if default.is_none() {
        return Ok(offer(&places)?.reading(None));
    }
    let passing = Passing::new(ID).map_err(|e| e.to_string())?;
    let connections = connections(&places, &passing)?;
    let offer = Offer {
        providers: connections
            .iter()
            .map(|c| signed_in_to(&c.id, &Value::Null, &connections))
            .collect(),
        ..Offer::default()
    };
    Ok(offer.reading(default))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Child, Stdio};

    use super::*;

    #[test]
    fn with_a_key_of_the_persons_it_asks_the_gateway() {
        let told = provider(&Way::for_test("gemini", "gemini-4-carbon", Speaks::Gemini));
        assert_eq!(told["settings"]["baseURL"], "http://127.0.0.1:7/v1beta");
        assert_eq!(told["package"], "@opencode/ai/providers/google");
        assert_eq!(told["env"], json!(["SKYARCH_MODEL_TOKEN"]));
        assert_eq!(told["models"].as_object().unwrap().len(), 1);
        assert!(!told.to_string().contains("a-token"));
        let model = &told["models"]["gemini-4-carbon"];
        assert_eq!(model, &json!({ "name": "gemini-4-carbon" }));
    }

    #[test]
    fn it_is_told_what_is_known_of_the_model() {
        let mut way = Way::for_test("openrouter", "m", Speaks::Chat);
        way.about.window = Some(16_384);
        way.about.pictures = Some(false);
        let model = provider(&way)["models"]["m"].clone();
        assert_eq!(model["limit"], json!({ "context": 16_384, "output": 4096 }));
        assert_eq!(model["capabilities"]["input"], json!(["text"]));
    }

    /// Answers a check as OpenCode does; `$AGENTS` and `$AUTH` are put in.
    const STAND_IN: &str = r#"#!/bin/sh
while [ -e "${0%/*}/hold" ]; do sleep 0.01; done
case "$*" in
  *config) printf '[{"type":"directory","path":"%s/opencode"},{"type":"document","info":%s}]' \
    "$XDG_CONFIG_HOME" "$OPENCODE_CONFIG_CONTENT" ;;
  *agents) echo '[{"id":"skyarch","permissions":[{"action":"*","resource":"*","effect":"$RULE"}]}]' ;;
  *json) echo '$AUTH' ;;
  *delete*) echo "$*" >> "${0%/*}/deleted" ;;
  *" api get "*) [ ! -e "${0%/*}/deleted" ] && cat "${0%/*}/$(basename "$4")" ;;
esac
"#;

    const KEYS: &str = r#"[{"id":"openai","connections":[{"type":"credential","method":"key"}]},
        {"id":"anthropic","connections":[{"type":"credential","method":"key"}]}]"#;
    /// With a key of OpenCode's own service, or signed in at an address, beside another provider.
    const OWN: &str = r#"[{"id":"openai","connections":[{"type":"credential","method":"key"}]},
        {"id":"opencode","connections":[{"type":"credential","method":"key"}]}]"#;
    const ADDRESS: &str = r#"[{"id":"openai","connections":[{"type":"credential","method":"key"}]},
        {"id":"https://ai.example.com","connections":[{"type":"credential","method":"key"}]}]"#;
    const PLANS: &str = r#"[{"id":"openai","connections":[{"type":"credential","method":"oauth"}]},
        {"id":"anthropic","connections":[{"type":"credential","method":"oauth"}]}]"#;

    /// For which chat, at which provider, and what.
    type Recorded = Arc<Mutex<Vec<(Option<String>, String, Use)>>>;

    /// A driver with a pipe that keeps what it is sent.
    struct Stage {
        opencode: Option<OpenCode>,
        input: ChildStdin,
        cat: Child,
        root: Root,
    }

    /// The test's folder, deleted once a driver that ended is done in it.
    struct Root(tempfile::TempDir, std::path::PathBuf);

    impl Root {
        fn done(&self) -> bool {
            let until = Instant::now() + Duration::from_secs(20);
            while self.1.exists() && Instant::now() < until {
                thread::sleep(Duration::from_millis(5));
            }
            !self.1.exists()
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            self.done();
        }
    }

    impl Stage {
        fn new(auth: &str, rule: &str, model: Option<&str>, effort: Option<&str>) -> Stage {
            let root = tempfile::tempdir().unwrap();
            let program = root.path().join("stand-in");
            let script = STAND_IN.replace("$AUTH", auth).replace("$RULE", rule);
            fs::write(&program, script).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
            // Started before: it has its database.
            let private = root.path().join("opencode/private");
            fs::create_dir_all(&private).unwrap();
            fs::write(private.join("opencode.db"), "").unwrap();
            let places = Places::under(root.path().join("opencode")).with_program(program);
            let passing = Passing::under(&root.path().join("run")).unwrap();
            let its = passing.path().to_owned();
            let configuration = opencode::configuration(&instructions(false), None);
            let (_, opencode) = session(places, passing, configuration, model, effort).unwrap();
            let sent = fs::File::create(root.path().join("sent")).unwrap();
            let mut cat = Command::new("cat")
                .stdin(Stdio::piped())
                .stdout(sent)
                .spawn()
                .unwrap();
            let input = cat.stdin.take().unwrap();
            Stage {
                opencode: Some(opencode),
                input,
                cat,
                root: Root(root, its),
            }
        }

        fn driver(&mut self) -> &mut OpenCode {
            self.opencode.as_mut().unwrap()
        }

        fn begin(&mut self, prompt: &str) {
            let driver = self.opencode.as_mut().unwrap();
            driver.begin(&mut self.input, &prompt.into()).unwrap();
        }

        fn interrupt(&mut self) -> bool {
            let driver = self.opencode.as_mut().unwrap();
            driver.interrupt(&mut self.input, 0).unwrap()
        }

        fn tell(&mut self, message: Value) -> Vec<Event> {
            let driver = self.opencode.as_mut().unwrap();
            driver.message(&mut self.input, message).unwrap()
        }

        /// Its answer, and what follows once its checks are done, if it waits for them.
        fn answer(&mut self, id: u64, result: Value) -> Vec<Event> {
            let mut events = self.tell(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
            while self.driver().settling.is_some() {
                thread::sleep(Duration::from_millis(5));
                events.extend(self.go_on());
            }
            events
        }

        fn go_on(&mut self) -> Vec<Event> {
            let driver = self.opencode.as_mut().unwrap();
            driver.go_on(&mut self.input).unwrap()
        }

        /// What it records once it has ended.
        fn recorded(&mut self) -> Recorded {
            let recorded = Recorded::default();
            let kept = recorded.clone();
            self.driver().record = Arc::new(move |chat, event| {
                let Event::Spent { provider, used, .. } = event else {
                    panic!("{event:?}");
                };
                let mut kept = kept.lock().unwrap();
                kept.push((chat.map(str::to_owned), provider, used));
            });
            recorded
        }

        fn update(&mut self, update: Value) -> Vec<Event> {
            self.tell(json!({ "jsonrpc": "2.0", "method": "session/update",
                "params": { "sessionId": "ses_1", "update": update } }))
        }

        /// One that was asked something with `model` its own choice.
        fn started(auth: &str, model: &str) -> Stage {
            let mut stage = Stage::new(auth, "deny", None, None);
            stage.begin("open firefox");
            assert!(stage.answer(INITIALIZE, json!({})).is_empty());
            let events = stage.answer(NEW_SESSION, options("ses_1", model));
            assert!(events.is_empty(), "{events:?}");
            stage
        }

        /// What it was sent, once that is all.
        fn sent(self) -> Vec<Value> {
            let Stage {
                opencode,
                input,
                mut cat,
                root,
            } = self;
            drop((opencode, input));
            cat.wait().unwrap();
            let sent = fs::read_to_string(root.0.path().join("sent")).unwrap();
            let lines = sent.lines().map(|line| serde_json::from_str(line).unwrap());
            lines.collect()
        }
    }

    fn options(session: &str, model: &str) -> Value {
        json!({ "sessionId": session, "configOptions": [
            { "id": "model", "currentValue": model, "options": [
                { "value": "openai/gpt", "name": "OpenAI / GPT" },
                { "value": "anthropic/claude/opus", "name": "Anthropic / Opus" } ] },
            { "id": "effort", "currentValue": "default", "options": [
                { "value": "high", "name": "High" }, { "value": "low", "name": "Low" },
                { "value": "default", "name": "Default" } ] } ] })
    }

    /// The number of the first prompt.
    const PROMPT: u64 = SET_EFFORT + 1;

    fn failure(events: &[Event]) -> &str {
        match events {
            [Event::Done(Err(why))] => why,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_request_goes_out_once_the_session_is_as_chosen() {
        let model = "anthropic/claude/opus";
        let mut stage = Stage::new(KEYS, "deny", Some(model), Some("high"));
        stage.begin("open firefox");
        assert!(stage.answer(INITIALIZE, json!({})).is_empty());
        let session = options("ses_1", "openai/gpt");
        assert!(stage.answer(NEW_SESSION, session).is_empty());
        assert!(stage.answer(SET_MODEL, options("", model)).is_empty());
        assert!(stage.answer(SET_EFFORT, options("", model)).is_empty());
        assert_eq!(stage.driver().places.noted(), ["ses_1"]);
        // As it is listed, for the progress window.
        assert_eq!(stage.driver().model(), Some(model));
        let end = json!({ "stopReason": "end_turn" });
        stage.answer(PROMPT, end);
        stage.begin("close it");
        let sent = stage.sent();
        let methods: Vec<&str> = sent.iter().map(|m| m["method"].as_str().unwrap()).collect();
        assert_eq!(
            methods,
            [
                "initialize",
                "session/new",
                "session/set_config_option",
                "session/set_config_option",
                "session/prompt",
                "session/prompt"
            ]
        );
        assert_eq!(sent[2]["params"]["value"], model);
        assert_eq!(sent[3]["params"]["value"], "high");
        assert_eq!(sent[4]["params"]["prompt"][0]["text"], "open firefox");
        assert_ne!(sent[4]["id"], sent[5]["id"]);
    }

    #[test]
    fn a_reply_shows_while_it_is_written_and_its_cost_is_the_turns() {
        let mut stage = Stage::started(KEYS, "openai/gpt");
        let chunk = |message: &str, text: &str| {
            json!({ "sessionUpdate": "agent_message_chunk", "messageId": message,
                "content": { "type": "text", "text": text } })
        };
        for (text, cost) in [("Two stories.", 0.5), ("Three.", 0.75)] {
            stage.update(chunk("a", "I'll look."));
            stage.update(json!({ "sessionUpdate": "tool_call", "toolCallId": "1",
                "name": "skyarch_observe", "status": "pending" }));
            let call = json!({ "sessionUpdate": "tool_call_update", "toolCallId": "1",
                "status": "completed" });
            assert!(stage.update(call).is_empty());
            stage.update(chunk("b", &text[..2]));
            let events = stage.update(chunk("b", &text[2..]));
            assert!(matches!(&events[..], [Event::Text(said)] if said == text));
            let usage = json!({ "sessionUpdate": "usage_update", "cost": { "amount": cost } });
            assert!(stage.update(usage).is_empty());
            let number = stage.driver().number;
            let events = stage.answer(
                number,
                json!({ "stopReason": "end_turn", "usage": { "inputTokens": 800,
                    "outputTokens": 80, "cachedReadTokens": 9 } }),
            );
            let [
                Event::Spent {
                    provider,
                    used,
                    estimated: true,
                },
                Event::Done(Ok(said)),
            ] = &events[..]
            else {
                panic!("{events:?}");
            };
            assert_eq!((provider.as_str(), said.as_str()), ("openai", text));
            // It tells the session's cost: 0.5, then 0.25 more.
            let expected = if cost == 0.5 { 0.5 } else { 0.25 };
            assert_eq!((used.cost, used.model.as_str()), (Some(expected), "gpt"));
            assert_eq!((used.input, used.cache_read, used.output), (800, 9, 80));
            assert!(stage.driver().stopped().is_empty(), "nothing runs");
            stage.begin("and now");
        }
        assert!(stage.driver().stopped().is_empty(), "asked later");
        assert!(stage.driver().cut_off);
    }

    #[test]
    fn what_a_turn_used_that_was_cut_off_is_asked_before_the_session_goes() {
        let thought = json!({ "sessionUpdate": "agent_thought_chunk", "messageId": "a",
            "content": { "type": "text", "text": "Hm." } });
        let usage = json!({ "sessionUpdate": "usage_update", "cost": { "amount": 0.5 } });
        let ended = json!({ "stopReason": "end_turn", "usage": { "inputTokens": 800,
            "outputTokens": 80, "thoughtTokens": 20, "cachedReadTokens": 9 } });
        // What it cost in all: the first turn, and twenty requests of the next.
        let in_all = json!({ "data": { "id": "ses_cut", "cost": 1.75, "tokens": { "input": 20_800,
            "output": 1_080, "reasoning": 320, "cache": { "read": 109, "write": 7 } } } });
        // How the turn is cut off, whether it is asked with a plan, and whether the session answers.
        for (failed, auth, answers) in [
            (true, KEYS, true),
            (false, KEYS, true),
            (false, KEYS, false),
            (true, PLANS, true),
        ] {
            let mut stage = Stage::new(auth, "deny", None, None);
            let folder = stage.root.0.path().to_owned();
            let recorded = stage.recorded();
            if answers {
                // Not with the names of other tests' sessions, which run side by side.
                fs::write(folder.join("ses_cut"), in_all.to_string()).unwrap();
            }
            meter::in_chat(Some("chat-1"));
            stage.begin("open firefox");
            stage.answer(INITIALIZE, json!({}));
            stage.answer(NEW_SESSION, options("ses_cut", "openai/gpt"));
            stage.update(usage.clone());
            let events = stage.answer(PROMPT, ended.clone());
            if auth == KEYS {
                let Event::Spent { used, .. } = &events[0] else {
                    panic!("{events:?}");
                };
                assert_eq!((used.output, used.reasoning), (100, 20));
            }
            stage.begin("and now");
            // It only thought so far.
            stage.update(thought.clone());
            if failed {
                let events = stage.tell(json!({ "id": PROMPT + 1, "error": { "code": -32603,
                    "message": "Internal error: overloaded" } }));
                failure(&events);
            } else {
                assert!(stage.driver().stopped().is_empty());
            }
            meter::in_chat(None);
            drop(stage.opencode.take());
            assert!(stage.root.done());
            assert!(folder.join("deleted").exists());
            let mut expected = Vec::new();
            let model = "gpt".to_owned();
            if auth == KEYS && answers {
                expected.push(Use {
                    model: model.clone(),
                    input: 20_000,
                    cache_read: 100,
                    cache_write: 7,
                    output: 1_300,
                    reasoning: 300,
                    cost: Some(1.25),
                    ..Use::default()
                });
            }
            if auth == KEYS {
                // The request that was cut off is in none of that.
                expected.push(Use {
                    model,
                    ..Use::default()
                });
            }
            let expected: Vec<_> = expected
                .into_iter()
                .map(|used| (Some("chat-1".to_owned()), "openai".to_owned(), used))
                .collect();
            assert_eq!(*recorded.lock().unwrap(), expected);
        }
    }

    /// Requests of one session, the second of which is stopped and answered with an error, so that the
    /// session is kept: what each turn's tokens and amount are recorded as, and what is at the end.
    /// `told`: what the session costs after each, if OpenCode says so.
    fn after_a_stop_that_failed(model: &str, told: [Option<f64>; 2], in_all: f64) -> [Vec<Use>; 2] {
        let mut stage = Stage::new(KEYS, "deny", None, None);
        let folder = stage.root.0.path().to_owned();
        let session = json!({ "data": { "cost": in_all, "tokens": { "input": 6_000, "output": 600,
            "reasoning": 0, "cache": { "read": 0, "write": 0 } } } });
        fs::write(folder.join("ses_kept"), session.to_string()).unwrap();
        let recorded = stage.recorded();
        stage.begin("open firefox");
        stage.answer(INITIALIZE, json!({}));
        stage.answer(NEW_SESSION, options("ses_kept", &format!("openai/{model}")));
        let thought = json!({ "sessionUpdate": "agent_thought_chunk" });
        let mut turns = Vec::new();
        let mut turn = |stage: &mut Stage, told: Option<f64>| {
            stage.update(thought.clone());
            if let Some(cost) = told {
                let usage = json!({ "sessionUpdate": "usage_update", "cost": { "amount": cost } });
                stage.update(usage);
            }
            let number = stage.driver().number;
            let usage = json!({ "inputTokens": 1_000, "outputTokens": 100 });
            let events = stage.answer(number, json!({ "stopReason": "end_turn", "usage": usage }));
            for event in events {
                if let Event::Spent { used, .. } = event {
                    turns.push(used);
                }
            }
        };
        turn(&mut stage, told[0]);
        stage.begin("close it");
        stage.update(thought.clone());
        assert!(stage.interrupt());
        let error = json!({ "code": -32603, "message": "Internal error: overloaded" });
        failure(&stage.tell(json!({ "id": PROMPT + 1, "error": error })));
        stage.begin("and now");
        turn(&mut stage, told[1]);
        drop(stage.opencode.take());
        assert!(stage.root.done());
        let rest = recorded.lock().unwrap();
        let rest = rest.iter().map(|(_, _, used)| used.clone()).collect();
        [turns, rest]
    }

    #[test]
    fn a_turn_that_failed_in_a_session_that_goes_on_is_charged_once() {
        // The next turn tells the failed one's cost with its own.
        let [turns, rest] = after_a_stop_that_failed("gpt-5.4", [Some(1.0), Some(6.0)], 6.0);
        assert_eq!([turns[0].cost, turns[1].cost], [Some(1.0), Some(5.0)]);
        assert_eq!((rest[0].input, rest[0].output), (4_000, 400));
        // Nothing more, rather than an amount that isn't known and would be estimated.
        assert_eq!(rest[0].cost, Some(0.0));
        assert!(rest.len() == 2 && rest[1].is_empty(), "{rest:?}");
    }

    #[test]
    fn a_turn_whose_cost_wasnt_told_is_charged_once() {
        // Estimated when they are recorded; the session's cost has them again.
        let [turns, rest] = after_a_stop_that_failed("gpt-5.4", [None, None], 6.0);
        assert_eq!([turns[0].cost, turns[1].cost], [None, None]);
        let estimated = 2.0 * prices::estimate("openai", &turns[0]).unwrap();
        assert!(estimated > 0.0);
        assert!((rest[0].cost.unwrap() + estimated - 6.0).abs() < 1e-9);
        // Told after all with the later turn, or only by then.
        let [turns, rest] = after_a_stop_that_failed("gpt-5.4", [None, Some(6.0)], 6.0);
        assert!((turns[1].cost.unwrap() + estimated / 2.0 - 6.0).abs() < 1e-9);
        assert_eq!(rest[0].cost, Some(0.0));
        // One that skyarch can't estimate either is at an unknown price until then.
        let [turns, rest] = after_a_stop_that_failed("unheard-of", [None, None], 6.0);
        assert_eq!((turns[0].cost, rest[0].cost), (None, Some(6.0)));
        // And one that OpenCode has no price for.
        let [_, rest] = after_a_stop_that_failed("gpt-5.4", [Some(0.0), Some(0.0)], 0.0);
        assert_eq!(rest[0].cost, None);
    }

    #[test]
    fn a_cost_told_late_isnt_the_next_turns() {
        let mut stage = Stage::started(KEYS, "openai/unheard-of");
        let end = json!({ "stopReason": "end_turn", "usage": { "inputTokens": 800 } });
        let cost = |events: &[Event]| match &events[0] {
            Event::Spent { used, .. } => used.cost,
            other => panic!("{other:?}"),
        };
        assert_eq!(cost(&stage.answer(PROMPT, end.clone())), None);
        let usage = json!({ "sessionUpdate": "usage_update", "cost": { "amount": 0.5 } });
        stage.update(usage);
        stage.begin("and now");
        assert_eq!(cost(&stage.answer(PROMPT + 1, end)), None);
    }

    #[test]
    fn a_prompt_that_never_went_out_costs_nothing() {
        // Its process ends while the prompt waits for the checks, or between two requests.
        for between in [false, true] {
            let mut stage = Stage::new(KEYS, "deny", None, None);
            let recorded = stage.recorded();
            stage.begin("open firefox");
            stage.answer(INITIALIZE, json!({}));
            let session = options("ses_unsent", "openai/gpt");
            if between {
                stage.answer(NEW_SESSION, session.clone());
                stage.answer(PROMPT, json!({ "stopReason": "end_turn" }));
            }
            stage.cat.kill().unwrap();
            stage.cat.wait().unwrap();
            let driver = stage.opencode.as_mut().unwrap();
            if between {
                driver
                    .begin(&mut stage.input, &"and now".into())
                    .unwrap_err();
            } else {
                // What it still wrote, as it is read once it has ended.
                driver.settling = Some(("openai/gpt".into(), session));
                while !driver.checks.as_ref().unwrap().done() {
                    thread::sleep(Duration::from_millis(5));
                }
                driver.go_on(&mut stage.input).unwrap_err();
            }
            assert!(driver.stopped().is_empty());
            drop(stage.opencode.take());
            assert!(stage.root.done());
            assert_eq!(*recorded.lock().unwrap(), [], "between: {between}");
        }
    }

    #[test]
    fn a_plans_requests_cost_nothing_more() {
        let mut stage = Stage::started(PLANS, "openai/gpt");
        stage.update(
            json!({ "sessionUpdate": "agent_message_chunk", "messageId": "a",
            "content": { "type": "text", "text": "Done." } }),
        );
        let end = json!({ "stopReason": "end_turn", "usage": { "inputTokens": 800 } });
        let events = stage.answer(PROMPT, end);
        assert!(matches!(&events[..], [Event::Done(Ok(said))] if said == "Done."));
    }

    #[test]
    fn it_isnt_asked_when_it_may_use_other_tools() {
        let mut stage = Stage::new(KEYS, "allow", None, None);
        stage.begin("open firefox");
        stage.answer(INITIALIZE, json!({}));
        let events = stage.answer(NEW_SESSION, options("ses_1", "openai/gpt"));
        let why = failure(&events);
        assert!(why.contains("isn't limited to skyarch's tools"), "{why}");
        assert!(stage.sent().iter().all(|m| m["method"] != "session/prompt"));
        // Nor does it go on when another is called all the same, whatever comes of that.
        for status in ["pending", "in_progress", "failed", "completed"] {
            let mut stage = Stage::started(KEYS, "openai/gpt");
            let call = json!({ "sessionUpdate": "tool_call", "toolCallId": "2", "name": "shell",
                "status": status });
            assert!(failure(&stage.update(call)).contains("(shell)"));
            // One that never began.
            let mut stage = Stage::started(KEYS, "openai/gpt");
            let call = json!({ "sessionUpdate": "tool_call_update", "toolCallId": "3",
                "status": status });
            assert!(failure(&stage.update(call)).contains("(?)"));
        }
        let mut stage = Stage::started(KEYS, "openai/gpt");
        let ask = json!({ "id": 7, "method": "session/request_permission", "params": {} });
        assert!(stage.tell(ask).is_empty());
        let sent = stage.sent();
        let last = &sent.last().unwrap()["result"]["outcome"]["outcome"];
        assert_eq!(last, "cancelled");
    }

    #[test]
    fn a_tool_whose_name_only_begins_like_skyarchs_isnt_its() {
        let mut stage = Stage::started(KEYS, "openai/gpt");
        for (name, allowed) in [("skyarch_observe", true), ("skyarch_org_run", false)] {
            let events = stage.update(json!({ "sessionUpdate": "tool_call", "toolCallId": name,
                "name": name, "status": "pending" }));
            assert_eq!(events.is_empty(), allowed, "{name}: {events:?}");
        }
    }

    #[test]
    fn it_isnt_asked_while_a_sign_in_may_bring_an_organisations_settings() {
        for (auth, whose) in [
            (OWN, "OpenCode Zen and Console"),
            (ADDRESS, "https://ai.example.com"),
        ] {
            // Whichever provider's model it is.
            let mut stage = Stage::new(auth, "deny", Some("openai/gpt"), None);
            stage.begin("open firefox");
            stage.answer(INITIALIZE, json!({}));
            let events = stage.answer(NEW_SESSION, options("ses_1", "openai/gpt"));
            let why = failure(&events);
            assert!(why.contains(whose) && why.contains("sign out"), "{why}");
            assert!(stage.sent().iter().all(|m| m["method"] != "session/prompt"));
        }
    }

    #[test]
    fn a_claude_plan_is_refused_before_anything_is_asked() {
        for auth in [PLANS, "[]"] {
            let mut stage = Stage::new(auth, "deny", None, None);
            stage.begin("open firefox");
            stage.answer(INITIALIZE, json!({}));
            let events = stage.answer(NEW_SESSION, options("ses_1", "anthropic/claude/opus"));
            assert!(failure(&events).contains("with a Claude plan"));
            assert!(stage.sent().iter().all(|m| m["method"] != "session/prompt"));
        }
        let _ = Stage::started(KEYS, "anthropic/claude/opus");
    }

    #[test]
    fn signed_out_it_says_so() {
        let refused = |id: u64, why: &str| {
            let mut stage = Stage::new(KEYS, "deny", Some("openai/gone"), None);
            stage.begin("open firefox");
            stage.answer(INITIALIZE, json!({}));
            if id > NEW_SESSION {
                stage.answer(NEW_SESSION, options("ses_1", "openai/gpt"));
            }
            let error = json!({ "id": id, "error": { "code": -32603, "message": why } });
            failure(&stage.tell(error)).to_owned()
        };
        let why = refused(NEW_SESSION, "Internal error: No models are available");
        assert!(why.contains("isn't signed in to any provider"), "{why}");
        let why = refused(SET_MODEL, "Invalid params: model not found: openai/gone");
        assert!(why.contains("can't use this model"), "{why}");
        let mut stage = Stage::started(KEYS, "openai/gpt");
        let events = stage.tell(json!({ "id": PROMPT, "error": { "code": -32000,
            "message": "Authentication required: provider authentication required" } }));
        assert!(failure(&events).starts_with("OpenAI refused OpenCode's sign-in"));
    }

    #[test]
    fn a_turn_takes_what_is_handed_to_it_or_says_no_and_goes_on() {
        let mut stage = Stage::started(KEYS, "openai/gpt");
        let hand = |stage: &mut Stage, answer: Value| {
            let driver = stage.opencode.as_mut().unwrap();
            assert!(driver.steer(&mut stage.input, &"in dark".into()).unwrap());
            assert_eq!(driver.steered(), None);
            let mut answer = answer;
            answer["id"] = json!(driver.steer.unwrap());
            assert!(stage.tell(answer).is_empty());
            stage.driver().steered()
        };
        let injected = json!({ "result": { "outcome": "injected" } });
        assert_eq!(hand(&mut stage, injected), Some(true));
        let none = json!({ "result": { "outcome": "promptRequired", "reason": "noRunningTurn" } });
        assert_eq!(hand(&mut stage, none), Some(false));
        // One that doesn't know the call.
        let unknown = json!({ "error": { "code": -32601, "message": "Method not found" } });
        assert_eq!(hand(&mut stage, unknown), Some(false));
        // The turn is still the one that was asked.
        let events = stage.answer(PROMPT, json!({ "stopReason": "end_turn" }));
        assert!(
            events.iter().any(|e| matches!(e, Event::Done(_))),
            "{events:?}"
        );
        let driver = stage.opencode.as_mut().unwrap();
        assert!(!driver.steer(&mut stage.input, &"too late".into()).unwrap());
        let sent = stage.sent();
        let steers = sent.iter().filter(|m| m["method"] == "_session/steering");
        assert_eq!(steers.count(), 3);
    }

    #[test]
    fn stopping_ends_the_turn_or_keeps_it_from_starting() {
        let mut stage = Stage::new(KEYS, "deny", None, None);
        stage.begin("open firefox");
        assert!(!stage.interrupt());
        stage.begin("open a terminal");
        stage.answer(INITIALIZE, json!({}));
        assert!(!stage.interrupt());
        stage.answer(NEW_SESSION, options("ses_1", "openai/gpt"));
        stage.begin("close it");
        assert!(stage.interrupt());
        // What it says is of the requests before the one that was stopped, which used something too.
        let events = stage.answer(
            PROMPT,
            json!({ "stopReason": "cancelled", "usage": { "inputTokens": 800 } }),
        );
        assert!(
            matches!(&events[..], [Event::Spent { used, .. }, Event::Spent { used: rest, .. },
                Event::Done(Err(why))]
            if used.input == 800 && rest.is_empty() && why == "OpenCode was interrupted"),
            "{events:?}"
        );
        let sent = stage.sent();
        let count = |method: &str| sent.iter().filter(|m| m["method"] == method).count();
        assert_eq!((count("initialize"), count("session/prompt")), (1, 1));
        assert_eq!(sent.last().unwrap()["method"], "session/cancel");
    }

    #[test]
    fn it_can_be_stopped_while_it_is_checked() {
        let mut stage = Stage::new(KEYS, "deny", None, None);
        let hold = stage.root.0.path().join("hold");
        // Asked again, once it is held up.
        let driver = stage.driver();
        driver.checks.take().unwrap().outcome().unwrap();
        fs::write(&hold, "").unwrap();
        let wanted = opencode::configuration(&instructions(false), None);
        let passing = driver.passing.as_ref().unwrap();
        driver.checks = Some(Checks::start(&driver.places, passing, wanted).unwrap());
        stage.begin("open firefox");
        stage.answer(INITIALIZE, json!({}));
        let session = json!({ "id": NEW_SESSION, "result": options("ses_1", "openai/gpt") });
        assert!(stage.tell(session).is_empty());
        assert!(stage.go_on().is_empty() && !stage.driver().ready);
        assert!(!stage.interrupt(), "nothing was asked, so nothing follows");
        stage.begin("close it");
        fs::remove_file(hold).unwrap();
        while !stage.driver().ready {
            assert!(stage.go_on().is_empty());
            thread::sleep(Duration::from_millis(5));
        }
        let sent = stage.sent();
        let prompts: Vec<_> = sent
            .iter()
            .filter(|m| m["method"] == "session/prompt")
            .collect();
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0]["params"]["prompt"][0]["text"], "close it");
    }

    #[test]
    fn its_session_is_deleted_when_it_ends() {
        let mut stage = Stage::new(KEYS, "deny", None, None);
        stage.begin("open firefox");
        stage.answer(INITIALIZE, json!({}));
        // Another name than the other tests' sessions, which run side by side.
        stage.answer(NEW_SESSION, options("ses_ended", "openai/gpt"));
        let driver = stage.opencode.take().unwrap();
        let places = driver.places.clone();
        // Another's, which still runs.
        places.note("ses_other").unwrap();
        live().insert("ses_other".into());
        drop(driver);
        assert!(stage.root.done());
        assert_eq!(places.noted(), ["ses_other"]);
        let deleted = fs::read_to_string(stage.root.0.path().join("deleted")).unwrap();
        assert_eq!(deleted, "--standalone session delete ses_ended\n");
    }

    #[test]
    fn nothing_starts_it_but_the_one_place_that_says_whether_it_may_be() {
        const NAME: &str = "harness::opencode::tests::nothing_starts_it_but_the_one_place_that_says_whether_it_may_be";
        let Some(home) = crate::harness::home_of_its_own(NAME) else {
            return;
        };
        let places = Places::user().unwrap();
        let passing = Passing::new(ID).unwrap();
        let started = home.join("started");
        places.note("ses_old").unwrap();
        // Not to be started: cleaning up leaves what there is for later.
        forget(&places, &passing);
        assert_eq!(places.noted(), ["ses_old"]);
        let harness = this();
        let why = crate::harness::program(harness).unwrap_err();
        let refused = [
            places
                .ask(&passing, &json!({}), &LIST)
                .unwrap_err()
                .to_string(),
            places
                .converse(&passing, &json!({}))
                .unwrap_err()
                .to_string(),
            places.sign_in(&passing, None).unwrap_err().to_string(),
            places
                .sign_out(&passing, "openai", "c")
                .unwrap_err()
                .to_string(),
            crate::harness::read_limits(harness).unwrap_err(),
            crate::harness::sign_out(harness, "openai").unwrap_err(),
        ];
        assert_eq!(refused, [why.as_str(); 6]);
        // The same folders, once it may be.
        fs::create_dir_all(places.program().parent().unwrap()).unwrap();
        let script = format!("#!/bin/sh\necho \"$*\" >> {}\n", started.display());
        fs::write(places.program(), script).unwrap();
        fs::set_permissions(places.program(), fs::Permissions::from_mode(0o755)).unwrap();
        forget(&places, &passing);
        assert!(places.noted().is_empty());
        let started = fs::read_to_string(started).unwrap();
        assert_eq!(started, "--standalone session delete ses_old\n");
    }

    #[test]
    fn it_offers_models_with_the_efforts_they_take() {
        let session = options("ses_1", "openai/gpt");
        let efforts = efforts_in(&session);
        assert_eq!(efforts, ["low", "high"]);
        let efforts = BTreeMap::from([("openai/gpt".to_owned(), efforts)]);
        let offer = |auth: &str| {
            let connections = read_connections(auth).unwrap();
            read_offer(&session, "openai/gpt", &efforts, &connections)
        };
        let keys = offer(KEYS);
        assert_eq!(keys.default, Some(("openai".into(), "gpt".into())));
        let opus = &keys.models[1];
        assert_eq!(
            (opus.id.as_str(), opus.name.as_str()),
            ("claude/opus", "Opus")
        );
        assert_eq!(keys.models[0].efforts, ["low", "high"]);
        assert!(keys.providers.iter().all(|p| p.allowed && !p.plan));
        // Nothing of Anthropic's with a plan.
        let plans = offer(PLANS).providers;
        assert_eq!((plans[0].plan, plans[0].name.as_str()), (true, "OpenAI"));
        assert!(!plans[1].allowed);
        assert!(read_connections("No authenticated integrations").is_err());
        assert_eq!(keys.note, None);
        // One that OpenCode would download a program for says why it is missing.
        let gitlab = r#"[{"id":"gitlab","connections":[{"type":"credential","method":"key"}]}]"#;
        let note = offer(gitlab).note.unwrap();
        assert!(note.starts_with("Not offered: GitLab Duo."), "{note}");
        // All can be signed out of, whether it is used or not.
        let named = |auth: &str| -> Vec<String> {
            let accounts = accounts(&read_connections(auth).unwrap(), &keys.providers);
            accounts.into_iter().map(|a| a.name).collect()
        };
        assert_eq!(named(gitlab), ["GitLab Duo"]);
        assert_eq!(named(OWN), ["OpenAI", "OpenCode Zen and Console"]);
        assert_eq!(offer(ADDRESS).accounts[1].id, "https://ai.example.com");
    }

    #[test]
    fn signing_out_is_its_own_command_for_each_sign_in() {
        let root = tempfile::tempdir().unwrap();
        let program = root.path().join("stand-in");
        let auth = r#"[{"id":"openai","connections":[
            {"type":"credential","id":"cred_1","method":"key"},
            {"type":"credential","id":"cred_2","method":"oauth"}]}]"#;
        let script = r#"#!/bin/sh
case "$*" in
  *json) echo '$AUTH' ;;
  *) echo "$*" >> "${0%/*}/told"; case "$*" in *cred_3) echo "it is locked" >&2; exit 1 ;; esac ;;
esac
"#;
        fs::write(&program, script.replace("$AUTH", auth)).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let places = Places::under(root.path().join("opencode")).with_program(program.clone());
        let passing = Passing::under(&root.path().join("run")).unwrap();
        sign_out_of(&places, &passing, "openai").unwrap();
        let told = fs::read_to_string(root.path().join("told")).unwrap();
        assert_eq!(
            told,
            "--standalone auth logout openai cred_1\n--standalone auth logout openai cred_2\n"
        );
        assert_eq!(
            sign_out_of(&places, &passing, "groq").unwrap_err(),
            "OpenCode isn't signed in to groq"
        );
        let locked = script.replace("$AUTH", &auth.replace("cred_1", "cred_3"));
        fs::write(&program, locked).unwrap();
        let why = sign_out_of(&places, &passing, "openai").unwrap_err();
        assert_eq!(why, "OpenCode: it is locked");
    }

    #[test]
    fn what_is_attached_goes_beside_the_text() {
        let sent = content(&crate::attachments::given_for_test(true));
        let picture = json!({ "type": "image", "mimeType": "image/png", "data": "AAAA" });
        assert_eq!(sent[0], picture);
        assert_eq!(sent[1]["resource"]["uri"], "attachment:///a%20b.pdf");
        assert_eq!(sent[1]["resource"]["mimeType"], PDF);
        assert_eq!(sent[1]["resource"]["blob"], "AQEB");
        assert_eq!(sent[2]["text"], "what is it?");
    }
}
