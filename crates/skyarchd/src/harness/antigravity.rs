//! Google's Antigravity CLI, headless: `agy` with stream-json input and output. Each request is a
//! `user` event; the turn ends with a `result` event carrying the reply. It starts only confined,
//! in a folder of skyarch's own (`skyarch_models::antigravity`), with a configuration written
//! afresh: skyarch's tools and no others, but `read_file` for the next point.
//!
//! **Pictures.** It gives its model the pictures of MCP tools only when they are small (about 8
//! KB). A larger one, so every screenshot, it saves in its own folder and tells the model where;
//! the model opens it with `read_file`, which its settings allow there alone. They go when the
//! conversation is over.
//!
//! **Only these tools.** Its `init` event lists the tools of the program, always the same 60, and not those
//! the agent has: `read_file` and skyarch's aren't among them, and the others are there with an agent that
//! has none. So what is checked is that it took skyarch's agent and permissions, and the name of each
//! tool as it is called ([`other_tool`]).
//!
//! **Stopping.** It has no message to interrupt a turn: an interrupt signal ends the turn and the
//! process, and a new process goes on with the conversation by its ID ([`Resume`]).
//!
//! **Models.** The effort is part of a model's name (`gemini-helium-high`). They are shown as one
//! model with its efforts, and Auto is [`AUTO`], since its documentation doesn't say what it
//! would choose.
//!
//! **Usage limits.** `agy usage --json` tells what is left, without a model turn. Nothing comes
//! during a turn, so they are read again after one, in a process of its own.
//!
//! **Signing in.** Without a keyring its sign-in is a file in its state
//! (`~/.local/share/skyarch/antigravity/home/.gemini/antigravity-cli`). Neither which file nor what else
//! is written to it is documented, so its time isn't taken to say when the sign-in was renewed. How
//! long it lasts isn't known; Antigravity renews it by itself. `agy logout` ends it ([`sign_out`]).
//!
//! What Google refuses (a limit, the account) ends the request with its words; it isn't tried
//! again or put otherwise.

use std::collections::BTreeSet;
use std::io;
use std::path::Path;
use std::process::{ChildStdin, Command};
use std::sync::{Arc, Mutex};

use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};
use skyarch_model::{Effort, Use};
use skyarch_models::agents::Agent;
use skyarch_models::antigravity::{AGENT, ID, Places, Purpose};

use super::probe::{Account, Info, ModelInfo, Said, run_in_group, sign_out_in_group};
use super::running::signing_out;
use super::{Driver, Event, TOOL_TIMEOUT, instructions, send, without_addresses};
use crate::attachments::Given;
use crate::gateway::Way;
use crate::limits::{Billing, Covers, Limit, Reading, State, label_for, window_label, words};
use crate::mcp;
use crate::meter;

/// What it is told beside [`instructions`]: how it gets to see a screenshot.
const PICTURES: &str = "A screenshot may come as a file: when a result says that a picture was \
saved or offloaded to a file, open that file with read_file at once and look at it there. That is \
the only use of read_file; it opens nothing else.";

/// The model asked when none is chosen: the cheaper of its two, and the one tried with skyarch.
const DEFAULT: &str = "gemini-4-hydrogen";
/// The effort at Auto: its documentation doesn't say which one it takes itself.
const AUTO: Effort = Effort::Medium;

/// What the names of skyarch's tools begin with in it.
const TOOLS: &str = "mcp_skyarch_";

/// What it is signed in to, as skyarch calls it: there is one account, whose address isn't kept.
pub(super) const ACCOUNT: &str = "google";

/// The error when it isn't signed in.
const SIGNED_OUT: &str = "you aren't signed in to Antigravity: sign in in the settings";

/// What is said when its status isn't that it is signed in ([`signed_in`]).
const COULDNT_TELL: &str = "Antigravity isn't signed in, or it couldn't tell, for example without a \
network: it says the same of both";

/// The models it listed last, by the names it takes, efforts and all.
static LISTED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// What a new process needs to go on with a conversation. None: it had none yet.
pub type Resume = Option<Arc<Conversation>>;

/// One of its conversations. Its pictures are deleted with the last that knows it.
#[derive(Debug)]
pub struct Conversation {
    id: String,
    places: Places,
}

impl Drop for Conversation {
    fn drop(&mut self) {
        self.places.forget_pictures(Some(&self.id));
    }
}

#[derive(Debug)]
pub struct Antigravity {
    /// The model it asks with a key of the person's, through skyarch's gateway.
    by_key: Option<String>,
    /// Whether a turn runs.
    turn: bool,
    places: Places,
    conversation: Resume,
    /// The model it says it runs on, as skyarch lists it: without the effort.
    runs_on: Option<String>,
    /// The reply that is being written.
    text: String,
    /// The steps of this turn that are to read something and didn't say what yet.
    unnamed: BTreeSet<u64>,
}

/// Deletes the pictures of all conversations: when the daemon starts there is none, but it may have
/// been killed in the middle of one.
pub fn clean_up() {
    if let Ok(places) = Places::user() {
        places.forget_pictures(None);
    }
}

/// The command and the driver of a conversation with `model` at `effort`, going on with `resume`.
pub fn start(
    skyarch: &Path,
    model: Option<&str>,
    effort: Option<&str>,
    way: Option<&Way>,
    resume: Resume,
) -> Result<(Command, Antigravity), String> {
    let places = Places::user().map_err(|e| e.to_string())?;
    let socket = skyarch_tools::control::mcp_socket_path().ok_or("XDG_RUNTIME_DIR isn't set")?;
    session(places, skyarch, &socket, (model, effort), way, resume)
}

fn session(
    places: Places,
    skyarch: &Path,
    socket: &Path,
    (model, effort): (Option<&str>, Option<&str>),
    way: Option<&Way>,
    resume: Resume,
) -> Result<(Command, Antigravity), String> {
    let tools: Vec<String> = mcp::tools()
        .iter()
        .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
        .collect();
    let runtime = socket
        .parent()
        .and_then(Path::parent)
        .ok_or("the daemon's socket has no folder")?;
    places
        .configure(
            &format!("{} {PICTURES}", instructions(false)),
            skyarch,
            runtime,
            &tools,
            TOOL_TIMEOUT.as_secs(),
        )
        .map_err(|e| format!("could not set up Antigravity: {e}"))?;
    let mut command = places
        .command(match way {
            Some(way) => Purpose::ConverseAt {
                skyarch,
                socket,
                port: way.port,
            },
            None => Purpose::Converse { skyarch, socket },
        })
        .map_err(|e| e.to_string())?;
    let (settings, model) = match way {
        Some(way) => {
            command
                .env("GEMINI_API_KEY", &way.token)
                .env("GOOGLE_GEMINI_BASE_URL", way.address());
            let settings = places
                .settings_by_key()
                .map_err(|e| format!("could not set up Antigravity: {e}"))?;
            (settings, variant(&[], Some(&way.model), effort))
        }
        None => {
            let listed = LISTED.lock().unwrap_or_else(|e| e.into_inner());
            (places.settings(), variant(&listed, model, effort))
        }
    };
    command
        .args(["--input-format", "stream-json"])
        .args(["--output-format", "stream-json"])
        .arg("--settings")
        .arg(settings)
        .arg("--disable-slash-commands")
        .args(["--agent", AGENT]);
    command.args(["--model", &model]);
    if let Some(conversation) = &resume {
        command.args(["--conversation", &conversation.id]);
    }
    let driver = Antigravity {
        by_key: way.map(|way| way.model.clone()),
        turn: false,
        places,
        conversation: resume,
        runs_on: None,
        text: String::new(),
        unnamed: BTreeSet::new(),
    };
    Ok((command, driver))
}

