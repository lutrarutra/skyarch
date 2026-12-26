//! Pi, headless: its RPC mode, lines of JSON on its standard input and output. Each request is a
//! `prompt` command; the turn ends with an `agent_settled` event, and the reply is its last
//! `assistant` message. Where it lies and how it is started: `skyarch_models::pi`.
//!
//! **Tools.** It is started with skyarch's tools alone. What it offers its model comes in a `system`
//! message before the first request goes out, so before the model may use anything: with any other
//! tool among them, or none, it is stopped ([`Pi::check_tools`]).
//!
//! **Signing in.** A person signs in to providers, each with an account or an API key. The provider of
//! the model asked is looked up (`pi auth check`, which prints no key) before the first request:
//! for whether it is paid by use, and since Anthropic allows only an API key there. The sign-ins are
//! in one file for all providers, `~/.local/share/skyarch/pi/agent/auth.json`. It is written when one
//! is made, renewed or ended, so its time tells the last of these, not whose it was. How long one
//! lasts isn't known: each provider sets it, and Pi renews it by itself.
//!
//! **Long results.** It cuts a tool's text over 20 KB and writes the whole to a file. skyarch gives
//! it no longer ones (`mcp::MOST_FOR_PI`), and its temporary folder is in memory and goes with it.
//!
//! **Spend.** Each `assistant` message has its tokens and what they cost by Pi's own list of prices,
//! or by the provider's word. It counts unless the provider is signed in to with a plan.

use std::collections::{BTreeSet, VecDeque};
use std::io;
use std::path::Path;
use std::process::{ChildStdin, Command};

use serde_json::{Value, json};
use skyarch_model::Use;
use skyarch_models::agents::Agent;
use skyarch_models::own::Passing;
use skyarch_models::pi::{self, ID, KEY_ONLY, PROGRAM, Places, TOOLS};
use skyarch_models::shared::{self, Speaks};

use super::Limits;
use super::probe::{Account, Info, SIGN_OUT_LIMIT, Talk, run, run_within};
use super::providers::{self, Offer, Offered, SignedInTo};
use super::{Driver, Event, TOOL_TIMEOUT, instructions, send};
use crate::attachments::Given;
use crate::gateway::{self, TOKEN, Way};
use crate::limits::Reading;
use skyarch_model::File;

/// How a provider is signed in to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SignedIn {
    Account,
    Key,
}

#[derive(Debug)]
pub struct Pi {
    /// Whether it asks with a key of the person's, through skyarch's gateway.
    by_key: bool,
    places: Places,
    /// Its folder in memory, deleted with this.
    passing: Passing,
    /// The model and effort to set before the first request.
    model: Option<(String, String)>,
    effort: Option<String>,
    /// The request that waits for its answer to what was set. None once it was sent.
    waiting: Option<Given>,
    /// Whether the model sees pictures, as Pi has it: it leaves them out for one that doesn't.
    sees: Option<bool>,
    /// The request has pictures for a model that doesn't.
    blind: bool,
    /// What is still to be set and asked before that.
    setting_up: VecDeque<Value>,
    /// Whether it was set up: the first request was sent.
    ready: bool,
    /// The tools its model has.
    tools: BTreeSet<String>,
    /// The provider and model asked, and whether that is paid by use.
    asked: (String, String),
    /// The same as skyarch lists it: `provider/model`.
    runs_on: Option<String>,
    paid: bool,
    /// Whether a turn runs.
    turn: bool,
    /// Whether the turn took what it was handed last, once told.
    took: Option<bool>,
    /// The reply that is being written.
    text: String,
    /// What the turn came to, until it has settled.
    outcome: Option<Result<String, String>>,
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
) -> Result<(Command, Pi), String> {
    let places = Places::user().map_err(|e| e.to_string())?;
    let passing = Passing::new(ID).map_err(|e| e.to_string())?;
    session(places, passing, skyarch, model, effort, way)
}

fn session(
    places: Places,
    passing: Passing,
    skyarch: &Path,
    model: Option<&str>,
    effort: Option<&str>,
    way: Option<&Way>,
) -> Result<(Command, Pi), String> {
    let shared = way.map(|way| format!("{}/{}", shared_provider(way.speaks), way.model));
    let model = match shared.as_deref().or(model) {
        None => None,
        Some(name) => {
            let (provider, id) = name
                .split_once('/')
                .ok_or_else(|| format!("Pi has no model {name:?}: it is named provider/model"))?;
            Some((provider.to_owned(), id.to_owned()))
        }
    };
    let mut command = skyarch_models::own::runtime()
        .and_then(|runtime| {
            let models = shared_models(way)?;
            places.configure(skyarch, &runtime, TOOL_TIMEOUT.as_secs(), &models)
        })
        .and_then(|()| {
            places.converse(&passing, Some((&instructions(false), &crate::mcp::names())))
        })
        .map_err(|e| format!("could not set up Pi: {e}"))?;
    if let Some(way) = way {
        command.env(TOKEN, &way.token);
    }
    let driver = Pi {
        by_key: way.is_some(),
        places,
        passing,
        model,
        effort: effort.map(str::to_owned),
        waiting: None,
        sees: None,
        blind: false,
        setting_up: VecDeque::new(),
        ready: false,
        tools: BTreeSet::new(),
        asked: Default::default(),
        runs_on: None,
        paid: false,
        turn: false,
        took: None,
        text: String::new(),
        outcome: None,
    };
    Ok((command, driver))
}

