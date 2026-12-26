//! Codex, headless: `codex app-server`, JSON-RPC over standard input and output (without the
//! `jsonrpc` field). The daemon initializes it, starts a thread with skyarch's MCP server, and
//! sends each request as a turn; the turn's last agent message is the reply.
//!
//! Codex's own tools that act on the computer are turned off (its shell, computer use, the
//! browser, apps, plugins), it runs in a read-only sandbox, and its approval policy is `never`, so
//! anything that would need its approval fails. Requests for approval that come anyway are
//! declined: actions go through skyarch's tools and the daemon's approvals. Its web search stays on: it
//! runs at OpenAI, in OpenAI's index.
//!
//! It is OpenAI's unmodified Codex, in a copy and folders of skyarch's own (`skyarch_models::codex`).
//!
//! **Signing in.** Its sign-in is in `~/.local/share/skyarch/codex/config/auth.json`, never in the
//! keyring; a Codex that the user installed has its own elsewhere. The file's time tells when it was
//! made or renewed. How long it lasts isn't documented, so not known; Codex renews it by itself.
//!
//! **Usage limits** are app-server's own: `account/rateLimits/read` answers with all of them
//! ([`read_limits`], and after a turn in the running session), and
//! `account/rateLimits/updated` tells those that moved during a turn ([`limits`]). A limit's
//! windows are told by their length, never by being `primary` or `secondary`: plans differ in
//! which they have.
//!
//! **Spend.** `thread/tokenUsage/updated` tells the tokens after each model request. They are
//! money when Codex is signed in with an API key, or asks another provider than OpenAI.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command};
use std::time::Instant;

use serde_json::{Value, json};
use skyarch_model::{Rate, Use};
use skyarch_models::agents::Agent;
use skyarch_models::codex::{ACCOUNT as OPENAI_ACCOUNT, ID, Places};
use skyarch_models::own::Passing;

use super::probe::{STATUS_LIMIT, Talk, Told, capitalized, finished};
use super::{
    Driver, Event, LIMITS_EVERY, TOOL_TIMEOUT, instructions, mcp_server, not_signed_in, searched,
    send, sign_out_with,
};

use crate::attachments::Given;
use crate::gateway::{TOKEN, Way};
use crate::limits::{Billing, Covers, Limit, Reading, State, label_for, window_label, words};

/// Codex features that give its model tools beside skyarch's: those that act on the computer or read
/// its files, that ask or tell the user by themselves, that start other agents, and that add more tools.
const OFF: &[&str] = &[
    "shell_tool",
    "unified_exec",
    "computer_use",
    "browser_use",
    "browser_use_external",
    "in_app_browser",
    "apps",
    "plugins",
    "image_generation",
    "browser_use_full_cdp_access",
    "in_app_local_automation",
    "remote_plugin",
    "tool_suggest",
    "skill_mcp_dependency_install",
    "view_image",
    "multi_agent",
    "goals",
    "sleep_tool",
    "hooks",
];

/// How it searches the web, for a model of OpenAI's: in the index that OpenAI keeps. `live` would find
/// what is newer, and has OpenAI's servers fetch any address its model names, past what skyarch's
/// `read_page` bounds; with that at hand the index is enough to find a page.
const SEARCH: &str = "cached";

const INITIALIZE: u64 = 1;
const START_THREAD: u64 = 2;
/// Who is signed in, and what the providers are: what decides whether tokens cost money.
const ACCOUNT: u64 = 3;
const PROVIDERS: u64 = 4;
/// The usage limits, after a turn.
const RATE_LIMITS: u64 = 5;
const FIRST_TURN: u64 = 6;
/// Codex's own provider, which a ChatGPT plan or an OpenAI API key pays for.
const OPENAI: &str = "openai";

/// Codex's folder in memory for one process, and that process's command: Codex's own `args`.
fn own(args: &[&str]) -> Result<(Passing, Command), String> {
    crate::startup::agent_agreed(ID, "Codex")?;
    let passing = Passing::new(ID).map_err(|e| e.to_string())?;
    let command = Places::user().and_then(|places| places.command(&passing, args));
    Ok((passing, command.map_err(|e| e.to_string())?))
}

/// An `app-server` that is asked about itself, not a model. Its folder goes with the first of these,
/// so that is kept until it has ended.
pub fn ask() -> Result<(Passing, Command), String> {
    own(&["app-server"])
}

/// The command and the driver of a conversation with `model` at `effort`.
pub fn start(
    skyarch: &Path,
    model: Option<&str>,
    effort: Option<&str>,
    way: Option<&Way>,
) -> Result<(Command, Codex), String> {
    let runtime = skyarch_models::own::runtime().map_err(|e| e.to_string())?;
    let (passing, mut command) = ask()?;
    without_its_tools(&mut command);
    let places = Places::user().map_err(|e| e.to_string())?;
    let own = places.provider();
    match way {
        Some(way) => through(&mut command, way),
        None => {
            if let Some(provider) = asked(model, own.as_deref()) {
                let given = places.give_key(&mut command, provider);
                given.map_err(|e| e.to_string())?;
            }
        }
    }
    let shared = way.map(|way| format!("{SHARED}/{}", way.model));
    let model = shared.as_deref().or(model);
    let work = command.get_current_dir().unwrap_or(passing.path());
    let mut driver = Codex::new(mcp_server(skyarch, &runtime), work, model, effort);
    driver.default_provider = own;
    driver.tokens.by_key = way.is_some();
    driver._passing = Some(passing);
    Ok((command, driver))
}

/// The provider that a conversation with `model` asks, if it isn't Codex's own; `default` is that of a model that
/// names none.
fn asked<'a>(model: Option<&'a str>, default: Option<&'a str>) -> Option<&'a str> {
    model.and_then(|model| split_model(model).0).or(default)
}

/// What the way to the person's own models is called among its providers.
const SHARED: &str = "skyarch";

/// Has `command` know the way to the person's own model as a provider, for this process alone
/// (<https://learn.chatgpt.com/docs/config-file/config-advanced>).
fn through(command: &mut Command, way: &Way) {
    let settings = [
        ("name", way.service().to_owned()),
        ("base_url", format!("{}/v1", way.address())),
        ("env_key", TOKEN.to_owned()),
        ("wire_api", "responses".to_owned()),
    ];
    for (name, value) in settings {
        // A JSON string is one of TOML's.
        let setting = format!("model_providers.{SHARED}.{name}={}", json!(value));
        command.args(["-c", &setting]);
    }
    // Whether a model takes pictures is only in its own long lists, which aren't for others to write.
    if let Some(window) = way.about.window {
        command.args(["-c", &format!("model_context_window={window}")]);
    }
    command.env(TOKEN, &way.token);
}

fn without_its_tools(command: &mut Command) {
    for feature in OFF {
        command.args(["--disable", feature]);
    }
}

#[derive(Debug)]
pub struct Codex {
    /// skyarch's MCP server.
    server: Value,
    /// Where it works: a folder with nothing in it.
    work: PathBuf,
    /// Its folder in memory, deleted with this.
    _passing: Option<Passing>,
    /// Whether `initialize` has been sent.
    initializing: bool,
    /// The thread, once started.
    thread: Option<String>,
    /// A request waiting for the thread.
    waiting: Option<Given>,
    next_id: u64,
    /// Whether Codex has answered who is signed in, or that it can't tell: no turn starts before.
    account_told: bool,
    /// The latest agent message of the turn: the reply when it completes.
    reply: String,
    /// The model, `provider/model` for one of another provider than the default; None: Codex's
    /// default.
    model: Option<String>,
    /// The provider its configuration names for such a model; None: OpenAI.
    default_provider: Option<String>,
    /// The reasoning effort; None: the model's default.
    effort: Option<String>,
    tokens: Tokens,
    /// A turn is under way.
    turning: bool,
    /// When the limits were last asked for.
    asked: Option<Instant>,
    /// The turn running, once Codex has told its ID.
    turn: Option<String>,
    /// The turn is to be interrupted as soon as its ID is known.
    interrupting: bool,
    /// The last interrupt sent: its answer says nothing about a turn.
    interrupt_id: Option<u64>,
    /// The last message handed to a turn that runs, and whether that took it, once told.
    steer_id: Option<u64>,
    took: Option<bool>,
}