/// The name it takes for `model` at `effort`, of the models it `listed` (none known yet: as it
/// names them now).
fn variant(listed: &[String], model: Option<&str>, effort: Option<&str>) -> String {
    let model = model.map_or_else(|| default_of(listed), str::to_owned);
    // One without efforts, or named with its effort already.
    if listed.contains(&model) || family(&model).is_some() {
        return model;
    }
    format!("{model}-{}", effort.unwrap_or(AUTO.as_str()))
}

/// The model asked when none is chosen: [`DEFAULT`], or the first there is.
fn default_of(listed: &[String]) -> String {
    let models = || {
        listed
            .iter()
            .map(|name| family(name).map_or(name.as_str(), |(model, _)| model))
    };
    models()
        .find(|model| *model == DEFAULT)
        .or_else(|| models().next())
        .unwrap_or(DEFAULT)
        .to_owned()
}

/// A name's model and effort: `gemini-helium-high` is `gemini-helium` at high.
fn family(name: &str) -> Option<(&str, Effort)> {
    let (model, effort) = name.rsplit_once('-')?;
    Some((model, Effort::named(effort)?))
}

impl Driver for Antigravity {
    fn begin(&mut self, input: &mut ChildStdin, prompt: &Given) -> io::Result<()> {
        self.text.clear();
        self.unnamed.clear();
        self.turn = true;
        send(
            input,
            &json!({ "event": "user", "message": { "content": prompt.text } }),
        )
    }

    fn message(&mut self, _input: &mut ChildStdin, message: Value) -> io::Result<Vec<Event>> {
        self.note_conversation(&message);
        if let Some(name) = message["init"]["model"].as_str().filter(|n| !n.is_empty()) {
            let model = family(name).map_or(name, |(model, _)| model);
            self.runs_on = Some(model.to_owned());
        }
        if message["event"] == "step_update" {
            let step = &message["step_update"];
            if let Some(name) = other_tool(step) {
                return Ok(vec![Event::Done(Err(format!(
                    "Antigravity called another tool than skyarch's ({name}), so it was stopped"
                )))]);
            }
            if let Some(path) = self.other_file(step) {
                return Ok(vec![other_read(&path)]);
            }
            return Ok(self.written(&message["step_update"]).into_iter().collect());
        }
        let mut event = read(&message);
        if matches!(event, Some(Event::Done(Ok(_)))) && !self.unnamed.is_empty() {
            event = Some(other_read(DIDNT_SAY));
        }
        let mut spent = None;
        if message["event"] == "result" {
            self.turn = false;
            match (&self.by_key, Agent::find(ID)) {
                (Some(model), _) => spent = self::spent(model, &message["result"]["usage"]),
                (None, Some(agent)) => meter::refresh(agent),
                (None, None) => {}
            }
        }
        if self.by_key.is_some()
            && let Some(Event::Done(Err(why))) = &mut event
        {
            // Not the account's, which the words for it are about.
            let error = message["result"]["error"].as_str().unwrap_or(why);
            *why = format!("Gemini: {}", without_addresses(error));
        }
        Ok(spent.into_iter().chain(event).collect())
    }

    fn interrupt(&mut self, _input: &mut ChildStdin, process: u32) -> io::Result<bool> {
        let process = i32::try_from(process).ok().and_then(Pid::from_raw);
        match process.map(|pid| kill_process(pid, Signal::INT)) {
            // Gone already: the conversation goes on all the same.
            None | Some(Ok(()) | Err(rustix::io::Errno::SRCH)) => Ok(true),
            Some(Err(e)) => Err(e.into()),
        }
    }

    fn model(&self) -> Option<&str> {
        self.runs_on.as_deref()
    }

    fn goes_on_in(&self) -> Option<Resume> {
        Some(self.conversation.clone())
    }

    /// Its own tools may start something in the background.
    fn has_group(&self) -> bool {
        true
    }

    fn has_sign_in(&self) -> bool {
        true
    }

    /// With the user's plan it is never paid by use. With a key of theirs, a turn that was cut off doesn't say
    /// what it used.
    fn stopped(&mut self) -> Vec<Event> {
        let unknown = |model: String| Event::Spent {
            provider: skyarch_models::GEMINI.into(),
            used: Use {
                model,
                ..Use::default()
            },
            estimated: true,
        };
        match std::mem::take(&mut self.turn) {
            true => self.by_key.clone().map(unknown).into_iter().collect(),
            false => Vec::new(),
        }
    }
}

/// What a turn with a key used, as its `result` tells.
fn spent(model: &str, usage: &Value) -> Option<Event> {
    let count = |field: &str| usage[field].as_u64().unwrap_or(0);
    let (prompt, read) = (count("input_tokens"), count("cache_read_tokens"));
    let used = Use {
        model: model.to_owned(),
        input: prompt.saturating_sub(read),
        cache_read: read,
        // What it thought is in the whole, and is billed as output.
        output: count("total_tokens")
            .saturating_sub(prompt)
            .max(count("output_tokens")),
        reasoning: count("thinking_tokens"),
        ..Use::default()
    };
    (!used.is_empty()).then(|| Event::Spent {
        provider: skyarch_models::GEMINI.into(),
        used,
        estimated: true,
    })
}

/// Whether a step's `state` says that it came to nothing. How version 1.6.1 calls that isn't known: its
/// runs so far only had `ACTIVE` and `DONE`.
fn has_failed(state: &str) -> bool {
    let state = state.to_ascii_uppercase();
    ["ERROR", "FAIL", "CANCEL"]
        .iter()
        .any(|word| state.contains(word))
}

const DIDNT_SAY: &str = "it didn't say what";

/// That it read `what`, not a picture of the conversation.
fn other_read(what: &str) -> Event {
    Event::Done(Err(format!(
        "Antigravity read something else than a picture of this conversation ({what}), so it was \
         stopped"
    )))
}

/// The tool a step of a turn is of, or its sub-agent, unless it is one of skyarch's or `read_file`
/// ([`Antigravity::other_file`]). A step says so when the call has begun: what it does until the process
/// is stopped, it does within the confinement.
fn other_tool(step: &Value) -> Option<String> {
    if !step["subagent_info"].is_null() {
        return Some("a sub-agent".into());
    }
    if step["step_type"] != "tool" {
        return None;
    }
    let name = step["tool_name"].as_str().unwrap_or("?");
    let skyarchs = name
        .strip_prefix(TOOLS)
        .is_some_and(|name| mcp::names().iter().any(|own| own == name));
    (!skyarchs && name != "read_file").then(|| name.to_owned())
}

