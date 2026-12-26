//! What each agent offers, asked of the agent itself in its own protocol: whether it is installed
//! and signed in, its models and the efforts each takes. For the settings and the
//! chat's picker (the bus's `ai.skyarch.Agents1`).
//!
//! - Claude Code: `claude auth status --json` (signed in or not), then stream-json's `initialize`
//!   control request, whose answer lists the models with their effort levels. No model is asked.
//! - Codex: `codex app-server`'s `account/read`, `model/list` (for each provider) and
//!   `modelProvider/list`.
//! - Pi: its RPC mode's `get_available_models`, and `pi auth check` for each provider among them
//!   ([`super::pi`]).
//! - OpenCode: over ACP, the options of a session that is asked nothing, and `opencode auth list`
//!   ([`super::opencode`]).
//! - Antigravity: `agy login --status` and `agy models`, confined as always ([`super::antigravity`]).
//! - skyarch's own: its catalog of models, and the efforts each takes ([`skyarch_models::efforts`]).

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};
use skyarch_models::agents::{AGENTS, Agent};

use super::{Running, has_ended, kill_group, without_addresses};
use crate::start;

/// How long an agent may take to answer the probe.
const PROBE_LIMIT: Duration = Duration::from_secs(30);
/// How long an agent may take to sign out: OpenCode tells the provider, 25 s when that can't be
/// reached.
pub(super) const SIGN_OUT_LIMIT: Duration = Duration::from_secs(120);
/// How long a signed-out Codex may take to list the models of its other providers.
const SIGNED_OUT_LIMIT: Duration = Duration::from_secs(8);
/// How long an agent's status command may take when a chat or the usage limits wait for it.
pub(super) const STATUS_LIMIT: Duration = Duration::from_secs(5);
/// How long it may take in the probe: a Claude Code that is slow to start and signed out would
/// otherwise be listed as one that may answer.
const PROBE_STATUS_LIMIT: Duration = Duration::from_secs(20);
/// How often it is looked whether it has ended.
const STATUS_LOOK: Duration = Duration::from_millis(10);
/// How often a wait looks whether the harness was turned off.
const LOOK: Duration = Duration::from_millis(100);

/// What an agent offers.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct Info {
    pub id: String,
    pub name: String,
    pub installed: bool,
    /// Its version, when it says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Signed in; None when it doesn't apply (skyarch's own) or isn't known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signed_in: Option<bool>,
    /// The account, in words: `Claude Team`, `ChatGPT Plus`, `API key`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// What skyarch can sign it out of: Pi's and OpenCode's providers, the one account of the others.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub accounts: Vec<Account>,
    /// How the user signs in, themselves.
    pub sign_in: String,
    /// The models it can answer with now: signed out, only those that need no sign-in.
    pub models: Vec<ModelInfo>,
    /// Codex's model providers, or those of Pi's and OpenCode's that are paid by use; empty for the others.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<Provider>,
    /// Whether models can be added for it (skyarch's own, Codex's providers).
    pub adds_models: bool,
    /// Why it couldn't be asked, if it couldn't.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Why models that one might look for are missing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The person turned it off: it isn't started, so nothing of it is known.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
}

impl Info {
    /// The same agent, turned off.
    pub fn turned_off(&self, agent: &'static Agent) -> Info {
        Info {
            installed: self.installed,
            error: Some(agent.off()),
            off: true,
            ..base(agent)
        }
    }
}

/// Something an agent is signed in to, and can be signed out of here.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct Account {
    /// As the agent names it.
    pub id: String,
    pub name: String,
}

/// A model an agent offers.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct ModelInfo {
    /// As the agent names it: `opus`, `gpt-6-luna`, `local/Qwen4-35B` (skyarch's, Codex's of
    /// another provider).
    pub id: String,
    /// For people: `Opus 5.5`.
    pub name: String,
    pub description: String,
    /// The efforts it takes, least first; empty when it takes none.
    pub efforts: Vec<String>,
    /// Whether it sees pictures; none where nobody says.
    pub pictures: Option<bool>,
    /// Whether it reads PDFs, as far as the agent passes them on.
    pub pdf: bool,
    /// The agent's default model.
    pub default: bool,
}

/// A provider of an agent's models.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct Provider {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    pub default: bool,
}

/// Every agent, asked.
pub fn all() -> Vec<Info> {
    let handles: Vec<_> = AGENTS
        .iter()
        .map(|agent| thread::spawn(move || probe(agent)))
        .collect();
    handles
        .into_iter()
        .zip(AGENTS)
        .map(|(handle, agent)| {
            handle.join().unwrap_or_else(|_| Info {
                error: Some("the probe failed".into()),
                ..base(agent)
            })
        })
        .collect()
}