/// What the way to the person's own models is called among its providers: one for each way of asking.
fn shared_provider(speaks: Speaks) -> &'static str {
    match speaks {
        Speaks::Messages => "skyarch-messages",
        Speaks::Responses => "skyarch-responses",
        Speaks::Chat => "skyarch-chat",
        Speaks::Gemini => "skyarch-gemini",
    }
}

/// The longest answer it asks for by itself (its `models-configuration.md`).
const LONGEST: u64 = 16_384;

/// Its `models.json` (<https://github.com/earendil-works/pi/blob/v1.11.0/packages/coding-agent/docs/models.md>):
/// all of the person's models, whichever this conversation asks, since those that run side by side read the
/// same file. The token is in the environment of each.
fn shared_models(way: Option<&Way>) -> skyarch_models::Result<Value> {
    let Some(port) = way.map(|way| way.port).or_else(gateway::port) else {
        return Ok(json!({}));
    };
    let mut offers = match skyarch_models::Paths::user() {
        Ok(paths) => shared::offers(&paths, this())?,
        Err(_) => Vec::new(),
    };
    offers.retain(|offer| offer.fits.is_ok());
    Ok(models_file(port, &offers))
}

fn models_file(port: u16, offers: &[shared::Offer]) -> Value {
    let mut providers = serde_json::Map::new();
    for offer in offers {
        let Ok(speaks) = offer.fits else { continue };
        let (api, path) = match speaks {
            Speaks::Messages => ("anthropic-messages", ""),
            Speaks::Responses => ("openai-responses", "/v1"),
            Speaks::Chat => ("openai-completions", "/v1"),
            Speaks::Gemini => ("google-generative-ai", "/v1beta"),
        };
        let provider = providers.entry(shared_provider(speaks)).or_insert_with(|| {
            json!({
                "name": "Your models",
                "baseUrl": format!("{}{path}", gateway::address(port)),
                "api": api,
                "apiKey": format!("${TOKEN}"),
                "models": [],
            })
        });
        let sees = offer.entry.vision != Some(false);
        let mut model = json!({
            "id": offer.entry.model,
            "input": if sees { json!(["text", "image"]) } else { json!(["text"]) },
        });
        // Of what isn't told, Pi has its own idea.
        let limits = Limits::of(&offer.entry.about, LONGEST);
        if let Some(window) = limits.window {
            model["contextWindow"] = json!(window);
        }
        if let Some(longest) = limits.longest {
            model["maxTokens"] = json!(longest);
        }
        if let Some(models) = provider["models"].as_array_mut()
            && models.iter().all(|other| other["id"] != model["id"])
        {
            models.push(model);
        }
    }
    json!({ "providers": providers })
}

/// The commands that choose a model and effort, and ask which it is then.
fn choosing(model: Option<&(String, String)>, effort: Option<&str>) -> Vec<Value> {
    let mut commands = Vec::new();
    if let Some((provider, id)) = model {
        // By its exact name: the command line would take one that is like it.
        commands.push(json!({
            "id": "skyarch-model", "type": "set_model", "provider": provider, "modelId": id,
        }));
    }
    if let Some(effort) = effort {
        commands.push(json!({
            "id": "skyarch-effort", "type": "set_thinking_level", "level": effort,
        }));
    }
    commands.push(json!({ "id": "skyarch-state", "type": "get_state" }));
    commands
}

impl Driver for Pi {
    fn begin(&mut self, input: &mut ChildStdin, prompt: &Given) -> io::Result<()> {
        self.outcome = None;
        self.text.clear();
        if self.ready {
            return self.prompt(input, prompt);
        }
        self.waiting = Some(prompt.clone());
        self.setting_up = choosing(self.model.as_ref(), self.effort.as_deref()).into();
        self.set_up(input)
    }

    fn go_on(&mut self, _input: &mut ChildStdin) -> io::Result<Vec<Event>> {
        Ok(match std::mem::take(&mut self.blind) {
            true => vec![Event::Done(Err(crate::attachments::BLIND.into()))],
            false => Vec::new(),
        })
    }