impl Antigravity {
    /// What a step reads with `read_file`, unless it is a picture of this conversation: its settings
    /// allow those of all, and the confinement lets it read its sign-in.
    /// One that doesn't run yet may name it later; version 1.6.1 names it at once.
    fn other_file(&mut self, step: &Value) -> Option<String> {
        if step["step_type"] != "tool" || step["tool_name"] != "read_file" {
            return None;
        }
        let number = step["step_index"].as_u64();
        let Some(path) = step["tool_info"]["parameters"]["Path"].as_str() else {
            let state = step["state"].as_str();
            if state.is_some_and(has_failed) {
                // It never ran, or it would have been stopped then.
                number.map(|number| self.unnamed.remove(&number));
                return None;
            }
            let runs_yet = matches!(state, None | Some("ACTIVE" | "DONE"));
            return match number {
                Some(number) if !runs_yet => {
                    self.unnamed.insert(number);
                    None
                }
                _ => Some(DIDNT_SAY.into()),
            };
        };
        if let Some(number) = number {
            self.unnamed.remove(&number);
        }
        let conversation = self.conversation.as_ref();
        let picture = conversation.is_some_and(|c| self.places.is_picture_of(&c.id, path.as_ref()));
        (!picture).then(|| path.chars().take(200).collect())
    }

    /// The reply so far, when a step of its turn wrote more of it. What it said before it used a
    /// tool isn't the reply.
    fn written(&mut self, step: &Value) -> Option<Event> {
        if step["step_type"] == "tool" {
            self.text.clear();
        }
        let delta = step["text_delta"].as_str().filter(|d| !d.is_empty())?;
        self.text += delta;
        Some(Event::Text(self.text.clone()))
    }

    fn note_conversation(&mut self, message: &Value) {
        let Some(id) = message["conversation_id"]
            .as_str()
            .filter(|s| !s.is_empty())
        else {
            return;
        };
        if self.conversation.as_ref().is_none_or(|c| c.id != id) {
            self.conversation = Some(Arc::new(Conversation {
                id: id.to_owned(),
                places: self.places.clone(),
            }));
        }
    }
}

/// What one of its events means for the request.
fn read(message: &Value) -> Option<Event> {
    match message["event"].as_str()? {
        // Nor was the agent, whose tools are skyarch's.
        "init" if message["init"]["agent"] != AGENT => Some(Event::Done(Err(format!(
            "Antigravity started with another agent than skyarch's ({}), so it was stopped",
            message["init"]["agent"]
                .as_str()
                .unwrap_or("it didn't say which")
        )))),
        // Its settings weren't taken: it might do more than ask us.
        "init" if message["init"]["permission_mode"] != "request-review" => {
            Some(Event::Done(Err(format!(
                "Antigravity started with other permissions than skyarch gave it ({}), so it was \
                 stopped",
                message["init"]["permission_mode"]
                    .as_str()
                    .unwrap_or("it didn't say which")
            ))))
        }
        "result" => {
            let result = &message["result"];
            let outcome = if result["status"] == "SUCCESS" {
                Ok(result["response"].as_str().unwrap_or_default().to_owned())
            } else if result["finished_reason"] == "interrupted" {
                Err("Antigravity was interrupted".to_owned())
            } else {
                let error = &result["error"];
                let error = error.as_str().or(error["message"].as_str());
                Err(in_words(error.or(result["status"].as_str()).unwrap_or("")))
            };
            Some(Event::Done(outcome))
        }
        _ => None,
    }
}

/// An error of its own in words the user can act on, with its own after them.
fn in_words(error: &str) -> String {
    let error = &*without_addresses(error);
    let lower = error.to_lowercase();
    let says = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    let code = |code: &str| {
        lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word == code)
    };
    if code("401")
        || says(&[
            "authentication",
            "unauthenticated",
            "log in",
            "not logged in",
        ])
    {
        format!("{SIGNED_OUT} ({error})")
    } else if code("429") || says(&["resource_exhausted", "quota", "rate limit"]) {
        format!(
            "Google refused the request: your Antigravity limit is used up, there are too many \
             requests now, or Google doesn't accept these requests. The settings show what is \
             left of the limit and when it comes back. If it isn't used up, don't keep trying. \
             skyarch doesn't try again by itself ({error})"
        )
    } else if code("403") || says(&["permission_denied", "forbidden", "suspended"]) {
        format!(
            "Google refused your account: see in Antigravity itself whether it may still be used. \
             skyarch doesn't try again by itself ({error})"
        )
    } else if error.is_empty() {
        "Antigravity failed and gave no reason".to_owned()
    } else {
        format!("Antigravity: {error}")
    }
}

/// Runs one of its own commands, which ask no model.
fn ask(places: &Places, args: &[&str]) -> Result<Said, String> {
    let mut command = places.command(Purpose::Ask).map_err(|e| e.to_string())?;
    command.args(args);
    let harness = Agent::find(ID).ok_or("skyarch doesn't know Antigravity")?;
    run_in_group(command, harness)
}

/// Whether it says that it is signed in. What it prints has the user's address, so only whether it
/// succeeds is looked at; and it fails the same way when nobody is signed in and when it couldn't tell,
/// as without a network. So false is never taken for being signed out.
fn signed_in(places: &Places) -> Result<bool, String> {
    Ok(ask(places, &["login", "--status"])?.ok)
}

/// Signs it out of its one account, by its own command. Its processes end first, a request that runs
/// included.
pub fn sign_out(provider: &str) -> Result<(), String> {
    sign_out_of(&Places::user().map_err(|e| e.to_string())?, provider)
}

fn sign_out_of(places: &Places, provider: &str) -> Result<(), String> {
    if provider != ACCOUNT {
        return Err(format!(
            "Antigravity is only signed in to a Google account: sign out of `{ACCOUNT}`"
        ));
    }
    let harness = Agent::find(ID).ok_or("skyarch doesn't know Antigravity")?;
    let mut command = places.command(Purpose::Ask).map_err(|e| e.to_string())?;
    command.arg("logout");
    // Until it is done, or another process could renew the sign-in after it.
    let _signing_out = signing_out(harness)?;
    let said = sign_out_in_group(command, harness)?;
    if said.ok {
        Ok(())
    } else {
        Err(format!("Antigravity: {}", said.why()))
    }
}

/// What it offers, for the window and the picker.
pub fn probe(info: &mut Info) -> Result<(), String> {
    probe_at(&Places::user().map_err(|e| e.to_string())?, info)
}