/// One agent, asked.
pub fn probe(agent: &'static Agent) -> Info {
    if !agent.is_harness() {
        return skyarch();
    }
    if agent.installed().is_none() {
        return base(agent);
    }
    let mut info = Info {
        installed: true,
        ..base(agent)
    };
    if let Err(why) = super::program(agent) {
        info.error = Some(why);
        return info;
    }
    let asked = match agent.id {
        "claude-code" => claude(agent, &mut info),
        "codex" => codex(agent, &mut info),
        skyarch_models::pi::ID => super::pi::probe(&mut info),
        skyarch_models::opencode::ID => super::opencode::probe(&mut info),
        skyarch_models::antigravity::ID => super::antigravity::probe(&mut info),
        _ => Ok(()),
    };
    if let Err(e) = asked {
        info.error = Some(e);
    }
    if info.signed_in == Some(false) {
        super::signed_out(agent);
    }
    info
}

fn base(agent: &Agent) -> Info {
    Info {
        id: agent.id.into(),
        name: agent.name.into(),
        sign_in: agent.sign_in.into(),
        adds_models: agent.id == "codex",
        ..Info::default()
    }
}

/// skyarch's own: the catalog's models, with the efforts each takes.
fn skyarch() -> Info {
    let mut info = Info {
        installed: true,
        adds_models: true,
        version: Some(env!("CARGO_PKG_VERSION").into()),
        ..base(&AGENTS[0])
    };
    let listed = skyarch_models::Paths::user().and_then(|paths| {
        let catalog = skyarch_models::Catalog::load(&paths)?;
        let servers = catalog.servers();
        Ok((skyarch_models::list(&paths, &catalog)?, servers))
    });
    match listed {
        Ok((entries, servers)) => {
            info.models = entries
                .into_iter()
                .map(|entry| {
                    let server = servers.iter().find(|s| s.id == entry.server);
                    let told = |s| skyarch_models::efforts_told(s, &entry.model, &entry.about);
                    let efforts = server.map(told).unwrap_or_default();
                    ModelInfo {
                        name: entry.shown().to_owned(),
                        description: entry.server.clone(),
                        efforts: efforts.iter().map(|e| e.as_str().to_owned()).collect(),
                        pictures: entry.vision,
                        pdf: match entry.about.pdf {
                            Some(reads) => reads,
                            None => server.is_some_and(skyarch_models::Server::reads_pdfs),
                        },
                        default: entry.active,
                        id: entry.name,
                    }
                })
                .collect();
        }
        Err(e) => info.error = Some(e.to_string()),
    }
    info
}

/// What one of an agent's own commands said.
pub(crate) struct Said {
    pub(super) ok: bool,
    pub(crate) output: String,
    pub(super) error: String,
}

impl Said {
    /// Why it failed: the last line of its errors, else of what it said, without mail addresses.
    pub(super) fn why(&self) -> String {
        let line = [&self.error, &self.output]
            .into_iter()
            .find_map(|text| text.lines().rfind(|line| !line.trim().is_empty()))
            .unwrap_or("it gave no reason");
        without_addresses(line)
    }
}

/// Runs a command of `harness`'s that asks no model, for as long as a probe may take. It ends when
/// the harness is turned off.
pub(super) fn run(command: Command, harness: &'static Agent) -> Result<Said, String> {
    said_by(command, harness.name, PROBE_LIMIT, Some(harness), false)
}

/// [`run`] in a group of its own, all of which ends with it.
pub(super) fn run_in_group(command: Command, harness: &'static Agent) -> Result<Said, String> {
    said_by(command, harness.name, PROBE_LIMIT, Some(harness), true)
}

/// Runs a command of the agent `name` to its end, for as long as `limit`, also when the agent is
/// turned off meanwhile: half a sign-out is worse than none.
pub(crate) fn run_within(command: Command, name: &str, limit: Duration) -> Result<Said, String> {
    said_by(command, name, limit, None, false)
}

/// Runs a command that signs `harness` out as [`run_within`] does, in a group of its own, all of which
/// ends with it.
pub(super) fn sign_out_in_group(command: Command, harness: &Agent) -> Result<Said, String> {
    said_by(command, harness.name, SIGN_OUT_LIMIT, None, true)
}