/// What the thread's tokens are, and whether they cost money.
#[derive(Debug, Default)]
struct Tokens {
    /// A key of the person's pays, through skyarch's gateway.
    by_key: bool,
    /// The account's type: `chatgpt`, `apiKey`; None: not told yet, or nobody is signed in.
    account: Option<String>,
    /// The providers and their addresses, once told.
    providers: Option<Vec<(String, Option<String>)>>,
    /// What the thread runs on.
    provider: String,
    model: String,
    rate: Rate,
    /// The thread's total so far.
    total: Use,
    /// Uses not told yet, until it is known whether they cost anything.
    waiting: Vec<Use>,
}

impl Tokens {
    /// Whether the thread's tokens are paid by use; None: not known yet.
    fn paid(&self) -> Option<bool> {
        if self.by_key {
            return Some(true);
        }
        if self.provider == OPENAI {
            return self.account.as_ref().map(|account| account != "chatgpt");
        }
        let providers = self.providers.as_ref()?;
        let known = providers.iter().find(|(id, _)| *id == self.provider);
        // A server on this computer or its network costs nothing.
        Some(match known {
            Some((_, Some(url))) => skyarch_models::url_is_cloud(url),
            _ => true,
        })
    }

    /// Notes the thread's new total; what it grew by is one more use. The same total comes again
    /// when only the rate limits changed.
    fn grew(&mut self, total: &Value) {
        let count = |field: &str| total[field].as_u64().unwrap_or(0);
        let (read, written) = (count("cachedInputTokens"), count("cacheWriteInputTokens"));
        let now = Use {
            // As OpenAI counts: the cached tokens are part of the input.
            input: count("inputTokens").saturating_sub(read + written),
            cache_read: read,
            cache_write: written,
            output: count("outputTokens"),
            reasoning: count("reasoningOutputTokens"),
            ..Use::default()
        };
        let before = std::mem::replace(&mut self.total, now.clone());
        let used = Use {
            model: self.model.clone(),
            input: now.input.saturating_sub(before.input),
            cache_read: now.cache_read.saturating_sub(before.cache_read),
            cache_write: now.cache_write.saturating_sub(before.cache_write),
            output: now.output.saturating_sub(before.output),
            reasoning: now.reasoning.saturating_sub(before.reasoning),
            rate: self.rate,
            ..Use::default()
        };
        if !used.is_empty() {
            self.waiting.push(used);
        }
    }

    /// Keeps what `message` says about the tokens and who pays for them.
    fn note(&mut self, message: &Value) {
        let (result, params) = (&message["result"], &message["params"]);
        match (message["method"].as_str(), message["id"].as_u64()) {
            (None, Some(ACCOUNT)) => {
                self.account = result["account"]["type"].as_str().map(str::to_owned);
            }
            (None, Some(PROVIDERS)) => {
                // Without an answer (an older Codex), none is known to be free.
                let listed = result["data"].as_array().into_iter().flatten();
                let providers = listed.filter_map(|p| {
                    let url = p["baseUrl"].as_str().map(str::to_owned);
                    Some((p["id"].as_str()?.to_owned(), url))
                });
                self.providers = Some(providers.collect());
            }
            (None, Some(START_THREAD)) => {
                let named = |field: &str| result[field].as_str().unwrap_or_default().to_owned();
                self.model = named("model");
                self.provider = named("modelProvider");
                self.rate = match result["serviceTier"].as_str() {
                    None | Some("default" | "standard" | "auto") => Rate::Standard,
                    Some(_) => Rate::Other,
                };
            }
            (Some("model/rerouted"), None) => {
                if let Some(model) = params["toModel"].as_str() {
                    self.model = model.to_owned();
                }
            }
            (Some("thread/tokenUsage/updated"), None) => {
                self.grew(&params["tokenUsage"]["total"]);
            }
            _ => {}
        }
    }

    /// The uses to tell, once it is known whether they cost money.
    fn told(&mut self) -> Vec<Event> {
        let Some(paid) = self.paid() else {
            return Vec::new();
        };
        let provider = &self.provider;
        self.waiting
            .drain(..)
            .filter(|_| paid)
            .map(|used| Event::Spent {
                provider: provider.clone(),
                used,
                estimated: true,
            })
            .collect()
    }
}

impl Codex {
    pub fn new(server: Value, work: &Path, model: Option<&str>, effort: Option<&str>) -> Codex {
        Codex {
            server,
            work: work.to_owned(),
            _passing: None,
            initializing: false,
            thread: None,
            waiting: None,
            next_id: FIRST_TURN,
            account_told: false,
            reply: String::new(),
            model: model.map(str::to_owned),
            default_provider: None,
            effort: effort.map(str::to_owned),
            tokens: Tokens::default(),
            turning: false,
            asked: None,
            turn: None,
            interrupting: false,
            interrupt_id: None,
            steer_id: None,
            took: None,
        }
    }

    /// As it is with an account, in a thread of `provider`.
    #[cfg(test)]
    pub fn signed_in_for_tests(&mut self, provider: &str) {
        self.tokens.account = Some("chatgpt".into());
        self.tokens.provider = provider.to_owned();
    }

    fn start_turn(
        &mut self,
        input: &mut ChildStdin,
        thread: &str,
        prompt: &Given,
    ) -> io::Result<()> {
        self.reply.clear();
        self.turning = true;
        self.turn = None;
        self.interrupting = false;
        let id = self.next_id;
        self.next_id += 1;
        let mut params = json!({
            "threadId": thread,
            "input": content(prompt),
        });
        if let Some(effort) = &self.effort {
            params["effort"] = json!(effort);
        }
        send(
            input,
            &json!({ "id": id, "method": "turn/start", "params": params }),
        )
    }

    /// Starts the turn that waits, once there is a thread for it and it is known that someone is
    /// signed in: signed out, Codex tries for a quarter of a minute before it says so.
    fn start_waiting(&mut self, input: &mut ChildStdin) -> io::Result<()> {
        let Some(thread) = self.thread.clone().filter(|_| self.account_told) else {
            return Ok(());
        };
        match self.waiting.take() {
            Some(prompt) => self.start_turn(input, &thread, &prompt),
            None => Ok(()),
        }
    }

    /// Whether the answer to `account/read` says that nobody is signed in, and the model needs it: one
    /// of a provider of the user's own doesn't.
    fn needs_sign_in(&self, account: &Value) -> bool {
        let provider = self.model.as_deref().and_then(|m| split_model(m).0);
        let needed = match provider {
            Some(provider) => provider == OPENAI,
            None => account["requiresOpenaiAuth"] == true,
        };
        account.is_object() && account["account"].is_null() && needed
    }

    /// Notes the running turn's ID, and interrupts it if that was waiting for it.
    fn turn_started(&mut self, input: &mut ChildStdin, turn: &Value) -> io::Result<()> {
        if let Some(id) = turn["id"].as_str() {
            self.turn = Some(id.to_owned());
        }
        if self.interrupting {
            self.send_interrupt(input)?;
        }
        Ok(())
    }