    fn message(&mut self, input: &mut ChildStdin, message: Value) -> io::Result<Vec<Event>> {
        let done = |why: String| Ok(vec![Event::Done(Err(why))]);
        match message["type"].as_str().unwrap_or_default() {
            "response" if message["command"] == "steer" => {
                self.took = Some(message["success"] == true);
                Ok(Vec::new())
            }
            "response" if message["success"] == false => {
                let why = message["error"].as_str().unwrap_or("it gave no reason");
                match message["command"].as_str() {
                    // It may have been signed out of since it was chosen.
                    Some("set_model") if self.waiting.take().is_some() => {
                        done(format!("Pi can't use this model now: {why}"))
                    }
                    Some("prompt") => {
                        self.turn = false;
                        done(in_words(&self.asked.0, why))
                    }
                    // Then it thinks as it does by itself.
                    Some("set_thinking_level") => self.set_up(input).map(|()| Vec::new()),
                    _ => Ok(Vec::new()),
                }
            }
            "response"
                if matches!(
                    message["command"].as_str(),
                    Some("set_model" | "set_thinking_level")
                ) =>
            {
                self.set_up(input).map(|()| Vec::new())
            }
            "response" if message["id"] == "skyarch-state" => {
                let Some(prompt) = self.waiting.take() else {
                    return Ok(Vec::new());
                };
                match self.settle(&message["data"]["model"]) {
                    Ok(()) => {
                        self.ready = true;
                        self.prompt(input, &prompt)?;
                        Ok(Vec::new())
                    }
                    Err(why) => done(why),
                }
            }
            "message_start" => {
                let message = &message["message"];
                match message["role"].as_str() {
                    Some("system") => self.note_tools(message),
                    Some("assistant") => self.text.clear(),
                    _ => return Ok(Vec::new()),
                }
                self.check_tools(message["role"] == "assistant")
                    .map_or_else(done, |()| Ok(Vec::new()))
            }
            "message_update" => {
                let event = &message["assistantMessageEvent"];
                let delta = event["delta"].as_str().filter(|d| !d.is_empty());
                match delta.filter(|_| event["type"] == "text_delta") {
                    Some(delta) => {
                        self.text += delta;
                        Ok(vec![Event::Text(self.text.clone())])
                    }
                    None => Ok(Vec::new()),
                }
            }
            "message_end" if message["message"]["role"] == "assistant" => {
                let message = &message["message"];
                self.outcome = Some(self.outcome_of(message));
                Ok(self.spent(message))
            }
            // What it asked by itself: a conversation it shortened, or, though it is told not to, a
            // request repeated to keep the provider's cache.
            "compaction_end" => {
                let used = self.used(None, &message["result"]["usage"]);
                // One that failed or was cut off is billed all the same, and it doesn't say how much.
                let spent = used.or_else(|| self.paid.then(|| self.unknown()));
                Ok(spent.into_iter().collect())
            }
            "entry_appended" if message["entry"]["type"] == "usage" => {
                let entry = &message["entry"];
                let spent = self.used(entry["model"].as_str(), &entry["usage"]);
                Ok(spent.into_iter().collect())
            }
            // It goes on by itself after some errors; this comes when it doesn't.
            "agent_settled" => {
                self.turn = false;
                let outcome = self.outcome.take();
                Ok(vec![Event::Done(outcome.unwrap_or_else(|| {
                    Err("Pi ended the turn without a reply".into())
                }))])
            }
            _ => Ok(Vec::new()),
        }
    }

    fn steer(&mut self, input: &mut ChildStdin, message: &Given) -> io::Result<bool> {
        // Then it is told so as a request of its own.
        if !self.turn || self.cannot_see(message) {
            return Ok(false);
        }
        self.took = None;
        send(input, &asking("steer", message))?;
        Ok(true)
    }

    fn steered(&mut self) -> Option<bool> {
        self.took
    }

    fn interrupt(&mut self, input: &mut ChildStdin, _process: u32) -> io::Result<bool> {
        // Still being set up: the request wasn't sent, and now isn't.
        if self.waiting.take().is_some() {
            return Ok(false);
        }
        // What it hasn't read yet would be the next turn's.
        send(input, &json!({ "type": "clear_queue" }))?;
        send(input, &json!({ "type": "abort" }))?;
        Ok(true)
    }

    fn model(&self) -> Option<&str> {
        self.runs_on.as_deref()
    }

    fn has_sign_in(&self) -> bool {
        true
    }

    fn stopped(&mut self) -> Vec<Event> {
        if !std::mem::take(&mut self.turn) || !self.paid {
            return Vec::new();
        }
        vec![self.unknown()]
    }
}

impl Pi {
    /// Sends the next command that sets it up, once the one before was answered: it works on all that it was sent
    /// side by side, and would say which model it asks before it has changed to the chosen one.
    fn set_up(&mut self, input: &mut ChildStdin) -> io::Result<()> {
        match self.setting_up.pop_front() {
            Some(command) => send(input, &command),
            None => Ok(()),
        }
    }

    fn prompt(&mut self, input: &mut ChildStdin, prompt: &Given) -> io::Result<()> {
        self.blind = self.cannot_see(prompt);
        if self.blind {
            return Ok(());
        }
        self.turn = true;
        send(input, &asking("prompt", prompt))
    }

    fn cannot_see(&self, message: &Given) -> bool {
        self.sees == Some(false) && !message.files.is_empty()
    }

    /// Takes in the model it asks from now on: whether that is allowed, and how it is paid.
    fn settle(&mut self, model: &Value) -> Result<(), String> {
        let (Some(provider), Some(id)) = (model["provider"].as_str(), model["id"].as_str()) else {
            return Err(providers::signed_out(PROGRAM.name));
        };
        let signed_in = match self.by_key {
            true => Some(SignedIn::Key),
            false => signed_in(&self.places, &self.passing, provider)?,
        };
        if provider == KEY_ONLY && signed_in != Some(SignedIn::Key) {
            return Err(providers::no_plan(PROGRAM.name));
        }
        self.asked = (provider.to_owned(), id.to_owned());
        self.runs_on = Some(format!("{provider}/{id}"));
        self.sees = sees(model);
        self.paid = !pi::is_plan(provider, signed_in == Some(SignedIn::Account));
        Ok(())
    }

    /// Follows which tools its model has: a `system` message says what came and went.
    fn note_tools(&mut self, message: &Value) {
        let names = |field: &str| -> Vec<String> {
            let tools = message[field].as_array().into_iter().flatten();
            // A name, or the tool with its name; anything else is a tool we don't know.
            tools
                .map(|tool| {
                    tool["name"]
                        .as_str()
                        .or(tool.as_str())
                        .unwrap_or("?")
                        .into()
                })
                .collect()
        };
        for gone in names("toolsRemoved") {
            self.tools.remove(&gone);
        }
        self.tools.extend(names("toolsAdded"));
    }