fn probe_at(places: &Places, info: &mut Info) -> Result<(), String> {
    // First whether it starts at all: a failure further on would look like being signed out.
    let version = ask(places, &["--version"])?;
    if !version.ok {
        return Err(format!("it doesn't start confined: {}", version.why()));
    }
    info.version = version
        .output
        .split_whitespace()
        .find(|word| word.starts_with(|c: char| c.is_ascii_digit()))
        .map(str::to_owned);
    if !signed_in(places)? {
        info.note = Some(COULDNT_TELL.into());
        return Ok(());
    }
    info.signed_in = Some(true);
    info.accounts = vec![Account {
        id: ACCOUNT.into(),
        name: "Google account".into(),
    }];
    let listed = ask(places, &["models"])?;
    if !listed.ok {
        return Err(listed.why());
    }
    let (names, models) = models(&listed.output);
    *LISTED.lock().unwrap_or_else(|e| e.into_inner()) = names;
    info.models = models;
    Ok(())
}

/// The models in the answer to `agy models`, a name and its words a line: the names, and the
/// models with the efforts they come in.
fn models(answer: &str) -> (Vec<String>, Vec<ModelInfo>) {
    let mut names = Vec::new();
    let mut models: Vec<(ModelInfo, Vec<Effort>)> = Vec::new();
    for line in answer.lines() {
        let Some((name, words)) = line.split_once('\t') else {
            continue;
        };
        let (name, words) = (name.trim(), words.trim());
        if name.is_empty() || name.contains(char::is_whitespace) {
            continue;
        }
        names.push(name.to_owned());
        let (id, effort) = match family(name) {
            Some((model, effort)) => (model, Some(effort)),
            None => (name, None),
        };
        // `Gemini Helium (High)`.
        let plain = match words.rsplit_once(" (") {
            Some((plain, _)) if effort.is_some() => plain,
            _ => words,
        };
        let at = models.iter().position(|(m, _)| m.id == id);
        let at = at.unwrap_or_else(|| {
            let model = ModelInfo {
                id: id.to_owned(),
                name: if plain.is_empty() { id } else { plain }.to_owned(),
                ..ModelInfo::default()
            };
            models.push((model, Vec::new()));
            models.len() - 1
        });
        models[at].1.extend(effort);
    }
    let default = default_of(&names);
    let models = models
        .into_iter()
        .map(|(mut model, mut efforts)| {
            efforts.sort_by_key(|effort| Effort::ALL.iter().position(|e| e == effort));
            model.default = model.id == default;
            if efforts.contains(&AUTO) {
                model.description = "At automatic effort it answers with medium".into();
            }
            model.efforts = efforts.iter().map(|e| e.as_str().to_owned()).collect();
            model
        })
        .collect();
    (names, models)
}

/// Reads the usage limits, without a model turn.
pub fn read_limits() -> Result<Reading, String> {
    limits_at(&Places::user().map_err(|e| e.to_string())?)
}

fn limits_at(places: &Places) -> Result<Reading, String> {
    if !signed_in(places)? {
        // What was read before stays.
        return Err(COULDNT_TELL.into());
    }
    let said = ask(places, &["usage", "--json"])?;
    if !said.ok {
        return Err(format!(
            "Antigravity couldn't read its usage limits: {}",
            said.why()
        ));
    }
    serde_json::from_str(&said.output)
        .ok()
        .as_ref()
        .and_then(usage)
        .ok_or_else(|| "Antigravity told its usage limits in a way skyarch doesn't know".into())
}

/// Every limit in the answer to `agy usage --json`: groups of models, each with its windows.
fn usage(answer: &Value) -> Option<Reading> {
    let groups = answer["command"]["data"]["groups"].as_array()?;
    let mut limits: Vec<Limit> = Vec::new();
    for group in groups {
        // With one group it is of everything.
        let covers = group["name"]
            .as_str()
            .filter(|_| groups.len() > 1)
            .map(|name| Covers {
                kind: "model".into(),
                name: name.trim_end_matches(" Models").to_owned(),
            });
        for (n, bucket) in group["buckets"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let text = |field: &str| bucket[field].as_str().filter(|s| !s.is_empty());
            let window = text("window");
            let window_minutes = window.and_then(minutes);
            let label = match (window_minutes, text("name"), window) {
                (Some(minutes), _, _) => window_label(minutes),
                // `Weekly Limit Remaining`: what is shown is how much is used.
                (None, Some(name), _) => name
                    .trim_end_matches(" Remaining")
                    .trim_end_matches(" Limit")
                    .to_owned(),
                (None, None, Some(window)) => words(window),
                (None, None, None) => "Limit".to_owned(),
            };
            let left = bucket["remaining_fraction"].as_f64();
            // Rounded: what is left comes with 16 places.
            let used_percent = left.map(|left| ((1.0 - left) * 1000.0).round() / 10.0);
            let id = text("id").map_or_else(
                || format!("{}-{n}", group["name"].as_str().unwrap_or("limit")),
                str::to_owned,
            );
            let limit = Limit {
                label: label_for(label, covers.as_ref()),
                window_minutes,
                covers: covers.clone(),
                used_percent,
                resets_at: text("reset_time")
                    .and_then(|time| time.parse::<jiff::Timestamp>().ok())
                    .map(|time| time.as_second()),
                state: State::of(used_percent),
                id,
                ..Limit::default()
            };
            if !limits.iter().any(|l| l.id == limit.id) {
                limits.push(limit);
            }
        }
    }
    Some(Reading {
        billing: Billing::Subscription,
        plan: None,
        limits,
        full: true,
    })
}

/// A window's length by the name it has: `weekly`, `five-hour`, `5h`.
fn minutes(window: &str) -> Option<u64> {
    const HOUR: u64 = 60;
    const DAY: u64 = 24 * HOUR;
    let window = window.to_lowercase().replace(['_', ' '], "-");
    match window.as_str() {
        "hourly" => return Some(HOUR),
        "daily" => return Some(DAY),
        "weekly" => return Some(7 * DAY),
        "monthly" => return Some(30 * DAY),
        "five-hour" | "five-hourly" => return Some(5 * HOUR),
        _ => {}
    }
    let digits = window.find(|c: char| !c.is_ascii_digit())?;
    let number: u64 = window[..digits].parse().ok()?;
    let unit = match window[digits..]
        .trim_start_matches('-')
        .trim_end_matches('s')
    {
        "h" | "hour" => HOUR,
        "d" | "day" => DAY,
        "w" | "week" => 7 * DAY,
        _ => return None,
    };
    Some(number * unit)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::super::{ChatChoice, Line, Session};
    use super::*;

    #[test]
    fn what_a_turn_with_a_key_used_is_told() {
        let used = |usage: Value| match spent("gemini-4-carbon", &usage) {
            Some(Event::Spent { provider, used, .. }) => {
                assert_eq!(provider, "gemini");
                Some((used.input, used.cache_read, used.output, used.reasoning))
            }
            _ => None,
        };
        let usage = json!({ "input_tokens": 100, "output_tokens": 5, "thinking_tokens": 20,
            "cache_read_tokens": 40, "total_tokens": 125 });
        assert_eq!(used(usage), Some((60, 40, 25, 20)));
        assert_eq!(used(json!({})), None);
    }

    /// What it said when it wasn't signed in, on 2026-12-21 (agy 1.6.1).
    const UNSIGNED: &str = r#"{"event":"result","result":{"conversation_id":"","status":"ERROR","response":"","error":"authentication failed or timed out","num_turns":0,"finished_reason":"error"}}"#;
    /// And for a turn that was interrupted.
    const INTERRUPTED: &str = r#"{"event":"result","result":{"conversation_id":"c-1","status":"ERROR","response":"","error":"interrupted","num_turns":3,"finished_reason":"interrupted"}}"#;

    /// Stands in for `agy`: its commands, and a conversation that remembers a word in its state.
    const STAND_IN: &str = r#"#!/usr/bin/sh
state=$HOME/.gemini/antigravity-cli
case $1 in
--version) echo 1.6.1; exit ;;
login) [ -e "$state/signed-in" ] || exit 1
    echo "Signed in as someone@example.com (Google OAuth)."; exit ;;