    /// Sends the interrupt if the turn's ID is known.
    fn send_interrupt(&mut self, input: &mut ChildStdin) -> io::Result<()> {
        let (Some(thread), Some(turn)) = (&self.thread, &self.turn) else {
            return Ok(());
        };
        let id = self.next_id;
        let message = interrupt(id, thread, turn);
        self.next_id += 1;
        self.interrupting = false;
        self.interrupt_id = Some(id);
        send(input, &message)
    }

    /// Whether its model can search the web: the search is OpenAI's own, and another provider would get
    /// a tool it may not know, or answer with a search of its own.
    fn searches(&self) -> bool {
        let named = self.model.as_deref().and_then(|m| split_model(m).0);
        let provider = named.or(self.default_provider.as_deref());
        provider.is_none_or(|provider| provider == OPENAI)
    }

    fn thread_params(&self) -> Value {
        let mut server = self.server.clone();
        server["tool_timeout_sec"] = json!(TOOL_TIMEOUT.as_secs());
        server["startup_timeout_sec"] = json!(30);
        // With the approval policy `never`, Codex refuses each tool of a server that isn't marked
        // read-only, as it can't ask. For skyarch's own server only, it needn't: skyarchd judges
        // each call by its policy and asks the user itself.
        server["default_tools_approval_mode"] = json!("approve");
        let mut params = json!({
            "cwd": self.work,
            "approvalPolicy": "never",
            "sandbox": "read-only",
            "developerInstructions": instructions(self.searches()),
            "ephemeral": true,
            "config": {
                "mcp_servers": { "skyarch": server },
                "web_search": if self.searches() { SEARCH } else { "disabled" },
                // A model may bring its own way to start others, whatever the feature says.
                "agents": { "enabled": false },
                // `ask` and `todo` are skyarch's, so that all agents have the same.
                "tools": {
                    "experimental_request_user_input": { "enabled": false },
                    "update_plan": { "enabled": false },
                },
            },
        });
        if let Some(model) = &self.model {
            let (provider, model) = split_model(model);
            params["model"] = json!(model);
            if let Some(provider) = provider {
                params["modelProvider"] = json!(provider);
            }
        }
        params
    }
}

/// A model's provider and name: `ollama/qwen3` is `qwen3` of the provider `ollama`; a name without
/// a provider is the default provider's. A provider ID has no `/`; a model name may.
pub fn split_model(model: &str) -> (Option<&str>, &str) {
    match model.split_once('/') {
        Some((provider, name)) if !provider.is_empty() && !name.is_empty() => {
            (Some(provider), name)
        }
        _ => (None, model),
    }
}

impl Driver for Codex {
    fn begin(&mut self, input: &mut ChildStdin, prompt: &Given) -> io::Result<()> {
        self.waiting = Some(prompt.clone());
        if self.initializing {
            self.start_waiting(input)?;
        } else {
            self.initializing = true;
            send(
                input,
                &json!({
                    "id": INITIALIZE,
                    "method": "initialize",
                    "params": {
                        "clientInfo": {
                            "name": "skyarch",
                            "title": "skyarch",
                            "version": env!("CARGO_PKG_VERSION"),
                        },
                    },
                }),
            )?;
        }
        Ok(())
    }

    fn message(&mut self, input: &mut ChildStdin, message: Value) -> io::Result<Vec<Event>> {
        self.tokens.note(&message);
        let mut events = self.tokens.told();
        if message["method"] == "turn/completed"
            && self.tokens.account.as_deref() == Some("chatgpt")
            && self.asked.is_none_or(|t| t.elapsed() >= LIMITS_EVERY)
        {
            self.asked = Some(Instant::now());
            // The answer comes after the turn: the session's reader hands it on ([`limits`]).
            // Not being able to ask doesn't undo the turn, which is done.
            let _ = send(input, &limits_request());
        }
        if message["method"] == "turn/completed" {
            // Interrupted, it leaves a request without an end, which nobody tells about.
            if message["params"]["turn"]["status"] == "interrupted" {
                events.extend(self.stopped());
            }
            self.turning = false;
        }
        events.extend(self.reply_to(input, message)?);
        Ok(events)
    }

    fn stopped(&mut self) -> Vec<Event> {
        if !std::mem::take(&mut self.turning) || self.tokens.paid() != Some(true) {
            return Vec::new();
        }
        // Each finished request was told as it came; the one under way wasn't.
        self.tokens.waiting.push(Use {
            model: self.tokens.model.clone(),
            ..Use::default()
        });
        self.tokens.told()
    }

    fn model(&self) -> Option<&str> {
        Some(self.tokens.model.as_str()).filter(|m| !m.is_empty())
    }

    fn has_sign_in(&self) -> bool {
        // An OpenAI account, which other providers don't use.
        self.tokens.account.is_some() && self.tokens.provider == OPENAI
    }

    fn steer(&mut self, input: &mut ChildStdin, message: &Given) -> io::Result<bool> {
        let (Some(thread), Some(turn)) = (&self.thread, &self.turn) else {
            return Ok(false);
        };
        let id = self.next_id;
        let message = steering(id, thread, turn, message);
        self.next_id += 1;
        (self.steer_id, self.took) = (Some(id), None);
        send(input, &message)?;
        Ok(true)
    }

    fn steered(&mut self) -> Option<bool> {
        self.took
    }

    fn interrupt(&mut self, input: &mut ChildStdin, _process: u32) -> io::Result<bool> {
        // Still waiting for the thread: the request is never sent.
        if self.waiting.take().is_some() {
            return Ok(false);
        }
        self.interrupting = true;
        self.send_interrupt(input)?;
        Ok(true)
    }
}

impl Codex {
    fn reply_to(&mut self, input: &mut ChildStdin, message: Value) -> io::Result<Vec<Event>> {
        let method = message["method"].as_str();
        let id = message.get("id").cloned();
        if method.is_none() && message["id"].as_u64() == Some(ACCOUNT) {
            self.account_told = true;
            if self.needs_sign_in(&message["result"]) {
                return Ok(vec![Event::Done(Err(not_signed_in(ID)))]);
            }
            // Not being able to tell ends no request.
            self.start_waiting(input)?;
            return Ok(Vec::new());
        }
        // What is asked only to know the usage never ends a request, also when it fails.
        let aside = [PROVIDERS, RATE_LIMITS].map(Some);
        if method.is_none() && aside.contains(&message["id"].as_u64()) {
            return Ok(Vec::new());
        }
        match (method, id) {
            // A response to one of ours.
            (None, Some(id)) => {
                // The turn may have ended just before it: that is no error of the next one.
                if id.as_u64().is_some() && id.as_u64() == self.interrupt_id {
                    return Ok(Vec::new());
                }
                // Not taken, it waits for the turn's end.
                if id.as_u64().is_some() && id.as_u64() == self.steer_id {
                    self.took = Some(message.get("error").is_none());
                    return Ok(Vec::new());
                }
                if let Some(error) = message.get("error") {
                    let why = error["message"].as_str().unwrap_or("no reason given");
                    return Ok(vec![Event::Done(Err(format!("Codex: {why}")))]);
                }
                match id.as_u64() {
                    Some(INITIALIZE) => {
                        send(input, &json!({ "method": "initialized" }))?;
                        for (id, method) in
                            [(ACCOUNT, "account/read"), (PROVIDERS, "modelProvider/list")]
                        {
                            send(input, &json!({ "id": id, "method": method, "params": {} }))?;
                        }
                        send(
                            input,
                            &json!({
                                "id": START_THREAD,
                                "method": "thread/start",
                                "params": self.thread_params(),
                            }),
                        )?;
                    }
                    Some(START_THREAD) => {
                        let Some(thread) = message["result"]["thread"]["id"].as_str() else {
                            return Ok(vec![Event::Done(Err("Codex started no thread".into()))]);
                        };
                        self.thread = Some(thread.to_owned());
                        self.start_waiting(input)?;
                    }
                    // The answer to `turn/start`.
                    _ if message["result"]["turn"].is_object() => {
                        self.turn_started(input, &message["result"]["turn"])?;
                    }
                    _ => {}
                }
                Ok(Vec::new())
            }
            // A request of Codex's: an approval, or a question for the user.
            (Some(method), Some(id)) => {
                send(input, &answer(id, method, &message["params"]))?;
                Ok(Vec::new())
            }
            (Some("turn/started"), None) => {
                self.turn_started(input, &message["params"]["turn"])?;
                Ok(Vec::new())
            }
            (Some(method), None) => Ok(self.notification(method, &message["params"])),
            (None, None) => Ok(Vec::new()),
        }
    }
}