fn said_by(
    mut command: Command,
    name: &str,
    limit: Duration,
    ends_with: Option<&'static Agent>,
    group: bool,
) -> Result<Said, String> {
    if group {
        command.process_group(0);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child =
        start::spawn(&mut command).map_err(|e| format!("could not start {name}: {e}"))?;
    let running = match ends_with {
        Some(harness) => Some((Running::of(harness, &mut child)?, harness)),
        None => None,
    };
    let output = Collected::from(child.stdout.take().expect("piped"));
    let error = Collected::from(child.stderr.take().expect("piped"));
    let until = Instant::now() + limit;
    while !has_ended(&child) && Instant::now() < until {
        thread::sleep(Duration::from_millis(20));
    }
    let ended = has_ended(&child);
    if group {
        kill_group(&child);
    }
    if let Some((running, _)) = &running {
        running.forget();
    }
    if !ended {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|e| format!("{name}: {e}"))?;
    if !ended {
        return Err(format!("{name} didn't answer"));
    }
    if let Some(why) = running.and_then(|(running, _)| running.why_ended()) {
        return Err(why);
    }
    if status.code().is_none() {
        return Err(format!("{name} stopped ({status})"));
    }
    let until = Instant::now() + LAST_WORDS;
    Ok(Said {
        ok: status.success(),
        output: output.text(until),
        error: error.text(until),
    })
}

/// How long what a program wrote is still read once it has ended: that takes no time, unless one it
/// started holds its output open.
const LAST_WORDS: Duration = Duration::from_secs(1);

/// What a program writes, read while it runs.
struct Collected {
    text: Arc<Mutex<Vec<u8>>>,
    /// Closed at its end.
    end: mpsc::Receiver<()>,
}

impl Collected {
    fn from(mut pipe: impl Read + Send + 'static) -> Collected {
        let text = Arc::new(Mutex::new(Vec::new()));
        let kept = text.clone();
        let (open, end) = mpsc::channel();
        thread::spawn(move || {
            let _open: mpsc::Sender<()> = open;
            let mut part = [0; 8192];
            loop {
                let read = match pipe.read(&mut part) {
                    Ok(0) => break,
                    Ok(read) => read,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
                kept.extend_from_slice(&part[..read]);
            }
        });
        Collected { text, end }
    }

    /// All of it, or what there is at `until`.
    fn text(&self, until: Instant) -> String {
        let left = until.saturating_duration_since(Instant::now());
        let _ = self.end.recv_timeout(left);
        let text = self.text.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&text).into_owned()
    }
}

/// A program spoken to in lines of JSON: what it writes comes on a channel, and it is stopped
/// when dropped.
pub(super) struct Talk {
    child: std::process::Child,
    running: Running,
    input: std::process::ChildStdin,
    lines: mpsc::Receiver<Value>,
    /// Messages read while waiting for another: answers may come in any order.
    kept: Vec<Value>,
    until: Instant,
}

impl Talk {
    /// Starts `command`, which is `harness`'s program.
    pub(super) fn start(harness: &'static Agent, mut command: Command) -> Result<Talk, String> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child =
            start::spawn(&mut command).map_err(|e| format!("could not start it: {e}"))?;
        let running = Running::of(harness, &mut child)?;
        let input = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if let Ok(value) = serde_json::from_str::<Value>(&line)
                    && sender.send(value).is_err()
                {
                    break;
                }
            }
        });
        Ok(Talk {
            child,
            running,
            input,
            lines,
            kept: Vec::new(),
            until: Instant::now() + PROBE_LIMIT,
        })
    }

    pub(super) fn send(&mut self, message: &Value) -> Result<(), String> {
        let mut line = message.to_string();
        line.push('\n');
        self.input
            .write_all(line.as_bytes())
            .and_then(|()| self.input.flush())
            .map_err(|e| format!("it stopped listening: {e}"))
    }

    /// The first message that `wanted` picks; the others are kept for later waits.
    pub(super) fn wait(&mut self, wanted: impl Fn(&Value) -> bool) -> Result<Value, String> {
        if let Some(at) = self.kept.iter().position(&wanted) {
            return Ok(self.kept.remove(at));
        }
        loop {
            if let Some(why) = self.running.why_ended() {
                return Err(why);
            }
            let left = self.until.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left.min(LOOK)) {
                Err(mpsc::RecvTimeoutError::Timeout) if left > LOOK => {}
                Ok(message) if wanted(&message) => return Ok(message),
                Ok(message) => {
                    if self.kept.len() < 256 {
                        self.kept.push(message);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => return Err("it didn't answer".into()),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err("it stopped".into()),
            }
        }
    }
}