logout) [ -e "$state/stuck" ] && { echo "couldn't sign out" >&2; exit 1; }
    rm "$state/signed-in"; exit ;;
models) printf 'gemini-helium-high\tGemini Helium (High)\n'
    printf 'gemini-helium-low\tGemini Helium (Low)\n'; exit ;;
usage) echo '{"command":{"data":{"groups":[]}}}'; exit ;;
esac
id=c-1
model=
while [ $# -gt 0 ]; do
    case $1 in
    --conversation) id=$2; went=on ;;
    --model) model=$2 ;;
    esac
    shift
done
result() {
    printf '%s\n' "{\"event\":\"result\",\"result\":{\"status\":\"$1\",\"response\":\"$2\",\"error\":\"$3\",\"finished_reason\":\"$4\"}}"
}
trap 'result ERROR "" interrupted interrupted; exit 1' INT
mode=request-review
[ -e "$state/loose" ] && mode=always-proceed
printf '%s\n' "{\"event\":\"init\",\"conversation_id\":\"$id\",\"init\":{\"agent\":\"skyarch\",\"model\":\"$model\",\"permission_mode\":\"$mode\"}}"
while read -r line; do
    case $line in
    *remember*) mkdir -p "$state/brain/$id"; echo potato > "$state/brain/$id/word"
        result SUCCESS OK ;;
    *which*) read -r word < "$state/brain/$id/word"; result SUCCESS "$word $model $went" ;;
    *wait*) echo busy >&2; sleep 4 > /dev/null 2>&1 < /dev/null & wait; result SUCCESS late ;;
    *renew*) while :; do echo > "$state/signed-in"; sleep 0.02; done > /dev/null 2>&1 < /dev/null &
        echo busy >&2; wait ;;
    *leave*) sleep 300 > /dev/null 2>&1 < /dev/null & echo $! > "$state/left"
        result SUCCESS OK ;;
    *quit*) echo gone >&2; exit 3 ;;
    *slowly*) exec > /dev/null; sleep 0.3; echo gone >&2; exit 4 ;;
    *"file "*) file=${line##*file }; file=${file%%[!0-9]*}
        held=no; [ -e "/proc/$$/fd/$file" ] && held=yes
        wrote=no; { echo x > "$HOME/../../outside"; } 2> /dev/null && wrote=yes
        result SUCCESS "held $held, wrote $wrote" ;;
    *limit*) result ERROR "" "429 RESOURCE_EXHAUSTED" error ;;
    esac