impl Codex {
    fn notification(&mut self, method: &str, params: &Value) -> Vec<Event> {
        match method {
            "item/completed" if params["item"]["type"] == "agentMessage" => {
                if let Some(text) = params["item"]["text"].as_str() {
                    self.reply = text.to_owned();
                }
                Vec::new()
            }
            "item/completed" if params["item"]["type"] == "webSearch" => {
                web_step(&params["item"]).into_iter().collect()
            }
            "mcpServer/startupStatus/updated"
                if params["name"] == "skyarch" && params["status"] == "failed" =>
            {
                let why = params["error"].as_str().unwrap_or("no reason given");
                vec![Event::Done(Err(format!(
                    "Codex couldn't start skyarch's tools (skyarch mcp): {why}"
                )))]
            }
            "turn/completed" => {
                let turn = &params["turn"];
                self.turn = None;
                self.interrupting = false;
                let outcome = match turn["status"].as_str() {
                    Some("completed") => Ok(std::mem::take(&mut self.reply)),
                    Some("interrupted") => Err("Codex stopped before it was done".into()),
                    _ => Err(format!(
                        "Codex: {}",
                        turn["error"]["message"]
                            .as_str()
                            .unwrap_or("the turn failed")
                    )),
                };
                vec![Event::Done(outcome)]
            }
            _ => Vec::new(),
        }
    }
}

/// What a web search item says was done, as a step: a search, or a page that it looked up in OpenAI's
/// index. That it looked for a word in one is no news.
fn web_step(item: &Value) -> Option<Event> {
    let action = &item["action"];
    let query = item["query"].as_str();
    match action["type"].as_str() {
        Some("openPage") => {
            let site = crate::pages::site_of(action["url"].as_str()?);
            Some(Event::Step(json!({ "said": format!("Read {site}") })))
        }
        Some("findInPage") => None,
        _ => {
            let several = action["queries"].as_array().into_iter().flatten();
            let several: Vec<&str> = several.filter_map(Value::as_str).collect();
            let one = action["query"].as_str().or(query);
            Some(match several.is_empty() {
                true => searched(one),
                false => searched(several),
            })
        }
    }
}

/// What `codex login status` writes when nobody is signed in.
const NOT_LOGGED_IN: &[u8] = b"Not logged in";

fn limits_request() -> Value {
    json!({
        "id": RATE_LIMITS,
        "method": "account/rateLimits/read",
        "params": { "excludeResetCreditDetails": true },
    })
}

/// Whether nobody is signed in to it, as it says itself; None when it doesn't say, or is no longer
/// waited for (`stopping`).
pub fn signed_out(harness: &'static Agent, stopping: &dyn Fn() -> bool) -> Option<bool> {
    let (_passing, command) = own(&["login", "status"]).ok()?;
    says_signed_out(&finished(harness, command, STATUS_LIMIT, stopping)?)
}

/// [`signed_out`], of what `codex login status` told. It ends with 1 too when it can't read its
/// configuration or the keyring, so only its own words for it count. Its other words, which may have
/// parts of a key, go nowhere.
fn says_signed_out(told: &Told) -> Option<bool> {
    match told.code? {
        0 => Some(false),
        1 => {
            let mut lines = told.stderr.split(|b| *b == b'\n');
            lines
                .any(|line| line.trim_ascii() == NOT_LOGGED_IN)
                .then_some(true)
        }
        _ => None,
    }
}

/// Signs it out of its one account, by its own command. Its processes end first, a request that runs
/// included.
pub fn sign_out(harness: &'static Agent, account: &str) -> Result<(), String> {
    if account != OPENAI_ACCOUNT {
        return Err(format!(
            "Codex is only signed in to an OpenAI account: sign out of `{OPENAI_ACCOUNT}`"
        ));
    }
    let passing = Passing::new(ID).map_err(|e| e.to_string())?;
    let command = Places::user().and_then(|places| places.sign_out(&passing));
    sign_out_with(command.map_err(|e| e.to_string())?, harness)
}

/// Reads the usage limits, without a model turn.
pub fn read_limits(harness: &'static Agent) -> Result<Reading, String> {
    let (_passing, command) = ask()?;
    let mut talk = Talk::start(harness, command)?;
    let ask = |talk: &mut Talk, message: Value| -> Result<Value, String> {
        talk.send(&message)?;
        let answer = talk.wait(|m| m["id"] == message["id"] && m.get("method").is_none())?;
        match answer.get("error") {
            Some(error) => Err(format!(
                "Codex: {}",
                error["message"].as_str().unwrap_or("no reason given")
            )),
            None => Ok(answer),
        }
    };
    let initialize = json!({
        "id": INITIALIZE,
        "method": "initialize",
        "params": { "clientInfo": {
            "name": "skyarch", "title": "skyarch", "version": env!("CARGO_PKG_VERSION"),
        } },
    });
    ask(&mut talk, initialize)?;
    talk.send(&json!({ "method": "initialized" }))?;
    let account = json!({ "id": ACCOUNT, "method": "account/read", "params": {} });
    // Without a ChatGPT account there are no limits to ask for.
    if let Some(reading) = limits(&ask(&mut talk, account)?) {
        return Ok(reading);
    }
    limits(&ask(&mut talk, limits_request())?).ok_or_else(|| "Codex gave no usage limits".into())
}

/// What a message of a session says about the usage limits, if anything.
pub fn limits(message: &Value) -> Option<Reading> {
    let without = |billing| {
        Some(Reading {
            billing,
            full: true,
            ..Reading::default()
        })
    };
    let result = message.get("result").filter(|r| r.is_object());
    match (message["method"].as_str(), message["id"].as_u64()) {
        (None, Some(ACCOUNT)) => {
            let result = result?;
            match result["account"]["type"].as_str() {
                Some("chatgpt") => None,
                None if result["requiresOpenaiAuth"] == true => without(Billing::SignedOut),
                _ => without(Billing::PayPerUse),
            }
        }
        (None, Some(RATE_LIMITS)) => Some(all_limits(result?)),
        (Some("account/rateLimits/updated"), None) => {
            let snapshot = &message["params"]["rateLimits"];
            Some(Reading {
                billing: Billing::Subscription,
                plan: plan(snapshot),
                limits: snapshot_limits(snapshot, None),
                full: false,
            })
        }
        (Some("account/updated"), None) if message["params"]["authMode"] == "apikey" => {
            without(Billing::PayPerUse)
        }
        _ => None,
    }
}

/// The plan in a snapshot, in words; None when Codex doesn't know it.
fn plan(snapshot: &Value) -> Option<String> {
    let plan = snapshot["planType"].as_str().filter(|p| *p != "unknown")?;
    Some(format!("ChatGPT {}", capitalized(&plan.replace('_', " "))))
}