    /// Whether its model has skyarch's tools and no others; it must have them once it answers.
    fn check_tools(&self, answers: bool) -> Result<(), String> {
        // By their whole names: another server's could begin like them.
        let own = crate::mcp::names();
        let skyarchs = |name: &str| {
            let name = name.strip_prefix(TOOLS);
            name.is_some_and(|name| own.iter().any(|own| own == name))
        };
        let others: Vec<&str> = self
            .tools
            .iter()
            .map(String::as_str)
            .filter(|name| !skyarchs(name))
            .collect();
        if !others.is_empty() {
            return Err(format!(
                "Pi gave its model other tools than skyarch's ({}), so it was stopped",
                others.join(", ")
            ));
        }
        if answers && self.tools.is_empty() {
            return Err("skyarch's tools didn't reach Pi, so it was stopped".into());
        }
        Ok(())
    }

    /// What an `assistant` message means for the turn, if it is its last.
    fn outcome_of(&self, message: &Value) -> Result<String, String> {
        match message["stopReason"].as_str() {
            Some("error") => Err(in_words(
                &self.asked.0,
                message["errorMessage"].as_str().unwrap_or_default(),
            )),
            Some("aborted") => Err("Pi was interrupted".into()),
            _ => Ok(message["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|part| part["type"] == "text")
                .filter_map(|part| part["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")),
        }
    }

    /// What the request of an `assistant` message used, if it is paid by use.
    fn spent(&self, message: &Value) -> Vec<Event> {
        let used = self.used(message["model"].as_str(), &message["usage"]);
        let begun = message["content"].as_array().is_some_and(|c| !c.is_empty());
        let cut_off = match message["stopReason"].as_str() {
            Some("aborted") => true,
            // One that was refused at once has nothing in it, and isn't billed.
            Some("error") => begun,
            _ => false,
        };
        // One that was cut off is billed, and what it says of that is what it had heard until then.
        let rest = (self.paid && cut_off).then(|| self.unknown());
        used.into_iter().chain(rest).collect()
    }

    /// A request to `model` with this `usage`, if it is paid by use and used anything.
    fn used(&self, model: Option<&str>, usage: &Value) -> Option<Event> {
        if !self.paid {
            return None;
        }
        let count = |field: &str| usage[field].as_u64().unwrap_or(0);
        let used = Use {
            model: model.unwrap_or(&self.asked.1).to_owned(),
            input: count("input"),
            cache_read: count("cacheRead"),
            cache_write: count("cacheWrite"),
            output: count("output"),
            reasoning: count("reasoning"),
            ..Use::default()
        };
        if used.is_empty() {
            return None;
        }
        let billed = usage["cost"]["totalFromProvider"] == true;
        // It has no price for some models, and says they cost nothing.
        let cost = usage["cost"]["total"]
            .as_f64()
            .filter(|&c| billed || c > 0.0);
        Some(Event::Spent {
            provider: self.asked.0.clone(),
            used: Use { cost, ..used },
            estimated: !billed,
        })
    }

    /// A paid request that nobody tells the use of.
    fn unknown(&self) -> Event {
        Event::Spent {
            provider: self.asked.0.clone(),
            used: Use {
                model: self.asked.1.clone(),
                ..Use::default()
            },
            estimated: true,
        }
    }
}

/// An error of a provider's or its own in words the user can act on.
fn in_words(provider: &str, error: &str) -> String {
    providers::in_words(PROGRAM.name, &pi::provider_name(provider), error)
}

/// How `provider` is signed in to; None when it isn't, or it isn't known how. Its answer has no key
/// in it, and it isn't asked for one.
fn signed_in(
    places: &Places,
    passing: &Passing,
    provider: &str,
) -> Result<Option<SignedIn>, String> {
    let mut command = places.command(passing).map_err(|e| e.to_string())?;
    command
        .args(["auth", "check", "--provider", provider])
        .args(["--json", "--no-refresh"]);
    // It fails when it isn't signed in, and says so.
    let said = run(command, this())?;
    let answer: Value = serde_json::from_str(&said.output)
        .map_err(|_| format!("Pi didn't say how it is signed in: {}", said.why()))?;
    Ok(match answer["authType"].as_str() {
        Some("oauth") => Some(SignedIn::Account),
        Some("api_key") => Some(SignedIn::Key),
        _ => None,
    })
}

/// What it offers, asked of it.
fn offer(places: &Places) -> Result<Offer, String> {
    let passing = Passing::new(ID).map_err(|e| e.to_string())?;
    let command = places.converse(&passing, None);
    let mut talk = Talk::start(this(), command.map_err(|e| e.to_string())?)?;
    talk.send(&json!({ "id": "models", "type": "get_available_models" }))?;
    talk.send(&json!({ "id": "state", "type": "get_state" }))?;
    let answer = talk.wait(|m| m["type"] == "response" && m["id"] == "models")?;
    let state = talk.wait(|m| m["type"] == "response" && m["id"] == "state")?;
    read_offer(&answer["data"]["models"], &state["data"]["model"], |id| {
        signed_in(places, &passing, id)
    })
}

/// What it offers, by its list of models, its own choice, and how each provider is signed in to.
/// A message as the command `kind`, with its pictures.
fn asking(kind: &str, message: &Given) -> Value {
    let mut asking = json!({ "type": kind, "message": message.text });
    if !message.files.is_empty() {
        let picture =
            |file: &File| json!({ "type": "image", "data": file.data(), "mimeType": file.mime });
        asking["images"] = message.files.iter().map(picture).collect();
    }
    asking
}

/// Whether a model of its list sees pictures.
fn sees(model: &Value) -> Option<bool> {
    let input = model["input"].as_array()?;
    Some(input.iter().any(|kind| kind == "image"))
}

fn read_offer(
    models: &Value,
    default: &Value,
    signed_in: impl Fn(&str) -> Result<Option<SignedIn>, String>,
) -> Result<Offer, String> {
    let named = |model: &Value| {
        let name = |field: &str| model[field].as_str().map(str::to_owned);
        Some((name("provider")?, name("id")?))
    };
    let mut offer = Offer {
        default: named(default),
        ..Offer::default()
    };
    for model in models.as_array().into_iter().flatten() {
        let Some((provider, id)) = named(model) else {
            continue;
        };
        if !offer.providers.iter().any(|p| p.id == provider) {
            let how = signed_in(&provider)?;
            offer.providers.push(SignedInTo {
                name: pi::provider_name(&provider),
                plan: pi::is_plan(&provider, how == Some(SignedIn::Account)),
                allowed: provider != KEY_ONLY || how == Some(SignedIn::Key),
                id: provider.clone(),
            });
        }
        offer.models.push(Offered {
            name: model["name"].as_str().unwrap_or(&id).to_owned(),
            efforts: efforts(model),
            pictures: sees(model),
            provider,
            id,
        });
    }
    let accounts = offer.providers.iter();
    offer.accounts = accounts
        .map(|p| Account {
            id: p.id.clone(),
            name: p.name.clone(),
        })
        .collect();
    Ok(offer)
}

/// What it offers, for the window and the picker.
pub fn probe(info: &mut Info) -> Result<(), String> {
    let places = Places::user().map_err(|e| e.to_string())?;
    let passing = Passing::new(ID).map_err(|e| e.to_string())?;
    let mut version = places.command(&passing).map_err(|e| e.to_string())?;
    version.arg("--version");
    let version = run(version, this())?;
    if !version.ok {
        return Err(format!("it doesn't start: {}", version.why()));
    }
    info.version = PROGRAM.said_version(&version.output);
    offer(&places)?.tell(info);
    Ok(())
}

/// Signs Pi out of `provider`, by its own command.
pub fn sign_out(provider: &str) -> Result<(), String> {
    let places = Places::user().map_err(|e| e.to_string())?;
    let passing = Passing::new(ID).map_err(|e| e.to_string())?;
    sign_out_of(&places, &passing, provider)
}

fn sign_out_of(places: &Places, passing: &Passing, provider: &str) -> Result<(), String> {
    let command = places.sign_out(passing, provider);
    let command = command.map_err(|e| e.to_string())?;
    let said = run_within(command, PROGRAM.name, SIGN_OUT_LIMIT)?;
    if said.ok {
        Ok(())
    } else {
        Err(format!("Pi: {}", said.why()))
    }
}

/// The efforts a model takes, as Pi itself tells them from its description.
fn efforts(model: &Value) -> Vec<String> {
    if model["reasoning"] != true {
        return Vec::new();
    }
    let named = model["thinkingLevelMap"].as_object();
    skyarch_model::Effort::ALL
        .iter()
        .map(|effort| effort.as_str())
        .filter(|effort| match named.and_then(|map| map.get(*effort)) {
            Some(name) => !name.is_null(),
            // These two only where they are named.
            None => !matches!(*effort, "xhigh" | "max"),
        })
        .map(str::to_owned)
        .collect()
}

/// How the model it answers with (`default`, else its own choice) is paid.
pub fn read_limits(default: Option<&str>) -> Result<Reading, String> {
    let places = Places::user().map_err(|e| e.to_string())?;
    Ok(offer(&places)?.reading(default))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Child, Stdio};

    use super::*;

    #[test]
    fn its_file_has_the_way_to_every_shared_model_it_can_ask() {
        let root = tempfile::tempdir().unwrap();
        let paths = skyarch_models::Paths::under(root.path());
        fs::write(
            &paths.catalog,
            r#"{"hosted": [{"server": "openai", "model": "gpt-6-luna"}, {"server": "openai", "model": "gpt-6-sol"},
                {"server": "anthropic", "model": "claude-sonnet-5-5"}]}"#,
        )
        .unwrap();
        let offers = shared::offers(&paths, this()).unwrap();
        let file = models_file(7, &offers);
        let providers = file["providers"].as_object().unwrap();
        assert_eq!(providers.len(), 2, "{file:#}");
        let openai = &providers["skyarch-responses"];
        assert_eq!(openai["baseUrl"], "http://127.0.0.1:7/v1");
        assert_eq!(openai["apiKey"], "$SKYARCH_MODEL_TOKEN");
        assert_eq!(openai["models"].as_array().unwrap().len(), 2);
        assert_eq!(
            providers["skyarch-messages"]["baseUrl"],
            "http://127.0.0.1:7"
        );
        assert_eq!(models_file(7, &[])["providers"], json!({}));
    }

    /// A driver whose `pi auth check` answers `auth`, with a pipe that keeps what it is sent.
    struct Stage {
        pi: Pi,
        input: ChildStdin,
        cat: Child,
        root: tempfile::TempDir,
    }

    impl Stage {
        fn new(auth: &str, model: Option<&str>, effort: Option<&str>) -> Stage {
            let root = tempfile::tempdir().unwrap();
            let program = root.path().join("stand-in");
            fs::write(&program, format!("#!/bin/sh\necho '{auth}'\n")).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
            let places = Places::under(root.path().join("pi")).with_program(program);
            let passing = Passing::under(&root.path().join("run")).unwrap();
            let skyarch = Path::new("/opt/skyarch");
            let (_, pi) = session(places, passing, skyarch, model, effort, None).unwrap();
            let sent = fs::File::create(root.path().join("sent")).unwrap();
            let mut cat = Command::new("cat")
                .stdin(Stdio::piped())
                .stdout(sent)
                .spawn()
                .unwrap();
            let input = cat.stdin.take().unwrap();
            Stage {
                pi,
                input,
                cat,
                root,
            }
        }

        fn tell(&mut self, message: Value) -> Vec<Event> {
            self.pi.message(&mut self.input, message).unwrap()
        }

        /// One that has begun, been set up and got skyarch's tools.
        fn started(auth: &str, provider: &str) -> Stage {
            let mut stage = Stage::new(auth, None, None);
            stage
                .pi
                .begin(&mut stage.input, &"open firefox".into())
                .unwrap();
            assert!(stage.tell(state(provider)).is_empty());
            let tools = json!([{ "name": "mcp__skyarch__observe" }]);
            assert!(stage.tell(system(tools)).is_empty());
            stage
        }

        /// What it was sent, once that is all.
        fn sent(self) -> Vec<Value> {
            let Stage {
                input,
                mut cat,
                root,
                ..
            } = self;
            drop(input);
            cat.wait().unwrap();
            let sent = fs::read_to_string(root.path().join("sent")).unwrap();
            let lines = sent.lines().map(|line| serde_json::from_str(line).unwrap());
            lines.collect()
        }
    }

    const KEY: &str = r#"{"status":"ready","authType":"api_key"}"#;
    const PLAN: &str = r#"{"status":"ready","authType":"oauth"}"#;

    fn state(provider: &str) -> Value {
        json!({ "id": "skyarch-state", "type": "response", "command": "get_state",
            "success": true, "data": { "model": { "id": "m-1", "provider": provider } } })
    }

    fn system(added: Value) -> Value {
        json!({ "type": "message_start", "message": { "role": "system", "toolsAdded": added } })
    }

    fn assistant(kind: &str, stop: &str, text: &str, tokens: u64, cost: f64) -> Value {
        json!({ "type": kind, "message": { "role": "assistant", "provider": "openai",
            "model": "m-1", "content": [{ "type": "text", "text": text }], "stopReason": stop,
            "usage": { "input": tokens, "output": tokens / 10, "cacheRead": 0, "cacheWrite": 0,
                "reasoning": 0, "cost": { "total": cost, "totalFromProvider": false } } } })
    }

    fn failure(events: &[Event]) -> &str {
        match events {
            [Event::Done(Err(why))] => why,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn nothing_starts_it_but_the_one_place_that_says_whether_it_may_be() {
        const NAME: &str =
            "harness::pi::tests::nothing_starts_it_but_the_one_place_that_says_whether_it_may_be";
        if crate::harness::home_of_its_own(NAME).is_none() {
            return;
        }
        let places = Places::user().unwrap();
        let passing = Passing::new(ID).unwrap();
        let harness = this();
        let why = crate::harness::program(harness).unwrap_err();
        let refused = [
            places.command(&passing).unwrap_err().to_string(),
            places.converse(&passing, None).unwrap_err().to_string(),
            places
                .sign_in(&passing, "xai", false)
                .unwrap_err()
                .to_string(),
            places.sign_out(&passing, "xai").unwrap_err().to_string(),
            crate::harness::read_limits(harness).unwrap_err(),
            crate::harness::sign_out(harness, "xai").unwrap_err(),
        ];
        assert_eq!(refused, [why.as_str(); 6]);
    }

    #[test]
    fn a_request_goes_out_once_the_model_is_known() {
        let mut stage = Stage::new(KEY, Some("openrouter/qwen/qwen3:free"), Some("high"));
        stage
            .pi
            .begin(&mut stage.input, &"open firefox".into())
            .unwrap();
        assert_eq!(stage.pi.model(), None);
        // One after another: it would answer the last before it has done the first.
        let set = |command: &str, success: bool| json!({ "type": "response", "command": command, "success": success });
        assert_eq!(stage.pi.setting_up.len(), 2);
        assert!(stage.tell(set("set_model", true)).is_empty());
        assert_eq!(stage.pi.setting_up.len(), 1);
        // An effort it doesn't have is no reason to end there.
        assert!(stage.tell(set("set_thinking_level", false)).is_empty());
        assert!(stage.pi.setting_up.is_empty());
        assert!(stage.tell(state("openrouter")).is_empty());
        // As it is listed, for the progress window.
        assert_eq!(stage.pi.model(), Some("openrouter/m-1"));
        stage
            .pi
            .begin(&mut stage.input, &"close it".into())
            .unwrap();
        let sent = stage.sent();
        let types: Vec<&str> = sent.iter().map(|m| m["type"].as_str().unwrap()).collect();
        assert_eq!(
            types,
            [
                "set_model",
                "set_thinking_level",
                "get_state",
                "prompt",
                "prompt"
            ]
        );
        assert_eq!(sent[0]["provider"], "openrouter");
        assert_eq!(sent[0]["modelId"], "qwen/qwen3:free");
        assert_eq!(sent[1]["level"], "high");
        assert_eq!(sent[3]["message"], "open firefox");
    }

    #[test]
    fn a_turn_takes_what_is_handed_to_it_and_a_stop_takes_it_back() {
        let mut stage = Stage::started(KEY, "openai");
        assert!(stage.pi.steer(&mut stage.input, &"in dark".into()).unwrap());
        assert_eq!(stage.pi.steered(), None);
        let answer = |success: bool| {
            json!({ "type": "response", "command": "steer", "success": success,
                "error": "busy" })
        };
        assert!(stage.tell(answer(true)).is_empty());
        assert_eq!(stage.pi.steered(), Some(true));
        assert!(stage.pi.steer(&mut stage.input, &"or not".into()).unwrap());
        // Refused, it ends no request.
        assert!(stage.tell(answer(false)).is_empty());
        assert_eq!(stage.pi.steered(), Some(false));
        assert!(stage.pi.interrupt(&mut stage.input, 0).unwrap());
        stage.tell(json!({ "type": "agent_settled" }));
        assert!(
            !stage
                .pi
                .steer(&mut stage.input, &"too late".into())
                .unwrap()
        );
        let sent = stage.sent();
        let types: Vec<&str> = sent.iter().map(|m| m["type"].as_str().unwrap()).collect();
        assert_eq!(types[2..], ["steer", "steer", "clear_queue", "abort"]);
        assert_eq!(sent[2]["message"], "in dark");
    }

    #[test]
    fn a_reply_shows_while_it_is_written_and_counts_once() {
        let mut stage = Stage::started(KEY, "openai");
        assert!(
            stage
                .tell(assistant("message_start", "pending", "", 0, 0.0))
                .is_empty()
        );
        let delta = |delta: &str| {
            json!({ "type": "message_update", "assistantMessageEvent":
                { "type": "text_delta", "contentIndex": 0, "delta": delta } })
        };
        stage.tell(delta("Two "));
        let events = stage.tell(delta("stories."));
        assert!(matches!(&events[..], [Event::Text(text)] if text == "Two stories."));
        let events = stage.tell(assistant("message_end", "stop", "Two stories.", 800, 0.5));
        let [
            Event::Spent {
                provider,
                used,
                estimated: true,
            },
        ] = &events[..]
        else {
            panic!("{events:?}");
        };
        assert_eq!((provider.as_str(), used.cost), ("openai", Some(0.5)));
        assert_eq!(
            (used.model.as_str(), used.input, used.output),
            ("m-1", 800, 80)
        );
        let events = stage.tell(json!({ "type": "agent_settled", "aborted": false }));
        assert!(matches!(&events[..], [Event::Done(Ok(text))] if text == "Two stories."));
        assert!(stage.pi.stopped().is_empty(), "nothing runs");
    }

    #[test]
    fn what_it_asks_by_itself_counts_too() {
        let usage = json!({ "input": 900, "output": 1, "cost": { "total": 0.25 } });
        let warm = json!({ "type": "entry_appended", "entry": { "type": "usage",
            "kind": "cache_warm", "provider": "openai", "model": "m-2", "usage": usage } });
        let shortened = json!({ "type": "compaction_end", "reason": "threshold",
            "result": { "summary": "x", "usage": usage }, "aborted": false });
        let cut_off = json!({ "type": "compaction_end", "reason": "threshold", "aborted": true });
        let failed = json!({ "type": "compaction_end", "reason": "threshold", "aborted": false });
        let said = json!({ "type": "entry_appended", "entry": { "type": "message" } });
        let mut stage = Stage::started(KEY, "openai");
        for (message, model, cost) in [
            (&warm, "m-2", Some(0.25)),
            (&shortened, "m-1", Some(0.25)),
            (&cut_off, "m-1", None),
            (&failed, "m-1", None),
        ] {
            let events = stage.tell(message.clone());
            let [Event::Spent { used, .. }] = &events[..] else {
                panic!("{events:?}");
            };
            assert_eq!((used.model.as_str(), used.cost), (model, cost));
        }
        assert!(stage.tell(said).is_empty());
        let mut stage = Stage::started(PLAN, "openai");
        for message in [warm, shortened, cut_off, failed] {
            assert!(stage.tell(message).is_empty());
        }
    }

    #[test]
    fn a_plans_requests_cost_nothing_more() {
        let mut stage = Stage::started(PLAN, "openai");
        let events = stage.tell(assistant("message_end", "stop", "Done.", 800, 0.5));
        assert!(events.is_empty());
        assert!(stage.pi.stopped().is_empty());
    }

    #[test]
    fn it_is_stopped_when_its_model_has_other_tools_or_none() {
        let mut stage = Stage::started(KEY, "openai");
        let events = stage.tell(system(json!([{ "name": "bash" }])));
        assert!(failure(&events).contains("other tools than skyarch's (bash)"));
        let mut stage = Stage::started(KEY, "openai");
        let events = stage.tell(system(json!([{ "name": "mcp__skyarch__org_run" }])));
        assert!(failure(&events).contains("(mcp__skyarch__org_run)"));
        let mut stage = Stage::new(KEY, None, None);
        stage
            .pi
            .begin(&mut stage.input, &"open firefox".into())
            .unwrap();
        stage.tell(state("openai"));
        assert!(stage.tell(system(Value::Null)).is_empty());
        let events = stage.tell(assistant("message_start", "pending", "", 0, 0.0));
        assert!(failure(&events).contains("didn't reach Pi"));
    }

    #[test]
    fn a_claude_plan_is_refused_before_anything_is_asked() {
        for auth in [PLAN, r#"{"status":"ready"}"#] {
            let mut stage = Stage::new(auth, None, None);
            stage
                .pi
                .begin(&mut stage.input, &"open firefox".into())
                .unwrap();
            let events = stage.tell(state("anthropic"));
            assert!(failure(&events).contains("with a Claude plan"));
            assert!(stage.sent().iter().all(|m| m["type"] != "prompt"));
        }
        let _ = Stage::started(KEY, "anthropic");
    }

    #[test]
    fn signed_out_it_says_so() {
        let mut stage = Stage::new(KEY, None, None);
        stage
            .pi
            .begin(&mut stage.input, &"open firefox".into())
            .unwrap();
        let events = stage.tell(json!({ "id": "skyarch-state", "type": "response",
            "command": "get_state", "success": true, "data": {} }));
        assert_eq!(failure(&events), providers::signed_out("Pi"));
        let mut stage = Stage::new(KEY, Some("openai/gone"), None);
        stage
            .pi
            .begin(&mut stage.input, &"open firefox".into())
            .unwrap();
        let events = stage.tell(json!({ "type": "response", "command": "set_model",
            "success": false, "error": "Model not found: openai/gone" }));
        assert!(failure(&events).contains("can't use this model"));
        // What it is then doesn't matter.
        assert!(stage.tell(state("openai")).is_empty());
    }

    #[test]
    fn stopping_ends_the_turn_or_keeps_it_from_starting() {
        let mut stage = Stage::new(KEY, None, None);
        stage
            .pi
            .begin(&mut stage.input, &"open firefox".into())
            .unwrap();
        assert!(!stage.pi.interrupt(&mut stage.input, 0).unwrap());
        assert!(stage.tell(state("openai")).is_empty());
        assert!(stage.sent().iter().all(|m| m["type"] != "prompt"));

        let mut stage = Stage::started(KEY, "openai");
        assert!(stage.pi.interrupt(&mut stage.input, 0).unwrap());
        // It says nothing was used, which nobody knows.
        let events = stage.tell(assistant("message_end", "aborted", "Tw", 0, 0.0));
        assert!(matches!(&events[..], [Event::Spent { used, .. }] if used.is_empty()));
        let events = stage.tell(json!({ "type": "agent_settled", "aborted": true }));
        assert_eq!(failure(&events), "Pi was interrupted");
        // So has one that its provider broke off, but not one it refused.
        for (said, tokens, recorded) in [("Tw", 0, 1), ("Tw", 800, 2), ("", 0, 0)] {
            let mut message = assistant("message_end", "error", said, tokens, 0.0);
            if said.is_empty() {
                message["message"]["content"] = json!([]);
            }
            let events = stage.tell(message);
            assert_eq!(events.len(), recorded, "{events:?}");
            let last = events.last();
            assert!(last.is_none_or(|e| matches!(e, Event::Spent { used, .. } if used.is_empty())));
        }
        // One that is killed in the middle has used something too.
        stage.pi.begin(&mut stage.input, &"again".into()).unwrap();
        assert_eq!(stage.pi.stopped().len(), 1);
        assert!(stage.pi.stopped().is_empty());
    }

    #[test]
    fn it_offers_models_with_the_efforts_they_take() {
        let models = json!([
            { "provider": "openai", "id": "gpt", "name": "GPT", "reasoning": true,
                "thinkingLevelMap": { "xhigh": "xhigh", "minimal": null } },
            { "provider": "anthropic", "id": "opus", "reasoning": false },
        ]);
        let offer = |how| read_offer(&models, &models[0], |_| Ok(Some(how))).unwrap();
        let key = offer(SignedIn::Key);
        assert_eq!(key.default, Some(("openai".into(), "gpt".into())));
        assert_eq!(key.models[0].efforts, ["low", "medium", "high", "xhigh"]);
        assert!(key.models[1].efforts.is_empty());
        assert!(key.providers.iter().all(|p| p.allowed && !p.plan));
        // Nothing of Anthropic's with a plan.
        let account = offer(SignedIn::Account);
        let allowed: Vec<bool> = account.providers.iter().map(|p| p.allowed).collect();
        assert_eq!(allowed, [true, false]);
        assert!(account.providers[0].plan);
        // That one can be signed out of all the same.
        let accounts: Vec<&str> = account.accounts.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(accounts, ["OpenAI", "Anthropic"]);
    }

    #[test]
    fn signing_out_is_its_own_command() {
        let root = tempfile::tempdir().unwrap();
        let program = root.path().join("stand-in");
        let script = r#"#!/bin/sh
echo "$*" >> "${0%/*}/told"
[ "$3" = openai ] || { echo "Unknown provider" >&2; exit 1; }
"#;
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let places = Places::under(root.path().join("pi")).with_program(program);
        let passing = Passing::under(&root.path().join("run")).unwrap();
        sign_out_of(&places, &passing, "openai").unwrap();
        let told = fs::read_to_string(root.path().join("told")).unwrap();
        assert_eq!(told, "auth logout openai\n");
        let why = sign_out_of(&places, &passing, "x").unwrap_err();
        assert_eq!(why, "Pi: Unknown provider");
    }

    #[test]
    fn a_picture_for_a_model_that_doesnt_see_it_is_no_request() {
        let mut stage = Stage::started(KEY, "openai");
        stage.pi.sees = Some(false);
        let picture = crate::attachments::given_for_test(false);
        assert!(!stage.pi.steer(&mut stage.input, &picture).unwrap());
        stage.pi.begin(&mut stage.input, &picture).unwrap();
        let said = stage.pi.go_on(&mut stage.input).unwrap();
        assert!(matches!(&said[..], [Event::Done(Err(why))] if why.contains("can't see")));
        assert!(stage.pi.go_on(&mut stage.input).unwrap().is_empty());
        assert!(stage.sent().iter().all(|m| m.get("images").is_none()));
    }

    #[test]
    fn a_picture_goes_beside_the_text_to_a_model_that_sees() {
        let message = crate::attachments::given_for_test(false);
        let sent = asking("steer", &message);
        assert_eq!(sent["message"], "what is it?");
        let picture = json!({ "type": "image", "data": "AAAA", "mimeType": "image/png" });
        assert_eq!(sent["images"], json!([picture]));
        assert!(asking("prompt", &"hello".into()).get("images").is_none());
        assert_eq!(sees(&json!({ "input": ["text", "image"] })), Some(true));
        assert_eq!(sees(&json!({ "input": ["text"] })), Some(false));
        assert_eq!(sees(&json!({})), None);
    }
}