done
"#;

    fn places(program: &str) -> (tempfile::TempDir, Places) {
        let dir = tempfile::tempdir().unwrap();
        let programs = ["sh", "mkdir", "rm", "sleep"].map(|name| format!("/usr/bin/{name}"));
        let programs = programs.each_ref().map(String::as_str);
        let places = Places::of_stand_in(dir.path().join("antigravity"), &programs);
        install(&places, program);
        (dir, places)
    }

    fn install(places: &Places, program: &str) {
        let at = places.program();
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(&at, program).unwrap();
        fs::set_permissions(&at, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn start(dir: &Path, places: &Places, skyarch: &Path, resume: Resume) -> Session {
        let socket = dir.join("skyarch/mcp.sock");
        fs::create_dir_all(socket.parent().unwrap()).unwrap();
        if !socket.exists() {
            fs::write(&socket, "").unwrap();
        }
        let (command, driver) = session(
            places.clone(),
            skyarch,
            &socket,
            (Some("gemini-helium"), Some("low")),
            None,
            resume,
        )
        .unwrap();
        let choice = ChatChoice {
            agent: Agent::find(ID).unwrap(),
            model: Some("gemini-helium".into()),
            effort: Some("low".into()),
        };
        Session::spawn(&choice, command, Box::new(driver), None).unwrap()
    }

    /// Has the session carry out `request`: its answer, or why there is none.
    fn asked(session: &mut Session, request: &str) -> Result<String, String> {
        session
            .driver
            .begin(&mut session.input, &request.into())
            .unwrap();
        loop {
            let message = match session.lines.recv_timeout(Duration::from_secs(20)) {
                Ok(Line::Message(message)) => message,
                Ok(Line::Closed) | Err(_) => return Err(session.why_stopped()),
            };
            let events = session.driver.message(&mut session.input, message).unwrap();
            for event in events {
                if let Event::Done(outcome) = event {
                    return outcome;
                }
            }
        }
    }

    #[test]
    fn nothing_starts_it_but_the_one_place_that_says_whether_it_may_be() {
        const NAME: &str = "harness::antigravity::tests::nothing_starts_it_but_the_one_place_that_says_whether_it_may_be";
        if crate::harness::home_of_its_own(NAME).is_none() {
            return;
        }
        let places = Places::user().unwrap();
        let harness = skyarch_models::agents::Agent::find(ID).unwrap();
        let why = crate::harness::program(harness).unwrap_err();
        let refused = [
            places.command(Purpose::Ask).unwrap_err().to_string(),
            places.sign_in().unwrap_err().to_string(),
            super::read_limits().unwrap_err(),
            super::probe(&mut Info::default()).unwrap_err(),
            super::sign_out(ACCOUNT).unwrap_err(),
        ];
        assert_eq!(refused, [why.as_str(); 5]);
    }

    #[test]
    fn a_stopped_conversation_goes_on_in_a_new_process() {
        let (dir, places) = places(STAND_IN);
        let skyarch = Path::new("/usr/bin/true");
        let mut one = start(dir.path(), &places, skyarch, None);
        assert_eq!(one.driver.model(), None);
        assert_eq!(asked(&mut one, "remember potato").unwrap(), "OK");
        // As it is listed, for the progress window.
        assert_eq!(one.driver.model(), Some("gemini-helium"));
        assert_eq!(
            asked(&mut one, "which").unwrap(),
            "potato gemini-helium-low "
        );
        // Stopped in the middle of a turn: it ends at once, and nothing is forgotten.
        one.driver.begin(&mut one.input, &"wait".into()).unwrap();
        while one.stderr.lock().unwrap().is_empty() {
            thread::sleep(Duration::from_millis(5));
        }
        let stopped = Instant::now();
        assert!(one.interrupted());
        assert!(stopped.elapsed() < Duration::from_secs(3));
        assert!(one.status.is_some());
        let resume = one.ended.clone().unwrap();
        let mut two = start(dir.path(), &places, skyarch, resume);
        drop(one);
        assert_eq!(
            asked(&mut two, "which").unwrap(),
            "potato gemini-helium-low on"
        );
        // Its pictures go when the conversation is over.
        let folder = places.settings().with_file_name("brain").join("c-1");
        assert!(folder.exists());
        drop(two);
        assert!(!folder.exists());
    }

    #[test]
    fn it_starts_confined_and_with_nothing_of_the_daemons() {
        use std::os::fd::AsRawFd;
        let (dir, places) = places(STAND_IN);
        // As one that came over the bus: a new program would get it.
        let open = rustix::io::dup(std::io::stderr()).unwrap();
        let mut one = start(dir.path(), &places, Path::new("/usr/bin/true"), None);
        let said = asked(&mut one, &format!("file {}", open.as_raw_fd())).unwrap();
        // The daemon marks its files after the confinement is made, and takes nothing of it back.
        assert_eq!(said, "held no, wrote no");
        assert!(!dir.path().join("outside").exists());
    }

    #[test]
    fn what_it_started_ends_with_it() {
        let (dir, places) = places(STAND_IN);
        for how in ["closed", "interrupted", "by itself"] {
            let mut one = start(dir.path(), &places, Path::new("/usr/bin/true"), None);
            assert_eq!(asked(&mut one, "leave something").unwrap(), "OK");
            let left = fs::read_to_string(places.settings().with_file_name("left")).unwrap();
            let runs = || {
                let stat = fs::read_to_string(format!("/proc/{}/stat", left.trim()));
                // One that nobody has waited for yet is dead too, and so is one just being cleared away.
                stat.is_ok_and(|stat| !stat.contains(") Z ") && !stat.contains(") X "))
            };
            assert!(runs());
            match how {
                "interrupted" => {
                    one.driver.begin(&mut one.input, &"wait".into()).unwrap();
                    assert!(one.interrupted());
                }
                "by itself" => {
                    let why = asked(&mut one, "quit").unwrap_err();
                    assert!(why.contains("exit status: 3"), "{why}");
                }
                _ => drop(one),
            }
            let until = Instant::now() + Duration::from_secs(5);
            while runs() && Instant::now() < until {
                thread::sleep(Duration::from_millis(5));
            }
            assert!(!runs(), "{how}");
        }
    }

    #[test]
    fn one_that_ends_after_its_output_says_how_it_ended() {
        let (dir, places) = places(STAND_IN);
        let mut one = start(dir.path(), &places, Path::new("/usr/bin/true"), None);
        let why = asked(&mut one, "slowly").unwrap_err();
        assert_eq!(why, "Antigravity stopped (exit status: 4): gone");
    }

    #[test]
    fn a_failed_turn_says_why() {
        let (dir, places) = places(STAND_IN);
        let mut one = start(dir.path(), &places, Path::new("/usr/bin/true"), None);
        let e = asked(&mut one, "limit").unwrap_err();
        assert!(e.contains("doesn't try again") && e.contains("429"), "{e}");
        // It changed its settings: a turn of it isn't taken.
        fs::write(places.settings().with_file_name("loose"), "").unwrap();
        let mut two = start(dir.path(), &places, Path::new("/usr/bin/true"), None);
        let e = asked(&mut two, "remember").unwrap_err();
        assert!(e.contains("always-proceed"), "{e}");
    }

    #[test]
    fn it_says_what_it_offers_once_signed_in() {
        let (_dir, places) = places(STAND_IN);
        let mut info = Info::default();
        probe_at(&places, &mut info).unwrap();
        assert_eq!(info.version.as_deref(), Some("1.6.1"));
        // Signed out, or without a network: it doesn't say which, so no chat ends for it.
        assert_eq!((info.signed_in, info.models.len()), (None, 0));
        assert!(info.note.as_ref().unwrap().contains("couldn't tell"));
        assert!(limits_at(&places).unwrap_err().contains("couldn't tell"));
        fs::write(places.settings().with_file_name("signed-in"), "").unwrap();
        let mut info = Info::default();
        probe_at(&places, &mut info).unwrap();
        assert_eq!((info.signed_in, &info.note), (Some(true), &None));
        // The address it prints isn't kept.
        assert_eq!(info.account, None);
        assert_eq!(info.models[0].efforts, ["low", "high"]);
        assert_eq!(limits_at(&places).unwrap().billing, Billing::Subscription);
    }

    #[test]
    fn it_is_signed_out_by_its_own_command() {
        const NAME: &str = "harness::antigravity::tests::it_is_signed_out_by_its_own_command";
        // By itself, as its processes end.
        if crate::harness::home_of_its_own(NAME).is_none() {
            return;
        }
        let (_dir, places) = places(STAND_IN);
        let state = |name: &str| places.settings().with_file_name(name);
        let accounts = || {
            let mut info = Info::default();
            probe_at(&places, &mut info).unwrap();
            info.accounts.into_iter().map(|a| a.id).collect::<Vec<_>>()
        };
        assert!(accounts().is_empty());
        fs::write(state("signed-in"), "").unwrap();
        fs::write(state("stuck"), "").unwrap();
        assert_eq!(accounts(), [ACCOUNT]);
        assert!(sign_out_of(&places, "openai").is_err());
        let e = sign_out_of(&places, ACCOUNT).unwrap_err();
        assert_eq!(e, "Antigravity: couldn't sign out");
        assert_eq!(accounts(), [ACCOUNT]);
        fs::remove_file(state("stuck")).unwrap();
        sign_out_of(&places, ACCOUNT).unwrap();
        assert!(accounts().is_empty());
    }

    #[test]
    fn nothing_that_runs_brings_the_sign_in_back() {
        const NAME: &str = "harness::antigravity::tests::nothing_that_runs_brings_the_sign_in_back";
        if crate::harness::home_of_its_own(NAME).is_none() {
            return;
        }
        let (dir, places) = places(STAND_IN);
        let signed_in = places.settings().with_file_name("signed-in");
        let skyarch = Path::new("/usr/bin/true");
        // In the middle of a request, with a program in the background that renews the sign-in.
        let mut busy = start(dir.path(), &places, skyarch, None);
        busy.driver.begin(&mut busy.input, &"renew".into()).unwrap();
        while busy.stderr.lock().unwrap().is_empty() || !signed_in.exists() {
            thread::sleep(Duration::from_millis(5));
        }
        // A wrong name ends nothing.
        assert!(sign_out_of(&places, "openai").is_err());
        assert_eq!(busy.running.why_ended(), None);
        sign_out_of(&places, ACCOUNT).unwrap();
        thread::sleep(Duration::from_millis(200));
        assert!(!signed_in.exists());
        let why = busy.running.why_ended();
        assert_eq!(
            why.as_deref(),
            Some("it was ended to sign out of Antigravity")
        );
        // None starts while it goes on, and again afterwards.
        let harness = Agent::find(ID).unwrap();
        let signing_out = signing_out(harness).unwrap();
        let e = ask(&places, &["--version"]).err().unwrap();
        assert_eq!(e, "Antigravity is being signed out");
        drop(signing_out);
        assert!(ask(&places, &["--version"]).unwrap().ok);
    }

    #[test]
    fn one_that_doesnt_start_isnt_taken_for_signed_out() {
        let broken = "#!/usr/bin/sh\necho 'cannot open: Permission denied' >&2\nexit 1\n";
        let (_dir, places) = places(broken);
        let mut info = Info::default();
        let e = probe_at(&places, &mut info).unwrap_err();
        assert!(e.contains("Permission denied"), "{e}");
        assert_eq!(info.signed_in, None);
    }

    #[test]
    fn a_result_ends_the_request() {
        let read = |line: &str| match read(&serde_json::from_str(line).unwrap()) {
            Some(Event::Done(outcome)) => outcome,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            read(r#"{"event":"result","result":{"status":"SUCCESS","response":"POTATO\n"}}"#),
            Ok("POTATO\n".into())
        );
        assert!(read(UNSIGNED).unwrap_err().contains("aren't signed in"));
        assert_eq!(
            read(INTERRUPTED).unwrap_err(),
            "Antigravity was interrupted"
        );
        let e = read(r#"{"event":"result","result":{"status":"ERROR","error":"error 4290"}}"#);
        assert_eq!(e.unwrap_err(), "Antigravity: error 4290");
        assert!(super::read(&json!({ "event": "step_update" })).is_none());
        let init = |agent: &str, mode: &str| {
            json!({ "event": "init", "init": { "agent": agent, "permission_mode": mode,
                "tools": ["run_command", "manage_task"] } })
        };
        assert!(super::read(&init(AGENT, "request-review")).is_none());
        assert!(super::read(&init(AGENT, "always-proceed")).is_some());
        assert!(super::read(&init("default", "request-review")).is_some());
        // One that doesn't say how it asks is stopped too.
        let silent = json!({ "event": "init", "init": { "agent": AGENT } });
        assert!(super::read(&silent).is_some());
        assert!(super::read(&json!({ "event": "init", "init": {} })).is_some());
    }

    #[test]
    fn it_is_stopped_when_it_calls_another_tool() {
        // As version 1.6.1 tells them.
        let step = |name: &str| {
            json!({ "step_index": 3, "step_type": "tool", "state": "ACTIVE", "tool_name": name,
                "tool_info": { "name": name, "parameters": {} } })
        };
        for ours in ["mcp_skyarch_observe", "read_file"] {
            assert_eq!(other_tool(&step(ours)), None);
        }
        for other in [
            "manage_task",
            "run_command",
            "mcp_skyarch_org_run",
            "mcp_probe_observe",
        ] {
            assert_eq!(other_tool(&step(other)).as_deref(), Some(other));
        }
        let agent = json!({ "step_type": "agent_response", "subagent_info": { "name": "x" } });
        assert!(other_tool(&agent).is_some());
        let written = json!({ "step_type": "agent_response", "text_delta": "Done." });
        assert_eq!(other_tool(&written), None);
        assert!(other_tool(&json!({ "step_type": "tool" })).is_some());
    }

    #[test]
    fn it_reads_the_pictures_of_its_conversation_alone() {
        let (dir, places) = places(STAND_IN);
        let state = places.settings().parent().unwrap().to_owned();
        let own = state.join("brain/c-1/.system_generated/steps/2");
        fs::create_dir_all(&own).unwrap();
        fs::create_dir_all(state.join("brain/c-2")).unwrap();
        fs::write(own.join("media_0"), "").unwrap();
        std::os::unix::fs::symlink(&state, own.join("link")).unwrap();
        let mut one = start(dir.path(), &places, Path::new("/usr/bin/true"), None);
        let mut read = |parameters: Value| {
            let step = json!({ "event": "step_update", "conversation_id": "c-1", "step_update": {
                "step_type": "tool", "state": "ACTIVE", "tool_name": "read_file",
                "tool_info": { "name": "read_file", "parameters": parameters } } });
            let events = one.driver.message(&mut one.input, step).unwrap();
            match &events[..] {
                [] => None,
                [Event::Done(Err(why))] => Some(why.clone()),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(read(json!({ "Path": own.join("media_0") })), None);
        // One that isn't there yet, or not any more: it is told so itself.
        assert_eq!(read(json!({ "Path": own.join("media_1") })), None);
        for other in [
            state.join("settings.json"),
            state.join("brain/c-2/media_0"),
            own.join("../../../../../settings.json"),
            own.join("link/settings.json"),
            "/etc/hosts".into(),
            "media_0".into(),
        ] {
            let why = read(json!({ "Path": other })).unwrap();
            assert!(why.contains(other.to_str().unwrap()), "{why}");
        }
        assert!(read(json!({})).unwrap().contains("didn't say what"));
    }

    #[test]
    fn what_it_reads_may_be_named_before_it_runs() {
        let (dir, places) = places(STAND_IN);
        let picture = places
            .settings()
            .with_file_name("brain")
            .join("c-1/media_0");
        let mut one = start(dir.path(), &places, Path::new("/usr/bin/true"), None);
        // The updates of a call, and whether the turn goes on after them.
        let mut goes_on = |updates: &[(&str, Option<&Path>)]| {
            one.driver.begin(&mut one.input, &"look".into()).unwrap();
            let steps = updates.iter().map(|(state, path)| {
                let mut info = json!({ "name": "read_file" });
                if let Some(path) = path {
                    info["parameters"] = json!({ "Path": path });
                }
                json!({ "event": "step_update", "conversation_id": "c-1", "step_update": {
                    "step_index": 5, "step_type": "tool", "state": state,
                    "tool_name": "read_file", "tool_info": info } })
            });
            let result = json!({ "event": "result", "conversation_id": "c-1",
                "result": { "status": "SUCCESS", "response": "Done." } });
            let mut outcomes = steps.chain([result]).filter_map(|message| {
                let events = one.driver.message(&mut one.input, message).unwrap();
                events.into_iter().find_map(|event| match event {
                    Event::Done(outcome) => Some(outcome),
                    _ => None,
                })
            });
            outcomes.next().unwrap().is_ok()
        };
        let picture = Some(picture.as_path());
        let other = Some(Path::new("/etc/hosts"));
        assert!(goes_on(&[
            ("PENDING", None),
            ("ACTIVE", picture),
            ("DONE", picture)
        ]));
        assert!(!goes_on(&[("PENDING", None), ("ACTIVE", other)]));
        // One that failed before it ran read nothing.
        for failed in ["ERROR", "FAILED", "CANCELLED"] {
            assert!(goes_on(&[("PENDING", None), (failed, None)]), "{failed}");
            assert!(!goes_on(&[("ACTIVE", None), (failed, None)]), "{failed}");
            assert!(!goes_on(&[("PENDING", None), (failed, other)]), "{failed}");
        }
        for never in [
            &[("PENDING", None)][..],
            &[("PENDING", None), ("ACTIVE", None)],
            &[("ACTIVE", None)],
            &[("DONE", None)],
        ] {
            assert!(!goes_on(never), "{never:?}");
        }
        // Nothing of that is left for the next turn.
        assert!(goes_on(&[]));
    }

    #[test]
    fn a_reply_shows_while_it_is_written() {
        let mut agy = Antigravity {
            by_key: None,
            turn: false,
            places: Places::of_stand_in("/nonexistent".into(), &[]),
            conversation: None,
            runs_on: None,
            text: String::new(),
            unnamed: BTreeSet::new(),
        };
        let mut said = |step: Value| match agy.written(&step) {
            Some(Event::Text(text)) => text,
            None => String::new(),
            other => panic!("{other:?}"),
        };
        assert_eq!(said(json!({ "text_delta": "I'll look." })), "I'll look.");
        assert_eq!(said(json!({ "step_type": "tool", "state": "DONE" })), "");
        assert_eq!(said(json!({ "text_delta": "Two " })), "Two ");
        assert_eq!(said(json!({ "text_delta": "windows." })), "Two windows.");
    }

    #[test]
    fn the_effort_chooses_the_variant() {
        let answer = "gemini-helium-high\tGemini Helium (High)\n\
                      gemini-helium-xhigh\tGemini Helium (XHigh)\n\
                      gemini-helium-medium\tGemini Helium (Medium)\n\
                      gemini-helium-low\tGemini Helium (Low)\n\
                      gemini-4-hydrogen-high\tGemini Hydrogen (High)\n\
                      gemini-4-hydrogen-medium\tGemini Hydrogen (Medium)\n\
                      nano\tGemini Nano (Preview)\n\
                      not a model\n";
        let (listed, models) = models(answer);
        assert_eq!(listed.len(), 7);
        let shown: Vec<_> = models
            .iter()
            .map(|m| (m.id.as_str(), m.name.as_str(), m.efforts.len(), m.default))
            .collect();
        assert_eq!(
            shown,
            [
                ("gemini-helium", "Gemini Helium", 4, false),
                ("gemini-4-hydrogen", "Gemini Hydrogen", 2, true),
                ("nano", "Gemini Nano (Preview)", 0, false),
            ]
        );
        assert_eq!(models[0].efforts, ["low", "medium", "high", "xhigh"]);
        let name = |model, effort| variant(&listed, model, effort);
        assert_eq!(name(None, None), "gemini-4-hydrogen-medium");
        assert_eq!(name(None, Some("high")), "gemini-4-hydrogen-high");
        assert_eq!(
            name(Some("gemini-helium"), Some("xhigh")),
            "gemini-helium-xhigh"
        );
        assert_eq!(name(Some("gemini-helium-low"), None), "gemini-helium-low");
        assert_eq!(name(Some("nano"), Some("low")), "nano");
        // Not asked yet, or without the one meant.
        assert_eq!(variant(&[], None, None), "gemini-4-hydrogen-medium");
        assert_eq!(variant(&["a-low".into()], None, None), "a-medium");
    }

    #[test]
    fn its_weekly_limit_is_read() {
        // What it answered on 2026-12-21, shortened.
        let answer = |buckets: Value| {
            json!({ "status": "SUCCESS", "command": { "name": "usage", "data": { "groups": [
                { "name": "Gemini Models", "buckets": buckets }] } } })
        };
        let weekly = json!({ "id": "gemini-weekly", "name": "Weekly Limit Remaining",
            "window": "weekly", "remaining_fraction": 0.9566991925239563,
            "reset_time": "2026-12-28T16:01:08Z" });
        let reading = usage(&answer(json!([weekly]))).unwrap();
        assert!(reading.full && reading.billing == Billing::Subscription);
        let limit = &reading.limits[0];
        assert_eq!(
            (limit.id.as_str(), limit.label.as_str()),
            ("gemini-weekly", "Weekly")
        );
        assert_eq!(limit.used_percent, Some(4.3));
        assert_eq!(limit.window_minutes, Some(7 * 24 * 60));
        assert_eq!(limit.resets_at, Some(1_798_473_668));
        // Others, and ones of a kind not known here.
        let mut more = answer(json!([
            { "id": "five", "window": "5h", "remaining_fraction": 0 },
            { "name": "Moon Limit Remaining", "window": "lunar" },
        ]));
        let groups = more["command"]["data"]["groups"].as_array_mut().unwrap();
        groups.push(json!({ "name": "Claude Models", "buckets": [weekly] }));
        let limits = usage(&more).unwrap().limits;
        let labels: Vec<_> = limits.iter().map(|l| l.label.as_str()).collect();
        assert_eq!(
            labels,
            ["5 hours (Gemini)", "Moon (Gemini)", "Weekly (Claude)"]
        );
        assert_eq!(limits[0].state, State::Reached);
        assert_eq!(
            (limits[1].used_percent, limits[1].state),
            (None, State::Unknown)
        );
        assert!(usage(&json!({ "status": "ERROR" })).is_none());
        assert!(usage(&answer(json!([]))).unwrap().limits.is_empty());
    }

    /// The trial's stand-in with the real `skyarch mcp` and the daemon's MCP server: a tool call
    /// goes through all of it, from inside the confinement.
    #[test]
    #[ignore = "needs AGY_STAND_IN (a stand-in for agy) and SKYARCH (the built `skyarch`)"]
    fn a_tool_call_comes_through() {
        let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} isn't set"));
        let dir = tempfile::tempdir().unwrap();
        let programs = ["/usr/bin/env", "/usr/bin/python3"];
        let places = Places::of_stand_in(dir.path().join("antigravity"), &programs);
        install(&places, &fs::read_to_string(var("AGY_STAND_IN")).unwrap());
        fs::create_dir_all(dir.path().join("skyarch")).unwrap();
        let listener =
            std::os::unix::net::UnixListener::bind(dir.path().join("skyarch/mcp.sock")).unwrap();
        let (developer, _) = mpsc::channel();
        thread::spawn(move || mcp::serve_socket(listener, developer));
        let skyarch = var("SKYARCH");
        let mut one = start(dir.path(), &places, Path::new(&skyarch), None);
        let (calls, tools) = mpsc::channel::<mcp::ToolJob>();
        let _route = mcp::route(one.child.id(), calls);
        let served = thread::spawn(move || {
            let job = tools.recv_timeout(Duration::from_secs(20)).unwrap();
            job.reply.send(Ok(json!({ "monitor": "RED-1" }))).unwrap();
            job.actor
        });
        let answer = asked(&mut one, "Call your tool named observe.").unwrap();
        assert!(answer.contains("Screenshot of monitor RED-1"), "{answer}");
        // The daemon knows whose call it was.
        assert_eq!(served.join().unwrap(), ID);
    }
}