/// Everything `account/rateLimits/read` answered: a snapshot for each metered limit.
fn all_limits(answer: &Value) -> Reading {
    let single = &answer["rateLimits"];
    let mut snapshots: Vec<(Option<&str>, &Value)> = answer["rateLimitsByLimitId"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, snapshot)| snapshot.is_object())
        .map(|(id, snapshot)| (Some(id.as_str()), snapshot))
        .collect();
    if snapshots.is_empty() {
        snapshots.push((None, single));
    }
    // Codex's own first.
    snapshots.sort_by_key(|(id, _)| *id != Some("codex"));
    let mut limits: Vec<Limit> = Vec::new();
    for (id, snapshot) in &snapshots {
        for limit in snapshot_limits(snapshot, *id) {
            if !limits.iter().any(|l| l.id == limit.id) {
                limits.push(limit);
            }
        }
    }
    let resets = answer["rateLimitResetCredits"]["availableCount"].as_f64();
    if let Some(left) = resets.filter(|&n| n > 0.0) {
        limits.push(Limit {
            id: "codex:resets".into(),
            label: "Limit resets".into(),
            left: Some(left),
            unit: Some("resets".into()),
            beyond_plan: true,
            state: State::Ok,
            ..Limit::default()
        });
    }
    let named = snapshots.iter().find_map(|(_, snapshot)| plan(snapshot));
    Reading {
        billing: Billing::Subscription,
        plan: named.or_else(|| plan(single)),
        limits,
        full: true,
    }
}

/// The limits in one snapshot, whose ID is `key` when it doesn't say: its windows, its credits
/// and its spending cap, whichever it has.
fn snapshot_limits(snapshot: &Value, key: Option<&str>) -> Vec<Limit> {
    let id = snapshot["limitId"].as_str().or(key).unwrap_or("codex");
    let covers = (id != "codex").then(|| Covers {
        kind: if snapshot["normalModelSlug"].is_string() {
            "model"
        } else {
            "other"
        }
        .into(),
        name: snapshot["limitName"]
            .as_str()
            .map_or_else(|| words(id), str::to_owned),
    });
    let amount = |v: &Value| {
        let written = v.as_str().and_then(|s| s.trim().parse::<f64>().ok());
        written.or(v.as_f64())
    };
    let mut limits = Vec::new();
    for slot in ["primary", "secondary"] {
        let window = &snapshot[slot];
        if !window.is_object() {
            continue;
        }
        let minutes = window["windowDurationMins"].as_u64();
        let used_percent = window["usedPercent"].as_f64();
        limits.push(Limit {
            id: match minutes {
                Some(minutes) => format!("{id}:{minutes}m"),
                None => format!("{id}:{slot}"),
            },
            label: label_for(
                minutes.map_or("Limit".into(), window_label),
                covers.as_ref(),
            ),
            window_minutes: minutes,
            covers: covers.clone(),
            used_percent,
            resets_at: window["resetsAt"].as_i64(),
            state: State::of(used_percent),
            ..Limit::default()
        });
    }
    let used_up = snapshot["rateLimitReachedType"]
        .as_str()
        .is_some_and(|reached| reached.ends_with("credits_depleted"));
    let credits = &snapshot["credits"];
    let unlimited = credits["unlimited"] == true;
    // An account without credits has a balance of 0, which isn't a limit it ran into.
    if unlimited || used_up || credits["hasCredits"] == true {
        limits.push(Limit {
            id: format!("{id}:credits"),
            label: label_for("Credits".into(), covers.as_ref()),
            covers: covers.clone(),
            left: amount(&credits["balance"]).filter(|_| !unlimited),
            unit: Some("credits".into()),
            unlimited,
            beyond_plan: true,
            state: if used_up { State::Reached } else { State::Ok },
            ..Limit::default()
        });
    }
    let spend = &snapshot["individualLimit"];
    if spend.is_object() {
        let unlimited = spend["limit"] == "unlimited";
        let (used, max) = (amount(&spend["used"]), amount(&spend["limit"]));
        // From the amounts where they say: the percentage left is rounded.
        let used_percent = match (used, max) {
            (Some(used), Some(max)) if max > 0.0 => Some((used / max * 1000.0).round() / 10.0),
            _ => spend["remainingPercent"].as_f64().map(|left| 100.0 - left),
        }
        .filter(|_| !unlimited);
        limits.push(Limit {
            id: format!("{id}:spend"),
            label: label_for("Spending cap".into(), covers.as_ref()),
            covers,
            used_percent,
            used,
            max,
            unit: Some(match spend["unit"].as_str() {
                Some("usd") => "USD".into(),
                None | Some("credit") => "credits".into(),
                Some(other) => other.to_owned(),
            }),
            unlimited,
            resets_at: spend["resetsAt"].as_i64(),
            state: match snapshot["spendControlReached"].as_bool() {
                Some(true) => State::Reached,
                _ if unlimited => State::Ok,
                _ => State::of(used_percent),
            },
            ..Limit::default()
        });
    }
    limits
}

/// A message's content as Codex takes it.
fn content(message: &Given) -> Vec<Value> {
    let text = json!({ "type": "text", "text": message.text, "text_elements": [] });
    super::blocks(
        message,
        text,
        |file| json!({ "type": "image", "url": file.url() }),
    )
}

/// Adds the user's `message` to `turn`, as long as that is the one that runs.
fn steering(id: u64, thread: &str, turn: &str, message: &Given) -> Value {
    json!({
        "id": id,
        "method": "turn/steer",
        "params": {
            "threadId": thread,
            "expectedTurnId": turn,
            "input": content(message),
        },
    })
}

/// The request that interrupts a turn, which then completes as `interrupted`.
fn interrupt(id: u64, thread: &str, turn: &str) -> Value {
    json!({
        "id": id,
        "method": "turn/interrupt",
        "params": { "threadId": thread, "turnId": turn },
    })
}

/// Codex's request for approval or input, answered: no. Actions go through skyarch's tools and
/// the daemon asks the person for them. Asking whether to call a tool of skyarch's own server is
/// the exception, since the daemon's own approval comes with the call.
fn answer(id: Value, method: &str, params: &Value) -> Value {
    let result = match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            json!({ "decision": "decline" })
        }
        "execCommandApproval" | "applyPatchApproval" => json!({ "decision": "denied" }),
        "mcpServer/elicitation/request" => {
            let server = params["serverName"]
                .as_str()
                .or(params["server"].as_str())
                .unwrap_or_default();
            if server == "skyarch" {
                json!({ "action": "accept", "content": {} })
            } else {
                json!({ "action": "decline" })
            }
        }
        _ => {
            return json!({
                "id": id,
                "error": { "code": -32601, "message": format!("skyarch doesn't answer {method}") },
            });
        }
    };
    json!({ "id": id, "result": result })
}

#[cfg(test)]
mod tests {
    use std::process::Stdio;

    use skyarch_models::shared::Speaks;

    use super::*;

    #[test]
    fn with_a_key_of_the_persons_it_asks_the_gateway() {
        let way = Way::for_test("openai", "gpt-6-luna", Speaks::Responses);
        let mut command = Command::new("codex");
        through(&mut command, &way);
        let args: Vec<&str> = command.get_args().filter_map(|arg| arg.to_str()).collect();
        assert!(args.contains(&"model_providers.skyarch.base_url=\"http://127.0.0.1:7/v1\""));
        // The token is named there, not given: anyone can read a command line.
        assert!(args.contains(&"model_providers.skyarch.env_key=\"SKYARCH_MODEL_TOKEN\""));
        assert!(!args.iter().any(|arg| arg.contains("a-token")), "{args:?}");
        assert!(!args.iter().any(|arg| arg.contains("window")), "{args:?}");
        let mut told = way;
        told.about.window = Some(131_072);
        let mut command = Command::new("codex");
        through(&mut command, &told);
        let mut args = command.get_args();
        assert!(args.any(|arg| arg == "model_context_window=131072"));
    }