impl Drop for Talk {
    fn drop(&mut self) {
        self.running.forget();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// How a short program that was to tell something ended, and what it wrote: not for any log, as it may
/// have parts of a key.
#[derive(Default)]
pub(super) struct Told {
    /// None when a signal ended it.
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Runs `command`, one of `harness`'s, to its end. None when it couldn't be run, took longer than
/// `limit`, is no longer waited for (`stopping`), or its harness is turned off; it is stopped then.
pub(super) fn finished(
    harness: &'static Agent,
    mut command: Command,
    limit: Duration,
    stopping: &dyn Fn() -> bool,
) -> Option<Told> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = start::spawn(&mut command).ok()?;
    let running = Running::of(harness, &mut child).ok()?;
    let stdout = read_all(child.stdout.take().expect("piped"));
    let stderr = read_all(child.stderr.take().expect("piped"));
    let until = Instant::now() + limit;
    let goes_on = || Instant::now() < until && !stopping();
    let status = loop {
        match running.try_wait(&mut child) {
            Ok(Some(_)) if running.why_ended().is_some() => return None,
            Ok(Some(status)) => break status,
            Ok(None) if goes_on() => thread::sleep(STATUS_LOOK),
            _ => {
                running.forget();
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    // A program it left behind may hold its output open.
    let written = |all: mpsc::Receiver<Vec<u8>>| loop {
        match all.recv_timeout(STATUS_LOOK) {
            Ok(all) => break Some(all),
            Err(mpsc::RecvTimeoutError::Timeout) if goes_on() => {}
            Err(_) => break None,
        }
    };
    Some(Told {
        code: status.code(),
        stdout: written(stdout)?,
        stderr: written(stderr)?,
    })
}

/// All that comes from `pipe`, read on a thread of its own.
fn read_all(mut pipe: impl Read + Send + 'static) -> mpsc::Receiver<Vec<u8>> {
    let (sender, all) = mpsc::channel();
    thread::spawn(move || {
        let mut read = Vec::new();
        let _ = pipe.read_to_end(&mut read);
        let _ = sender.send(read);
    });
    all
}

/// Claude Code: signed in (`claude auth status --json`; not known if that takes too long), then its
/// models (`initialize`).
fn claude(agent: &'static Agent, info: &mut Info) -> Result<(), String> {
    let told = super::claude::auth_status(agent, PROBE_STATUS_LIMIT, &|| false);
    if let Some(status) = told.and_then(|t| serde_json::from_slice::<Value>(&t.stdout).ok()) {
        info.signed_in = status["loggedIn"].as_bool();
        info.account = status["subscriptionType"]
            .as_str()
            .map(|plan| format!("Claude {}", capitalized(plan)))
            .or_else(|| status["authMethod"].as_str().map(str::to_owned));
        if info.signed_in == Some(true) {
            info.accounts = vec![Account {
                id: skyarch_models::claude_code::ACCOUNT.into(),
                name: "Anthropic".into(),
            }];
        }
    }
    let (_passing, mut talk) = super::claude::ask(agent)?;
    talk.send(&json!({
        "type": "control_request",
        "request_id": "skyarch-probe",
        "request": { "subtype": "initialize" },
    }))?;
    let answer = talk.wait(|m| {
        m["type"] == "control_response" && m["response"]["request_id"] == "skyarch-probe"
    })?;
    read_claude(&answer["response"]["response"], info);
    if info.signed_in == Some(false) {
        // It lists models even signed out, but not the account's, and none would answer.
        info.models.clear();
    }
    Ok(())
}

/// The models and version from Claude Code's answer to `initialize`.
fn read_claude(answer: &Value, info: &mut Info) {
    info.version = answer["claude_code_version"].as_str().map(str::to_owned);
    info.models = answer["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let id = model["value"].as_str()?.to_owned();
            Some(ModelInfo {
                pictures: Some(true),
                pdf: true,
                default: id == "default",
                name: model["displayName"].as_str().unwrap_or(&id).to_owned(),
                description: model["description"].as_str().unwrap_or_default().to_owned(),
                efforts: model["supportedEffortLevels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|e| e.as_str().map(str::to_owned))
                    .collect(),
                id,
            })
        })
        .collect();
}

/// Codex: its account, providers and each provider's models.
fn codex(agent: &'static Agent, info: &mut Info) -> Result<(), String> {
    let (_passing, command) = super::codex::ask()?;
    let mut talk = Talk::start(agent, command)?;
    let answer = |talk: &mut Talk, id: u64| -> Result<Value, String> {
        let message = talk.wait(|m| m["id"] == id && m.get("method").is_none())?;
        match message.get("error") {
            Some(error) => Err(format!(
                "Codex: {}",
                error["message"].as_str().unwrap_or("no reason given")
            )),
            None => Ok(message["result"].clone()),
        }
    };
    talk.send(&json!({
        "id": 1,
        "method": "initialize",
        "params": { "clientInfo": {
            "name": "skyarch", "title": "skyarch", "version": env!("CARGO_PKG_VERSION"),
        } },
    }))?;
    let initialized = answer(&mut talk, 1)?;
    info.version = initialized["userAgent"]
        .as_str()
        .and_then(|agent| agent.split_whitespace().next())
        .and_then(|first| first.rsplit_once('/'))
        .map(|(_, version)| version.to_owned());
    talk.send(&json!({ "method": "initialized" }))?;
    talk.send(&json!({ "id": 2, "method": "account/read", "params": {} }))?;
    talk.send(&json!({ "id": 3, "method": "modelProvider/list", "params": {} }))?;
    let account = answer(&mut talk, 2)?;
    read_codex_account(&account, info);
    let providers = answer(&mut talk, 3).unwrap_or_default();
    info.providers = read_codex_providers(&providers);
    // Its own models come from its service once signed in; until then it doesn't answer. A server
    // of the user's own needs no sign-in, so its models are asked for all the same.
    let signed_out = info.signed_in == Some(false);
    if signed_out {
        talk.until = Instant::now() + SIGNED_OUT_LIMIT;
    }
    let default = info
        .providers
        .iter()
        .find(|p| p.default)
        .map(|p| p.id.clone());
    // Each provider's models; the default provider's by their own name.
    let mut asked: Vec<(u64, Option<String>)> = Vec::new();
    if !signed_out {
        asked.push((4, None));
    }
    for (n, provider) in info.providers.iter().enumerate() {
        let own_server = provider.base_url.is_some();
        if Some(&provider.id) != default.as_ref() && (own_server || !signed_out) {
            asked.push((5 + n as u64, Some(provider.id.clone())));
        }
    }
    for (id, provider) in &asked {
        let mut params = json!({});
        if let Some(provider) = provider {
            params["modelProvider"] = json!(provider);
        }
        talk.send(&json!({ "id": id, "method": "model/list", "params": params }))?;
    }
    for (id, provider) in asked {
        match answer(&mut talk, id) {
            Ok(list) => info
                .models
                .extend(read_codex_models(&list, provider.as_deref())),
            Err(e) if provider.is_none() => return Err(e),
            Err(_) => {}
        }
    }
    Ok(())
}

fn read_codex_account(answer: &Value, info: &mut Info) {
    let account = &answer["account"];
    info.signed_in = Some(!account.is_null() || answer["requiresOpenaiAuth"] == false);
    if !account.is_null() {
        info.accounts = vec![Account {
            id: skyarch_models::codex::ACCOUNT.into(),
            name: "OpenAI".into(),
        }];
    }
    info.account = match account["type"].as_str() {
        Some("chatgpt") => Some(match account["planType"].as_str() {
            Some(plan) => format!("ChatGPT {}", capitalized(plan)),
            None => "ChatGPT".into(),
        }),
        Some("apiKey") => Some("API key".into()),
        Some(other) => Some(capitalized(other)),
        None => None,
    };
}

fn read_codex_providers(answer: &Value) -> Vec<Provider> {
    let default = answer["defaultProviderId"].as_str();
    answer["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let id = p["id"].as_str()?.to_owned();
            Some(Provider {
                name: p["name"].as_str().unwrap_or(&id).to_owned(),
                base_url: p["baseUrl"].as_str().map(str::to_owned),
                default: Some(id.as_str()) == default,
                id,
            })
        })
        .collect()
}

/// Codex's models of a provider: those of another provider than the default named
/// `provider/model`.
fn read_codex_models(answer: &Value, provider: Option<&str>) -> Vec<ModelInfo> {
    answer["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["hidden"] != true)
        .filter_map(|m| {
            let model = m["model"].as_str().or(m["id"].as_str())?;
            let id = match provider {
                Some(provider) => format!("{provider}/{model}"),
                None => model.to_owned(),
            };
            Some(ModelInfo {
                name: m["displayName"].as_str().unwrap_or(model).to_owned(),
                description: m["description"].as_str().unwrap_or_default().to_owned(),
                efforts: m["supportedReasoningEfforts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|e| e["reasoningEffort"].as_str().map(str::to_owned))
                    .collect(),
                pictures: m["inputModalities"]
                    .as_array()
                    .map(|kinds| kinds.iter().any(|kind| kind == "image")),
                pdf: false,
                default: provider.is_none() && m["isDefault"] == true,
                id,
            })
        })
        .collect()
}

/// `team` is `Team`, `plus` is `Plus`.
pub(super) fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn sh(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }

    #[test]
    fn what_a_program_left_running_isnt_waited_for() {
        let began = Instant::now();
        // It holds both outputs open; its number is told so that it can be ended here.
        let script = "sleep 60 & echo $!; echo err >&2; exit 3";
        let said = run_within(sh(script), "sh", PROBE_LIMIT).unwrap();
        assert!(began.elapsed() < Duration::from_secs(20));
        assert_eq!((said.ok, said.why()), (false, "err".to_owned()));
        let left = said.output.trim();
        assert!(left.parse::<u32>().is_ok(), "{left:?}");
        let ended = Command::new("kill").arg(left).status().unwrap();
        assert!(ended.success());
        // Unless it is in the group that ends with it.
        let harness = Agent::find("antigravity").unwrap();
        let said = run_in_group(sh("sleep 60 & echo $!"), harness).unwrap();
        let stat = format!("/proc/{}/stat", said.output.trim());
        let until = Instant::now() + Duration::from_secs(5);
        // One that nobody has waited for yet is dead too.
        while std::fs::read_to_string(&stat).is_ok_and(|stat| !stat.contains(") Z ")) {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(5));
        }
        // All of a lot is read, none being left open.
        let said = run_within(sh("head -c 300000 /dev/zero"), "sh", PROBE_LIMIT).unwrap();
        assert!(said.ok && said.output.len() == 300_000);
    }

    #[test]
    fn a_short_program_is_waited_for_only_as_long_as_somebody_waits() {
        // Alone, since whether a harness is on is looked up in the home folder.
        if alone("a_short_program_is_waited_for_only_as_long_as_somebody_waits").is_none() {
            return;
        }
        let claude = Agent::find("claude-code").unwrap();
        let finished = |command, stopping: &dyn Fn() -> bool| {
            finished(claude, command, STATUS_LIMIT, stopping)
        };
        let told = finished(sh("echo out; echo err >&2; exit 3"), &|| false).unwrap();
        assert_eq!(told.code, Some(3));
        assert_eq!(
            (&told.stdout[..], &told.stderr[..]),
            (&b"out\n"[..], &b"err\n"[..])
        );
        // Stopped, it is left at once, and so is what it left behind with its output.
        for script in ["exec sleep 30", "sleep 3 & exit 0"] {
            let began = Instant::now();
            let stopping = || began.elapsed() > Duration::from_millis(100);
            assert!(finished(sh(script), &stopping).is_none(), "{script}");
            assert!(began.elapsed() < Duration::from_secs(2), "{script}");
        }
        assert!(finished(Command::new("/no/such/program"), &|| false).is_none());
    }

    #[test]
    fn claude_models_come_with_their_efforts() {
        let answer = json!({
            "claude_code_version": "2.1.312",
            "models": [
                { "value": "default", "displayName": "Default (recommended)", "description": "Opus 5.5",
                  "supportedEffortLevels": ["low", "medium", "high", "xhigh", "max"] },
                { "value": "claude-haiku-4-5-20251001", "displayName": "Haiku 4.5", "description": "Fastest" },
            ],
        });
        let mut info = Info::default();
        read_claude(&answer, &mut info);
        assert_eq!(info.version.as_deref(), Some("2.1.312"));
        assert_eq!(info.models.len(), 2);
        assert!(info.models[0].default);
        assert_eq!(info.models[0].efforts.len(), 5);
        assert!(info.models[1].efforts.is_empty());
    }

    #[test]
    fn codex_models_of_another_provider_are_named_by_it() {
        let list = json!({ "data": [
            { "id": "m1", "model": "gpt-6-luna", "displayName": "GPT-6 Luna", "description": "",
              "isDefault": true, "hidden": false,
              "supportedReasoningEfforts": [{ "reasoningEffort": "low", "description": "" },
                                            { "reasoningEffort": "high", "description": "" }] },
            { "id": "m2", "model": "secret", "displayName": "Hidden", "description": "", "hidden": true,
              "supportedReasoningEfforts": [] },
        ] });
        let models = read_codex_models(&list, None);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "gpt-6-luna");
        assert!(models[0].default);
        assert_eq!(models[0].efforts, ["low", "high"]);
        let local = read_codex_models(&list, Some("local"));
        assert_eq!(local[0].id, "local/gpt-6-luna");
        assert!(!local[0].default);
    }

    #[test]
    fn a_codex_account_reads_in_words() {
        let mut info = Info::default();
        read_codex_account(
            &json!({ "account": { "type": "chatgpt", "email": "x", "planType": "plus" },
                     "requiresOpenaiAuth": true }),
            &mut info,
        );
        assert_eq!(info.signed_in, Some(true));
        assert_eq!(info.account.as_deref(), Some("ChatGPT Plus"));
        let mut info = Info::default();
        read_codex_account(
            &json!({ "account": null, "requiresOpenaiAuth": true }),
            &mut info,
        );
        assert_eq!(info.signed_in, Some(false));
    }

    /// Runs the test `name` again by itself, with a home of its own, and says there which that is: the
    /// harnesses are looked for in it, and nothing of the person's is touched.
    fn alone(name: &str) -> Option<std::path::PathBuf> {
        const HOME: &str = "SKYARCH_TEST_HOME";
        if let Some(home) = std::env::var_os(HOME) {
            return Some(home.into());
        }
        let home = std::env::temp_dir().join(format!("skyarchd-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let ran = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("harness::probe::tests::{name}")])
            .env_clear()
            .env(HOME, &home)
            .env("HOME", &home)
            .env("XDG_RUNTIME_DIR", home.join("run"))
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        std::fs::remove_dir_all(&home).unwrap();
        let said = String::from_utf8_lossy(&ran.stdout).into_owned();
        assert!(ran.status.success() && said.contains("1 passed"), "{said}");
        None
    }

    /// Puts a stand-in for the harness's program `name` where skyarch's copy of it goes in `home`.
    fn stand_in(home: &Path, name: &str, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        let harness = AGENTS.iter().find(|a| a.program == name).unwrap();
        let program = harness.own_copy().unwrap().1.unwrap();
        assert!(program.starts_with(home));
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// One that runs for a minute is asked something, and turned off meanwhile.
    #[test]
    fn what_a_harness_has_running_ends_when_it_is_turned_off() {
        let Some(home) = alone("what_a_harness_has_running_ends_when_it_is_turned_off") else {
            return;
        };
        let pid = home.join("pid");
        for name in ["claude", "codex"] {
            // The second doesn't end when asked to.
            let trap = if name == "codex" {
                "trap '' TERM; "
            } else {
                ""
            };
            stand_in(
                &home,
                name,
                &format!(
                    "{trap}echo $$ > {}-{name}\nsleep 60 & wait; sleep 60",
                    pid.display()
                ),
            );
        }
        let paths = skyarch_models::Paths::user().unwrap();
        let runs = |name: &str| -> Option<bool> {
            let pid = std::fs::read_to_string(format!("{}-{name}", pid.display())).ok()?;
            let pid = Some(pid.trim()).filter(|pid| !pid.is_empty())?;
            Some(Path::new("/proc").join(pid).exists())
        };
        for (id, name) in [("claude-code", "claude"), ("codex", "codex")] {
            let agent = Agent::find(id).unwrap();
            let (starts, started) = mpsc::channel();
            let asked = thread::spawn(move || {
                let program = crate::harness::program(agent).unwrap();
                let mut talk = Talk::start(agent, Command::new(program)).unwrap();
                starts.send(()).unwrap();
                talk.wait(|_| true).unwrap_err()
            });
            // It may run before the daemon has it in its list.
            started.recv().unwrap();
            while runs(name) != Some(true) {
                thread::sleep(Duration::from_millis(10));
            }
            // Nothing ends while it is on.
            crate::harness::end_turned_off();
            assert_eq!(runs(name), Some(true));
            skyarch_models::agents::turn(&paths, id, false).unwrap();
            let began = Instant::now();
            crate::harness::end_turned_off();
            assert!(began.elapsed() < Duration::from_secs(10));
            let why = asked.join().unwrap();
            assert!(
                why.contains("turned off") || why.contains("stopped"),
                "{why}"
            );
            assert_eq!(runs(name), Some(false), "{name}");
            // One that was on its way when that happened doesn't get further.
            let program = agent.installed().unwrap();
            assert!(Talk::start(agent, Command::new(program)).is_err());
        }
    }

    /// One that never says whether anybody is signed in.
    #[test]
    fn a_status_command_that_hangs_ends_by_itself_and_when_its_harness_is_turned_off() {
        let Some(home) =
            alone("a_status_command_that_hangs_ends_by_itself_and_when_its_harness_is_turned_off")
        else {
            return;
        };
        let asked = home.join("asked");
        let hangs = format!(
            "case $1 in auth|login) echo $$ > {}; exec sleep 60;; esac",
            asked.display()
        );
        stand_in(&home, "claude", &hangs);
        stand_in(&home, "codex", &hangs);
        let runs = || {
            let pid = std::fs::read_to_string(&asked).ok()?;
            let pid = Some(pid.trim()).filter(|pid| !pid.is_empty())?;
            Some(Path::new("/proc").join(pid).exists())
        };
        let [claude, codex] = ["claude-code", "codex"].map(|id| Agent::find(id).unwrap());

        // A chat or the usage limits give it up soon.
        let began = Instant::now();
        let said = super::super::claude::signed_out(claude, &|| false);
        assert_eq!(said, None);
        assert!(began.elapsed() >= STATUS_LIMIT);
        assert!(began.elapsed() < STATUS_LIMIT + Duration::from_secs(5));
        assert_eq!(runs(), Some(false));

        let paths = skyarch_models::Paths::user().unwrap();
        let off_while = |agent: &'static Agent, ask: fn(&'static Agent) -> Option<String>| {
            skyarch_models::agents::turn(&paths, agent.id, true).unwrap();
            let _ = std::fs::remove_file(&asked);
            let asking = thread::spawn(move || ask(agent));
            while runs() != Some(true) {
                thread::sleep(Duration::from_millis(10));
            }
            skyarch_models::agents::turn(&paths, agent.id, false).unwrap();
            let began = Instant::now();
            crate::harness::end_turned_off();
            let said = asking.join().unwrap();
            assert!(began.elapsed() < Duration::from_secs(2), "{}", agent.id);
            assert_eq!(runs(), Some(false), "{}", agent.id);
            said
        };
        // The list of agents, the usage limits, and before a request in a chat.
        assert_eq!(off_while(claude, |a| probe(a).error), Some(claude.off()));
        let limits = |a: &'static Agent| crate::harness::read_limits(a).err();
        assert_eq!(off_while(claude, limits), Some(claude.off()));
        let status = |a: &'static Agent| {
            let said = super::super::codex::signed_out(a, &|| false);
            said.map(|out| out.to_string())
        };
        assert_eq!(off_while(codex, status), None);
    }

    /// Nobody is signed in to it, and it takes longer to say so than a chat would wait.
    #[test]
    fn a_slow_claude_code_is_still_listed_as_signed_out() {
        let Some(home) = alone("a_slow_claude_code_is_still_listed_as_signed_out") else {
            return;
        };
        let slow = STATUS_LIMIT.as_secs() + 1;
        let says = format!("[ \"$1\" = auth ] && sleep {slow} && echo '{{\"loggedIn\": false}}'");
        stand_in(&home, "claude", &says);
        let info = probe(Agent::find("claude-code").unwrap());
        assert_eq!(info.signed_in, Some(false), "{info:?}");
    }

    /// What Pi and OpenCode are asked by commands of their own.
    #[test]
    fn a_command_of_a_harness_ends_when_it_is_turned_off_but_a_sign_out_is_finished() {
        let Some(home) =
            alone("a_command_of_a_harness_ends_when_it_is_turned_off_but_a_sign_out_is_finished")
        else {
            return;
        };
        let paths = skyarch_models::Paths::user().unwrap();
        let pi = Agent::find(skyarch_models::pi::ID).unwrap();
        let begun = |name: &str| home.join(name);
        let command = |name: &str, rest: &str| {
            let script = format!("echo > {}; {rest}", begun(name).display());
            let mut command = Command::new("sh");
            command.args(["-c", &script]);
            command
        };
        let asking = command("asking", "exec sleep 60");
        let signing_out = command("signing-out", "sleep 1; echo done");
        let asked = thread::spawn(move || run(asking, pi));
        let signed_out = thread::spawn(move || run_within(signing_out, pi.name, SIGN_OUT_LIMIT));
        while !(begun("asking").exists() && begun("signing-out").exists()) {
            thread::sleep(Duration::from_millis(10));
        }
        skyarch_models::agents::turn(&paths, pi.id, false).unwrap();
        crate::harness::end_turned_off();
        assert_eq!(asked.join().unwrap().err(), Some(pi.off()));
        assert_eq!(signed_out.join().unwrap().unwrap().output.trim(), "done");
        // Nor is another begun.
        assert_eq!(run(command("later", "true"), pi).err(), Some(pi.off()));
    }

    /// Its `claude` and `codex` only note that they were started.
    #[test]
    fn a_harness_turned_off_is_not_started() {
        let Some(home) = alone("a_harness_turned_off_is_not_started") else {
            return;
        };
        let started = home.join("started");
        // The two with a stand-in: others needn't be there.
        let harnesses = ["claude-code", "codex"].map(|id| Agent::find(id).unwrap());
        for name in ["claude", "codex"] {
            stand_in(
                &home,
                name,
                &format!("echo {name} >> {}\nexit 1", started.display()),
            );
        }
        // All that the daemon asks of a harness by itself; which of them ran.
        let ask = || {
            let infos = super::all();
            for agent in harnesses {
                assert!(crate::harness::read_limits(agent).is_err());
            }
            let ran = std::fs::read_to_string(&started).unwrap_or_default();
            let _ = std::fs::remove_file(&started);
            let ran = ["claude", "codex"].map(|name| ran.lines().any(|l| l == name));
            (infos, ran)
        };
        let paths = skyarch_models::Paths::user().unwrap();
        assert_eq!(ask().1, [true, true]);
        skyarch_models::agents::turn(&paths, "codex", false).unwrap();
        assert_eq!(ask().1, [true, false]);
        skyarch_models::agents::turn(&paths, "claude-code", false).unwrap();
        let (infos, ran) = ask();
        assert_eq!(ran, [false, false]);
        for agent in harnesses {
            let info = infos.iter().find(|i| i.id == agent.id).unwrap();
            assert!(info.installed, "{info:?}");
            assert!(info.error.as_ref().unwrap().contains("turned off"));
        }
    }
}

#[cfg(test)]
mod live {
    #[test]
    #[ignore = "asks the Claude Code and Codex installed here"]
    fn probe_what_is_installed() {
        for info in super::all() {
            eprintln!(
                "{}: installed {} version {:?} signed in {:?} account {:?} models {} error {:?}",
                info.id,
                info.installed,
                info.version,
                info.signed_in,
                info.account,
                info.models.len(),
                info.error
            );
            for m in info.models.iter().take(3) {
                eprintln!(
                    "   {} ({}) efforts {:?} default {}",
                    m.id, m.name, m.efforts, m.default
                );
            }
        }
    }

    #[test]
    #[ignore = "asks the Claude Code and Codex installed here for the account's usage limits"]
    fn read_the_limits_of_what_is_installed() {
        for agent in super::AGENTS.iter().filter(|a| a.installed().is_some()) {
            match crate::harness::read_limits(agent) {
                Ok(reading) => eprintln!("{}: {reading:#?}", agent.id),
                Err(e) => eprintln!("{}: {e}", agent.id),
            }
        }
    }
}