    #[test]
    fn codex_is_signed_out_only_when_it_says_so() {
        let says = |code, stderr: &str| {
            says_signed_out(&Told {
                code,
                stderr: stderr.into(),
                ..Told::default()
            })
        };
        assert_eq!(says(Some(1), "Not logged in\n"), Some(true));
        assert_eq!(says(Some(1), "WARNING: old\nNot logged in\n"), Some(true));
        assert_eq!(says(Some(0), "Logged in using ChatGPT\n"), Some(false));
        // It couldn't read its configuration or the keyring, which it ends with 1 for too.
        for (code, stderr) in [
            (
                Some(1),
                "Error checking login status: keyring is locked: Not logged in",
            ),
            (Some(1), "Unexpected error retrieving API key: no such file"),
            (Some(1), ""),
            (Some(2), "Not logged in"),
            (None, "Not logged in"),
        ] {
            assert_eq!(says(code, stderr), None, "{code:?} {stderr}");
        }
    }

    fn ours() -> Value {
        mcp_server(Path::new("/usr/bin/skyarch"), Path::new("/run/user/7"))
    }

    #[test]
    fn a_conversation_asks_one_provider() {
        assert_eq!(asked(Some("a/m"), Some("b")), Some("a"));
        assert_eq!(asked(Some("m"), Some("b")), Some("b"));
        assert_eq!(asked(None, Some("b")), Some("b"));
        assert_eq!(asked(Some("m"), None), None);
    }

    #[test]
    fn a_model_names_its_provider() {
        assert_eq!(split_model("gpt-6-luna"), (None, "gpt-6-luna"));
        assert_eq!(split_model("local/Qwen4-35B"), (Some("local"), "Qwen4-35B"));
        assert_eq!(split_model("/odd"), (None, "/odd"));
        let codex = Codex::new(
            ours(),
            Path::new("/run/work"),
            Some("local/Qwen4-35B"),
            Some("high"),
        );
        let params = codex.thread_params();
        assert_eq!(params["model"], "Qwen4-35B");
        assert_eq!(params["modelProvider"], "local");
    }

    #[test]
    fn approvals_are_declined() {
        let reply = answer(
            json!(5),
            "item/commandExecution/requestApproval",
            &json!({}),
        );
        assert_eq!(reply, json!({"id":5,"result":{"decision":"decline"}}));
        let reply = answer(json!(6), "execCommandApproval", &json!({}));
        assert_eq!(reply["result"]["decision"], "denied");
        let reply = answer(json!(7), "account/chatgptAuthTokens/refresh", &json!({}));
        assert_eq!(reply["error"]["code"], -32601);
        let ours = answer(
            json!(8),
            "mcpServer/elicitation/request",
            &json!({"serverName":"skyarch"}),
        );
        assert_eq!(ours["result"]["action"], "accept");
        let theirs = answer(
            json!(9),
            "mcpServer/elicitation/request",
            &json!({"serverName":"x"}),
        );
        assert_eq!(theirs["result"]["action"], "decline");
    }

    #[test]
    fn the_last_agent_message_is_the_reply() {
        let mut codex = Codex::new(ours(), Path::new("/run/work"), None, None);
        let message = |text: &str| json!({"item":{"type":"agentMessage","text":text}});
        assert!(
            codex
                .notification("item/completed", &message("Looking…"))
                .is_empty()
        );
        codex.notification("item/completed", &message("It's 12 °C."));
        let done = codex.notification("turn/completed", &json!({"turn":{"status":"completed"}}));
        assert!(matches!(&done[..], [Event::Done(Ok(text))] if text == "It's 12 °C."));
        let failed = codex.notification(
            "turn/completed",
            &json!({"turn":{"status":"failed","error":{"message":"not signed in"}}}),
        );
        assert!(matches!(&failed[..], [Event::Done(Err(why))] if why.contains("not signed in")));
        let tools = codex.notification(
            "mcpServer/startupStatus/updated",
            &json!({"name":"skyarch","status":"failed","error":"handshake failed"}),
        );
        assert!(matches!(&tools[..], [Event::Done(Err(why))] if why.contains("handshake")));
        let starting = codex.notification(
            "mcpServer/startupStatus/updated",
            &json!({"name":"skyarch","status":"starting"}),
        );
        assert!(starting.is_empty());
    }

    #[test]
    fn a_turn_is_interrupted_by_its_id() {
        let mut codex = Codex::new(ours(), Path::new("/run/work"), None, None);
        let asked = interrupt(7, "thread-1", "turn-1");
        assert_eq!(asked["method"], "turn/interrupt");
        assert_eq!(
            asked["params"],
            json!({"threadId":"thread-1","turnId":"turn-1"})
        );
        codex.turn = Some("turn-1".into());
        let ended = codex.notification("turn/completed", &json!({"turn":{"status":"interrupted"}}));
        assert!(matches!(&ended[..], [Event::Done(Err(_))]));
        assert!(codex.turn.is_none(), "a later interrupt isn't this turn's");
    }

    #[test]
    fn a_turn_takes_what_is_handed_to_it_or_says_no_and_goes_on() {
        let mut cat = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let mut input = cat.stdin.take().unwrap();
        let mut codex = Codex::new(ours(), Path::new("/run/work"), None, None);
        codex.thread = Some("thread-1".into());
        // Its turn isn't known yet, or over.
        assert!(!codex.steer(&mut input, &"in dark".into()).unwrap());
        codex.turn = Some("turn-1".into());
        assert!(codex.steer(&mut input, &"in dark".into()).unwrap());
        assert_eq!(codex.steered(), None);
        let id = codex.steer_id.unwrap();
        let answers = json!({"id": id, "result": {"turnId": "turn-1"}});
        assert!(codex.message(&mut input, answers).unwrap().is_empty());
        assert_eq!(codex.steered(), Some(true));
        assert!(codex.steer(&mut input, &"or not".into()).unwrap());
        assert_eq!(codex.steered(), None);
        let id = codex.steer_id.unwrap();
        let refuses =
            json!({"id": id, "error": {"code": -32600, "message": "no active turn to steer"}});
        // Which ends no request.
        assert!(codex.message(&mut input, refuses).unwrap().is_empty());
        assert_eq!(codex.steered(), Some(false));
        let sent = steering(7, "thread-1", "turn-1", &"in dark".into());
        assert_eq!(sent["method"], "turn/steer");
        assert_eq!(sent["params"]["expectedTurnId"], "turn-1");
        drop(input);
        let _ = cat.wait();
    }

    #[test]
    fn its_own_tools_are_off_and_it_gets_ours() {
        let mut command = Command::new("/usr/bin/codex");
        without_its_tools(&mut command);
        let args: Vec<String> = command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        for feature in [
            "shell_tool",
            "unified_exec",
            "computer_use",
            "multi_agent",
            "view_image",
        ] {
            assert!(args.iter().any(|a| a == feature), "{feature}");
        }
        let codex = Codex::new(ours(), Path::new("/run/work"), None, None);
        let params = codex.thread_params();
        assert_eq!(params["sandbox"], "read-only");
        assert_eq!(params["approvalPolicy"], "never");
        assert_eq!(
            params["config"]["mcp_servers"]["skyarch"]["command"],
            "/usr/bin/skyarch"
        );
        // Only our server's tools go without Codex's own question.
        assert_eq!(
            params["config"],
            json!({
            "web_search": "cached",
            "agents": { "enabled": false },
            "tools": {
                "experimental_request_user_input": { "enabled": false },
                "update_plan": { "enabled": false },
            },
            "mcp_servers": { "skyarch": {
                "command": "/usr/bin/skyarch",
                "args": ["mcp"],
                "tool_timeout_sec": TOOL_TIMEOUT.as_secs(),
                "startup_timeout_sec": 30,
                // Its own environment has another, or none.
                "env": { "XDG_RUNTIME_DIR": "/run/user/7" },
                "default_tools_approval_mode": "approve",
            } } })
        );
    }

    #[test]
    fn only_openais_models_search_the_web() {
        let search = |model: Option<&str>, default: Option<&str>| {
            let mut codex = Codex::new(ours(), Path::new("/run/work"), model, None);
            codex.default_provider = default.map(str::to_owned);
            let params = codex.thread_params();
            let told = params["developerInstructions"].as_str().unwrap();
            let searches = params["config"]["web_search"] != "disabled";
            assert_eq!(searches, told.contains("your own web search"));
            searches
        };
        assert!(search(None, None));
        assert!(search(Some("gpt-5.5"), Some("openai")));
        assert!(search(Some("openai/gpt-5.5"), Some("ollama")));
        assert!(!search(Some("ollama/qwen3"), None));
        assert!(!search(Some("qwen3"), Some("ollama")));
        assert!(!search(None, Some("ollama")));
    }

    #[test]
    fn its_searches_are_steps() {
        let mut codex = Codex::new(ours(), Path::new("/run/work"), None, None);
        let mut said = |query: &str, action: Value| {
            let item = json!({ "type": "webSearch", "id": "1", "query": query, "action": action });
            let events = codex.notification("item/completed", &json!({ "item": item }));
            events.into_iter().next().map(|event| match event {
                Event::Step(step) => step["said"].as_str().unwrap().to_owned(),
                other => panic!("{other:?}"),
            })
        };
        let search = |query: Value, queries: Value| json!({ "type": "search", "query": query, "queries": queries });
        assert_eq!(
            said("salt", search(json!("salt"), Value::Null)).unwrap(),
            "Searched the web for “salt”"
        );
        assert_eq!(
            said("a ...", search(Value::Null, json!(["a", "b"]))).unwrap(),
            "Searched the web for “a”, “b”"
        );
        assert_eq!(
            said("salt", Value::Null).unwrap(),
            "Searched the web for “salt”"
        );
        let open = json!({ "type": "openPage", "url": "https://www.example.com/a?b" });
        assert_eq!(said("", open).unwrap(), "Read example.com");
        let find = json!({ "type": "findInPage", "url": "https://example.com", "pattern": "b" });
        assert_eq!(said("", find), None);
    }

    /// An answer to `account/rateLimits/read` in the shape of Codex 0.179's schema, with
    /// `snapshots` by limit ID.
    fn read(snapshots: Value) -> Reading {
        let first = snapshots.as_object().unwrap().values().next().cloned();
        limits(&json!({ "id": RATE_LIMITS, "result": {
            "ordinaryUsageAllowed": true,
            "rateLimits": first.unwrap_or(Value::Null),
            "rateLimitsByLimitId": snapshots,
            "rateLimitResetCredits": null, "accountId": null, "rateLimitUpsell": null,
        } }))
        .unwrap()
    }

    fn window(percent: f64, minutes: u64) -> Value {
        json!({ "usedPercent": percent, "windowDurationMins": minutes, "resetsAt": 1_800_000_000 })
    }

    fn shown(reading: &Reading) -> Vec<(&str, &str)> {
        let limits = reading.limits.iter();
        limits.map(|l| (l.id.as_str(), l.label.as_str())).collect()
    }

    #[test]
    fn a_window_is_told_by_its_length_not_its_place() {
        let both = read(json!({ "codex": { "limitId": "codex", "planType": "plus",
            "primary": window(12.0, 300), "secondary": window(85.0, 10_080),
            "credits": { "hasCredits": false, "unlimited": false, "balance": "0" } } }));
        let limits = [("codex:300m", "5 hours"), ("codex:10080m", "Weekly")];
        assert_eq!(shown(&both), limits);
        assert_eq!(both.plan.as_deref(), Some("ChatGPT Plus"));
        assert_eq!(both.limits[1].state, State::Near);
        let five = read(json!({ "codex": { "primary": window(100.0, 300), "secondary": null } }));
        assert_eq!(shown(&five), [("codex:300m", "5 hours")]);
        assert_eq!(five.limits[0].state, State::Reached);
        let weekly = read(json!({ "codex": { "primary": window(1.0, 10_080) } }));
        assert_eq!(shown(&weekly), [("codex:10080m", "Weekly")]);
        let odd = read(
            json!({ "codex": { "planType": "sci_plus", "primary": window(1.0, 43_200),
            "secondary": { "usedPercent": 3 } } }),
        );
        let limits = [("codex:43200m", "Monthly"), ("codex:secondary", "Limit")];
        assert_eq!(shown(&odd), limits);
        assert_eq!(odd.plan.as_deref(), Some("ChatGPT Sci plus"));
        let none = read(json!({ "codex": { "planType": "enterprise" } }));
        assert!(none.limits.is_empty());
    }

    #[test]
    fn a_models_own_limit_and_a_balance_are_limits_too() {
        let reading = read(json!({
            "bengal": { "limitId": "bengal", "limitName": "GPT-6 Luna",
                "normalModelSlug": "gpt-6-luna", "primary": window(5.0, 10_080) },
            "codex": { "limitId": "codex", "primary": window(50.0, 300),
                "credits": { "hasCredits": true, "unlimited": false, "balance": "12.5" } },
            "new_thing": { "primary": window(2.0, 300) },
        }));
        let limits = [
            ("codex:300m", "5 hours"),
            ("codex:credits", "Credits"),
            ("bengal:10080m", "Weekly (GPT-6 Luna)"),
            ("new_thing:300m", "5 hours (New thing)"),
        ];
        assert_eq!(shown(&reading), limits);
        let credits = &reading.limits[1];
        assert_eq!((credits.left, credits.used_percent), (Some(12.5), None));
        assert!(credits.beyond_plan);
        assert_eq!(reading.limits[2].covers.as_ref().unwrap().kind, "model");
    }

    #[test]
    fn a_spending_cap_has_amounts() {
        let cap = |limit: &str, reached: bool| {
            read(
                json!({ "codex": { "spendControlReached": reached, "individualLimit": {
                "unit": "usd", "limit": limit, "used": "45.00", "remainingPercent": 10,
                "resetsAt": 1_800_000_000 } } }),
            )
            .limits
            .remove(0)
        };
        let capped = cap("50.00", false);
        assert_eq!((capped.used, capped.max), (Some(45.0), Some(50.0)));
        assert_eq!(capped.used_percent, Some(90.0));
        assert_eq!(capped.state, State::Near);
        assert_eq!(cap("50.00", true).state, State::Reached);
        let open = cap("unlimited", false);
        assert!(open.unlimited && open.used_percent.is_none() && open.max.is_none());
        assert_eq!((open.used, open.state), (Some(45.0), State::Ok));
    }

    #[test]
    fn an_update_changes_what_it_carries_and_a_new_plan_starts_over() {
        let mut quota = crate::limits::Quota::default();
        let plus = json!({ "codex": { "planType": "plus", "primary": window(12.0, 300),
            "secondary": window(40.0, 10_080) } });
        quota.take(read(plus), 100);
        let update = |plan: Value, percent: f64| {
            limits(
                &json!({ "method": "account/rateLimits/updated", "params": { "rateLimits": {
                "limitId": "codex", "planType": plan, "primary": window(percent, 300),
                "secondary": null, "credits": null } } }),
            )
            .unwrap()
        };
        let used = |q: &crate::limits::Quota| -> Vec<Option<f64>> {
            q.limits.iter().map(|l| l.used_percent).collect()
        };
        quota.take(update(Value::Null, 14.0), 200);
        assert_eq!(used(&quota), [Some(14.0), Some(40.0)]);
        assert_eq!(quota.plan.as_deref(), Some("ChatGPT Plus"));
        quota.take(update(json!("pro"), 1.0), 300);
        assert_eq!(used(&quota), [Some(1.0)]);
        assert_eq!(quota.plan.as_deref(), Some("ChatGPT Pro"));
    }

    #[test]
    fn an_interrupted_turn_leaves_a_use_nobody_tells() {
        let mut cat = Command::new("true")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = cat.stdin.take().unwrap();
        let _ = cat.wait();
        let mut end = |status: &str, account: &str| {
            let mut codex = Codex::new(ours(), Path::new("/x"), None, None);
            codex.tokens.provider = OPENAI.into();
            codex.tokens.model = "gpt".into();
            codex.tokens.account = Some(account.into());
            codex.turning = true;
            let ended = json!({ "method": "turn/completed",
                "params": { "turn": { "status": status } } });
            let events = codex.message(&mut input, ended).unwrap();
            // The process ending later adds nothing.
            assert!(codex.stopped().is_empty());
            let spent = events.iter().filter(|e| matches!(e, Event::Spent { .. }));
            (spent.count(), matches!(events.last(), Some(Event::Done(_))))
        };
        assert_eq!(end("interrupted", "apiKey"), (1, true));
        assert_eq!(end("completed", "apiKey"), (0, true));
        assert_eq!(end("interrupted", "chatgpt"), (0, true));
    }

    #[test]
    fn an_account_without_a_plan_has_no_limits() {
        let account = |result: Value| limits(&json!({ "id": ACCOUNT, "result": result }));
        let key = account(json!({ "account": { "type": "apiKey" }, "requiresOpenaiAuth": true }));
        assert_eq!(key.unwrap().billing, Billing::PayPerUse);
        let nobody = account(json!({ "account": null, "requiresOpenaiAuth": true }));
        assert_eq!(nobody.unwrap().billing, Billing::SignedOut);
        let plan = json!({ "account": { "type": "chatgpt", "planType": "plus" } });
        assert_eq!(account(plan), None);
        let failed = json!({ "id": RATE_LIMITS, "error": { "code": -32600, "message": "no" } });
        assert_eq!(limits(&failed), None);
    }

    /// What a new Codex for `model` answers to `messages`, and what it was sent.
    fn told(model: Option<&str>, messages: &[Value]) -> (Vec<Event>, String) {
        let mut cat = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = cat.stdin.take().unwrap();
        let mut codex = Codex::new(ours(), Path::new("/run/work"), model, None);
        codex.begin(&mut input, &"open firefox".into()).unwrap();
        let answers = messages
            .iter()
            .flat_map(|m| codex.message(&mut input, m.clone()).unwrap())
            .collect();
        drop(input);
        let sent = String::from_utf8(cat.wait_with_output().unwrap().stdout).unwrap();
        (answers, sent)
    }

    #[test]
    fn a_turn_starts_only_with_someone_signed_in() {
        let ready = json!({ "id": INITIALIZE, "result": {} });
        let thread = |provider: &str| {
            json!({ "id": START_THREAD, "result": { "thread": { "id": "t" }, "model": "m",
                "modelProvider": provider } })
        };
        let nobody = json!({ "id": ACCOUNT, "result":
            { "account": null, "requiresOpenaiAuth": true } });
        let someone = json!({ "id": ACCOUNT, "result":
            { "account": { "type": "apiKey" }, "requiresOpenaiAuth": true } });
        let began = |sent: &str| sent.contains("turn/start");
        // Said at once, in whichever order the answers come, and nothing is asked of the model.
        for messages in [
            &[ready.clone(), nobody.clone()][..],
            &[ready.clone(), thread(OPENAI), nobody.clone()],
        ] {
            let (events, sent) = told(None, messages);
            assert!(
                matches!(&events[..], [Event::Done(Err(why))]
                    if why == "Codex isn't signed in: run `skyarch agent sign-in codex` in a terminal"),
                "{events:?}"
            );
            assert!(!began(&sent));
        }
        let (events, _) = told(Some("openai/gpt-6-luna"), &[ready.clone(), nobody.clone()]);
        assert_eq!(events.len(), 1);
        // Not before it is known, and once it is.
        let (events, sent) = told(None, &[ready.clone(), thread(OPENAI)]);
        assert!(events.is_empty() && !began(&sent));
        for last in [
            someone,
            // A Codex that can't say who is signed in is asked all the same.
            json!({ "id": ACCOUNT, "error": { "code": -32600, "message": "no" } }),
            // Nobody needs to be.
            json!({ "id": ACCOUNT, "result": { "account": null, "requiresOpenaiAuth": false } }),
        ] {
            for messages in [
                [ready.clone(), thread(OPENAI), last.clone()],
                [ready.clone(), last, thread(OPENAI)],
            ] {
                let (events, sent) = told(None, &messages);
                assert!(events.is_empty() && began(&sent), "{messages:?}");
            }
        }
        // A server of the user's own needs no sign-in.
        let (events, sent) = told(Some("local/qwen"), &[ready, nobody, thread("local")]);
        assert!(events.is_empty() && began(&sent));
    }

    #[test]
    fn tokens_are_spend_when_a_key_or_another_provider_pays() {
        let used = |input: u64, cached: u64, output: u64| {
            json!({ "method": "thread/tokenUsage/updated", "params": { "tokenUsage": { "total": {
                "totalTokens": input + output, "inputTokens": input, "cachedInputTokens": cached,
                "cacheWriteInputTokens": 0, "outputTokens": output,
                "reasoningOutputTokens": 1 } } } })
        };
        let run = |account: &str, provider: &str| -> Vec<Use> {
            let mut tokens = Tokens::default();
            let mut spent = Vec::new();
            for message in [
                json!({ "id": START_THREAD, "result": { "model": "gpt-6.2-sol",
                    "modelProvider": provider, "serviceTier": null } }),
                used(1000, 0, 10),
                // Who pays is told only now: what was used before counts too.
                json!({ "id": ACCOUNT, "result": { "account": { "type": account } } }),
                json!({ "id": PROVIDERS, "result": { "data": [
                    { "id": "openai", "baseUrl": null },
                    { "id": "local", "baseUrl": "http://127.0.0.1:8181/v1" },
                    { "id": "gateway", "baseUrl": "https://llm.example.com/v1" } ] } }),
                used(1000, 0, 10),
                used(3000, 1500, 30),
            ] {
                tokens.note(&message);
                spent.extend(tokens.told().into_iter().filter_map(|e| match e {
                    Event::Spent { used, .. } => Some(used),
                    Event::Done(_) | Event::Text(_) | Event::Step(_) => None,
                }));
            }
            spent
        };
        let keyed = run("apiKey", "openai");
        assert_eq!(keyed.len(), 2);
        assert_eq!((keyed[0].input, keyed[0].output), (1000, 10));
        assert_eq!((keyed[1].input, keyed[1].cache_read), (500, 1500));
        assert_eq!(keyed[1].output, 20);
        assert_eq!(keyed[1].model, "gpt-6.2-sol");
        assert!(run("chatgpt", "openai").is_empty());
        assert_eq!(run("chatgpt", "gateway").len(), 2);
        assert!(run("chatgpt", "local").is_empty());
    }

    #[test]
    fn a_picture_goes_beside_the_text() {
        let message = crate::attachments::given_for_test(false);
        let sent = steering(7, "thread-1", "turn-1", &message)["params"]["input"].clone();
        assert_eq!(
            sent[0],
            json!({ "type": "image", "url": "data:image/png;base64,AAAA" })
        );
        assert_eq!(sent[1]["text"], "what is it?");
    }
}
