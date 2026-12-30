//! The agents that can answer, the models they use and where those come from, as the daemon has them
//! (`ai.skyarch.Agents1`, `ai.skyarch.Models1` and the models of `ai.skyarch.Agent1`; the contract is the
//! documentation of skyarchd's `bus::agents` and `bus::models`): what the settings, the first start and the shell show
//! of it, and do.
//!
//! [`Agents`] is what they need of it: [`Daemon`] is the daemon's, [`MadeUp`] a stand-in for pictures and tests. Why
//! something can't be done is the daemon's to say, in its own words.

use std::fmt::Debug;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use async_channel::{Receiver, Sender};
use futures_lite::{FutureExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zbus::Message;
use zbus::blocking::Connection;
use zbus::zvariant::{DynamicDeserialize, DynamicType, OwnedValue};

use crate::Error;
use crate::bus::{self, Properties, Secret, proxy, sentence, value};

pub(crate) const SERVICE: &str = "ai.skyarch.Agent1";
/// The daemon's objects, each with an interface of the same name.
const AGENT: (&str, &str) = ("/ai/skyarch/Agent1", "ai.skyarch.Agent1");
const AGENTS: (&str, &str) = ("/ai/skyarch/Agents1", "ai.skyarch.Agents1");
const MODELS: (&str, &str) = ("/ai/skyarch/Models1", "ai.skyarch.Models1");
const USAGE: (&str, &str) = ("/ai/skyarch/AgentUsage1", "ai.skyarch.AgentUsage1");
const LOAD: (&str, &str) = ("/ai/skyarch/Load1", "ai.skyarch.Load1");
/// How the service is called in an error.
const NAME: &str = "The skyarch daemon";

/// skyarch's own agent, as the daemon names it.
pub const SKYARCH: &str = "skyarch";
/// Claude Code, by its ID.
pub const CLAUDE_CODE: &str = "claude-code";
/// Codex, by its ID.
pub const CODEX: &str = "codex";
/// Pi, by its ID.
pub const PI: &str = "pi";
/// OpenCode, by its ID.
pub const OPENCODE: &str = "opencode";
/// Google's Antigravity, by its ID.
pub const ANTIGRAVITY: &str = "antigravity";
/// The server of the models on this computer.
pub const LOCAL: &str = "local";
/// What a Hugging Face token is kept as.
pub const HUGGING_FACE: &str = "huggingface";

/// An agent to choose: an entry of the daemon's `Agents`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentOption {
    /// `skyarch`, `claude-code`, `codex`, `pi`, `opencode`, `antigravity`.
    pub id: String,
    /// `Claude Code`.
    pub name: String,
    /// Its program is installed (always, for skyarch's own).
    pub installed: bool,
    /// The person turned it off (`skyarch agent off`): the daemon doesn't start it, and `error`
    /// says how to turn it on.
    pub off: bool,
    pub version: Option<String>,
    /// Signed in; None when it doesn't apply or isn't known.
    pub signed_in: Option<bool>,
    /// The account in words: `Claude Team`.
    pub account: Option<String>,
    /// What it can be signed out of here: ID and name.
    pub accounts: Vec<(String, String)>,
    /// How the person signs in to it, themselves; empty for skyarch's own.
    pub sign_in: String,
    /// Its models, as it lists them, and then those of the person's that it can use.
    pub models: Vec<AgentModel>,
    /// The models of the person's that it can't use: name, and why.
    pub unfit: Vec<(String, String)>,
    /// Codex's model providers, or those of Pi's and OpenCode's that are paid by use: ID, name, address.
    pub providers: Vec<(String, String, Option<String>)>,
    /// Models can be added for it.
    pub adds_models: bool,
    /// Why it couldn't be asked.
    pub error: Option<String>,
    /// Why models that one might look for are missing.
    pub note: Option<String>,
    /// Its default model and effort (None: its own default, auto).
    pub default_model: Option<String>,
    pub default_effort: Option<String>,
    /// What the person has of it for their own work.
    pub terminal: InTerminal,
}

/// A harness in the person's own terminal: their own installation goes before skyarch's copy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InTerminal {
    /// Their own installation, with its version where it says one.
    pub own: Option<Option<String>>,
    /// They use skyarch's copy there, where they have none of their own.
    pub shared: bool,
    /// skyarch's copy is there, and theirs to use.
    pub copy: bool,
    /// It programs for them: their own installation, or not that but skyarch's copy.
    pub develops: Option<bool>,
    /// It can be given the desktop for one start.
    pub desktop: bool,
}

/// A model an agent offers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentModel {
    /// As the agent names it: `opus`, `local/Qwen4-35B`.
    pub id: String,
    /// `Opus 5.5`.
    pub name: String,
    pub description: String,
    /// The efforts it takes, least first; empty when none.
    pub efforts: Vec<String>,
    /// Whether it sees pictures; None where nobody says.
    pub pictures: Option<bool>,
    /// Whether it is sent PDFs.
    pub pdf: bool,
    /// The agent's own default.
    pub default: bool,
    /// One of the person's (Settings, API models and Local model), not of the agent's account.
    pub shared: bool,
}

impl AgentModel {
    /// What people read in a list: one of the person's own with where it is from, as the agent's own list may
    /// have a model of the same name that is paid another way.
    pub fn label(&self) -> String {
        match self.shared {
            true => format!("{} · {}", self.name, self.description),
            false => self.name.clone(),
        }
    }

    /// It runs on this computer: what it is asked stays here, and costs nothing.
    pub fn is_here(&self) -> bool {
        self.shared && self.id.starts_with("skyarch/local/")
    }
}

impl AgentOption {
    /// A harness (Claude Code, Codex, Pi, OpenCode, Antigravity), not skyarch's own loop.
    pub fn is_harness(&self) -> bool {
        self.id != SKYARCH
    }

    /// Its models are those of the providers the person signs in to, one or more.
    pub fn many_providers(&self) -> bool {
        matches!(self.id.as_str(), PI | OPENCODE)
    }

    /// Whose service is sent what `model` is asked.
    pub fn service(&self, model: Option<&AgentModel>) -> String {
        model
            .filter(|m| self.many_providers() || m.shared)
            // `OpenAI, your plan`.
            .and_then(|m| m.description.split(", ").next())
            .filter(|provider| !provider.is_empty())
            .map_or_else(|| format!("{}'s service", self.name), str::to_owned)
    }

    /// Signed out: what needs its account can't answer.
    pub fn signed_out(&self) -> bool {
        self.signed_in == Some(false)
    }

    /// It can answer: installed, not turned off, and signed in or with a model that needs no sign-in (Codex's
    /// from a server of the person's own). The daemon lists only models that can answer.
    pub fn usable(&self) -> bool {
        self.installed && !self.off && !(self.signed_out() && self.models.is_empty())
    }

    /// The model to pick with the agent: its own default (None), or signed out, one that answers.
    pub fn first_pick(&self) -> Option<String> {
        self.models
            .first()
            .filter(|_| self.signed_out())
            .map(|m| m.id.clone())
    }

    /// The model it answers with when none is chosen: its default, else the one it marks.
    pub fn model_by_default(&self) -> Option<&AgentModel> {
        self.default_model
            .as_ref()
            .and_then(|id| self.models.iter().find(|m| &m.id == id))
            .or_else(|| self.models.iter().find(|m| m.default))
            .or_else(|| self.models.first())
    }

    pub fn parse(value: &Value) -> Option<AgentOption> {
        let text = |v: &Value| v.as_str().map(str::to_owned);
        Some(AgentOption {
            id: text(&value["id"])?,
            name: text(&value["name"])?,
            installed: value["installed"].as_bool().unwrap_or(false),
            off: value["off"].as_bool().unwrap_or(false),
            version: text(&value["version"]),
            signed_in: value["signed_in"].as_bool(),
            account: text(&value["account"]),
            accounts: list(&value["accounts"])
                .filter_map(|a| Some((text(&a["id"])?, text(&a["name"])?)))
                .collect(),
            sign_in: text(&value["sign_in"]).unwrap_or_default(),
            models: list(&value["models"])
                .filter_map(|m| {
                    Some(AgentModel {
                        id: text(&m["id"])?,
                        name: text(&m["name"]).unwrap_or_default(),
                        description: text(&m["description"]).unwrap_or_default(),
                        efforts: list(&m["efforts"]).filter_map(text).collect(),
                        pictures: m["pictures"].as_bool(),
                        pdf: m["pdf"].as_bool().unwrap_or(false),
                        default: m["default"].as_bool().unwrap_or(false),
                        shared: m["shared"].as_bool().unwrap_or(false),
                    })
                })
                .collect(),
            unfit: list(&value["unfit"])
                .filter_map(|m| Some((text(&m["name"])?, text(&m["why"])?)))
                .collect(),
            providers: list(&value["providers"])
                .filter_map(|p| Some((text(&p["id"])?, text(&p["name"])?, text(&p["base_url"]))))
                .collect(),
            adds_models: value["adds_models"].as_bool().unwrap_or(false),
            error: text(&value["error"]),
            note: text(&value["note"]),
            default_model: text(&value["defaults"]["model"]),
            default_effort: text(&value["defaults"]["effort"]),
            terminal: {
                let terminal = &value["terminal"];
                InTerminal {
                    own: (terminal["own"].is_object()).then(|| text(&terminal["own"]["version"])),
                    shared: terminal["shared"].as_bool().unwrap_or(false),
                    copy: terminal["copy"].as_bool().unwrap_or(false),
                    develops: terminal["develops"].as_str().map(|which| which == "own"),
                    desktop: terminal["desktop"].as_bool().unwrap_or(false),
                }
            },
        })
    }
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

/// A model to choose from: an entry of the daemon's `Models`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelOption {
    /// `server/model`.
    pub name: String,
    /// The server's name: `local`, `anthropic`, …
    pub server: String,
    /// What is sent to it leaves this computer.
    pub remote: bool,
    /// It is known to see images.
    pub vision: bool,
}

/// What the person has to do before a service is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Needs {
    /// Give a key.
    #[serde(rename = "no_key")]
    Key,
    /// Give it again: the address is another now.
    NewKey,
    /// Say that this is its address.
    Confirm,
    /// Start a keyring.
    #[serde(rename = "no_keyring")]
    Keyring,
    /// Give it another address, as this one is none or has no https.
    #[serde(other)]
    Address,
}

/// Where models come from: a service, or this computer ([`LOCAL`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Service {
    pub id: String,
    pub name: String,
    pub url: String,
    /// skyarch knows it by itself.
    pub known: bool,
    pub takes_key: bool,
    pub has_key: bool,
    /// Why nothing is sent to it, if so.
    pub needs: Option<Needs>,
    /// The agents that can use its models, by name.
    pub works_with: Vec<String>,
    /// Those of them that it isn't known of: the first request shows it.
    pub unsure: Vec<String>,
    pub models: Vec<ServiceModel>,
}

/// A model of a service's that the person has added, or one on this computer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ServiceModel {
    /// `server/model`.
    pub name: String,
    pub model: String,
    /// Its name for people, where the service or skyarch has one.
    pub title: Option<String>,
    pub vision: Option<bool>,
    /// In bytes, of one on this computer.
    pub size: Option<u64>,
    pub about: About,
    /// Its service has it no longer in its list.
    pub gone: bool,
    /// How it is asked for positions on a screenshot.
    pub positions: Positions,
}

/// In what a model gives positions on a screenshot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    #[default]
    Thousandths,
    Pixels,
}

impl Unit {
    pub fn as_str(self) -> &'static str {
        match self {
            Unit::Thousandths => "thousandths",
            Unit::Pixels => "pixels",
        }
    }
}

/// Why a model is asked for positions so.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitBy {
    Person,
    /// Of this copy, here.
    Check,
    /// skyarch's makers tested the model.
    Tested,
    /// All models of its service do.
    Service,
    /// Most models do, and nobody looked.
    #[default]
    Guess,
}

/// How a model is asked for positions, and what is known of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Positions {
    pub used: Unit,
    pub by: UnitBy,
    /// What holds when the person chooses nothing.
    pub automatic: Unit,
    /// What the last check hit.
    pub checked: Option<Checked>,
    /// What came of it.
    pub found: Option<Found>,
    /// The precision skyarch's makers tested it in, if they did.
    pub tested: Option<String>,
}

impl Positions {
    /// Whether the person chose it.
    pub fn is_chosen(&self) -> bool {
        self.by == UnitBy::Person
    }
}

/// What a check comes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Found {
    Thousandths,
    Pixels,
    /// It does as it is asked.
    Either,
    /// It hit too little to tell.
    Unclear,
}

/// How many places a model hit, asked in each way, of `of`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct Checked {
    pub thousandths: u32,
    pub pixels: u32,
    pub of: u32,
    /// Of one that hit in both ways: what it gave when it wasn't told which, thousandths and pixels.
    #[serde(default)]
    pub untold: Option<(u32, u32)>,
}

/// What a service tells of a model; None: it doesn't say.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct About {
    /// How many tokens it can have before it.
    pub window: Option<u64>,
    /// Whether it writes text.
    pub chats: Option<bool>,
    pub pictures: Option<bool>,
    pub tools: Option<bool>,
    pub reasoning: Option<bool>,
    pub price: Option<Price>,
    /// The day it ends (`2027-06-01`).
    pub until: Option<String>,
}

/// In millionths of a dollar for a million tokens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct Price {
    pub input: u64,
    pub output: u64,
}

impl ServiceModel {
    /// What people read.
    pub fn shown(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.model)
    }

    /// Its exact name, where they read another.
    pub fn exact(&self) -> Option<&str> {
        self.title.is_some().then_some(&self.model)
    }
}

/// A model that a service says it has.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Offered {
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub about: About,
}

/// A service to add, or what is new of one that is there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SetUp {
    pub id: String,
    /// The address that it had, of one that is there and that skyarch doesn't know by itself.
    pub from: String,
    pub url: String,
    /// `openai`, `anthropic`, `gemini`, of a new one.
    pub api: String,
    /// Also if it has no list of its models.
    pub anyway: bool,
}

/// What a service said when it was asked for its models.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Looked {
    Models(Vec<Offered>),
    /// Nothing was changed; why, for people.
    Wrong(Wrong, String),
}

/// What is wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wrong {
    Key,
    Address,
    /// It has no list: a model's name has to be typed.
    NoList,
    #[serde(other)]
    Failed,
}

impl Looked {
    fn read(json: &str) -> Result<Looked, Error> {
        #[derive(Deserialize)]
        struct Told {
            models: Option<Vec<Offered>>,
            wrong: Option<Wrong>,
            #[serde(default)]
            why: String,
        }
        let other = |e: &dyn std::fmt::Display| {
            Error::Failed(format!("The skyarch daemon is of another version: {e}."))
        };
        let told: Told = serde_json::from_str(json).map_err(|e| other(&e))?;
        match (told.models, told.wrong) {
            (Some(models), _) => Ok(Looked::Models(models)),
            (None, Some(wrong)) => Ok(Looked::Wrong(wrong, told.why)),
            (None, None) => Err(other(&"it told nothing")),
        }
    }
}

impl Service {
    /// The person has set it up: it can be used, or something of it is kept.
    pub fn is_added(&self) -> bool {
        !self.known || self.has_key || !self.models.is_empty()
    }
}

/// A repository of models on Hugging Face.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Repository {
    pub id: String,
    pub downloads: u64,
    pub vision: bool,
}

/// One size that a repository has its model in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Quant {
    pub name: String,
    pub size: u64,
    pub files: u32,
}

/// The model on this computer that is loaded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Loaded {
    pub model: String,
    /// In bytes, with what it has of a graphics card's.
    pub memory: Option<u64>,
    /// The computer's.
    pub of: Option<u64>,
}

/// How the person signs in to an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignIn {
    Browser(String),
    Terminal(Vec<String>),
}

impl SignIn {
    fn read(json: &str) -> Result<SignIn, Error> {
        let how: Value = serde_json::from_str(json).unwrap_or_default();
        if let Some(url) = how["url"].as_str().filter(|u| u.starts_with("https://")) {
            return Ok(SignIn::Browser(url.to_owned()));
        }
        let command: Option<Vec<String>> = how["terminal"].as_array().and_then(|words| {
            words
                .iter()
                .map(|w| w.as_str().map(str::to_owned))
                .collect()
        });
        command
            .filter(|command| !command.is_empty())
            .map(SignIn::Terminal)
            .ok_or_else(|| Error::Failed("It didn't say how to sign in.".into()))
    }
}

/// The agents, and the one that answers new chats.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listed {
    pub agents: Vec<AgentOption>,
    pub default: String,
}

/// What a page is told.
#[derive(Debug, Clone, PartialEq)]
pub enum Told {
    /// The agents, each time anything of them changes; an error while the daemon isn't there.
    Agents(Result<Listed, Error>),
    /// skyarch's own agent has these models, and uses this one. What the services have may have changed too.
    Models(Vec<ModelOption>, String),
    /// The daemon's `Limits` and `Spend`, as JSON.
    Usage {
        limits: String,
        spend: String,
    },
    /// Every agent was asked again.
    Asked,
    Installing {
        job: u32,
        done: u64,
        total: u64,
    },
    Installed {
        job: u32,
        ok: bool,
        message: String,
    },
    Downloading {
        job: u32,
        file: String,
        done: u64,
        total: u64,
    },
    Downloaded {
        job: u32,
        ok: bool,
        message: String,
    },
    /// How it is with the program that runs the models on this computer.
    Program(Program),
}

/// llama.cpp, which runs the models on this computer: the daemon's `llama::State`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Program {
    pub installed: bool,
    /// It can be removed here: its packages are installed.
    pub removable: bool,
    /// It can be installed here.
    pub offered: bool,
    /// What there is to download, in bytes, where that is known.
    pub download: Option<u64>,
    pub busy: Option<Busy>,
    /// What came of what was asked last: told when it ends, and kept while there is something to say of it.
    pub ended: Option<Ended>,
}

/// It is being installed or removed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Busy {
    pub removes: bool,
    /// How far it is, in words, and of a hundred where that is known.
    pub words: String,
    pub percent: Option<u8>,
    /// What it comes to, once that is known: `Downloads 31 MB.`
    pub about: String,
    /// It can still be given up.
    pub stops: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Ended {
    pub ok: bool,
    /// The person gave it up.
    pub stopped: bool,
    /// Why it isn't done, or what they have to know though it is.
    pub why: String,
}

/// What the pages need of the daemon. Every call may wait for it.
pub trait Agents: Debug + Send + Sync {
    /// What there is to show, until it's dropped.
    fn follow(&self) -> Result<Receiver<Told>, Error>;

    // The agents.
    /// Has every agent asked again: `Asked` follows.
    fn refresh(&self) -> Result<(), Error>;
    fn read_limits(&self, agent: &str) -> Result<(), Error>;
    /// The agent that answers new chats.
    fn use_for_chats(&self, agent: &str) -> Result<(), Error>;
    /// Its model and effort in new chats; empty: its own default, auto.
    fn set_defaults(&self, agent: &str, model: &str, effort: &str) -> Result<(), Error>;
    /// Whether the person uses skyarch's copy of it in the terminal too.
    fn share_in_terminal(&self, agent: &str, on: bool) -> Result<(), Error>;
    /// What programs for the person: their own installation of `agent`, or skyarch's copy. Empty: not chosen.
    fn set_developer(&self, agent: &str, own: bool) -> Result<(), Error>;
    /// The model of skyarch's own agent, `server/model`.
    fn use_model(&self, name: &str) -> Result<(), Error>;
    /// Gives the install's number.
    fn install(&self, agent: &str) -> Result<u32, Error>;
    fn sign_in(&self, agent: &str) -> Result<SignIn, Error>;
    fn sign_out(&self, agent: &str, account: &str) -> Result<(), Error>;
    /// Gives Codex a server of its own; `variable` has its key, if it takes one.
    fn add_provider(&self, name: &str, url: &str, variable: &str) -> Result<(), Error>;
    /// Deletes skyarch's copy of the agent; with `everything` its sign-in too.
    fn uninstall(&self, agent: &str, everything: bool) -> Result<(), Error>;

    // The services.
    /// That of this computer among them.
    fn services(&self) -> Result<Vec<Service>, Error>;
    /// The models a service offers, asked now.
    fn offered(&self, service: &str) -> Result<Looked, Error>;
    /// Has the services whose list is old asked again; what is new of them is told.
    fn refresh_lists(&self) -> Result<(), Error>;
    /// Adds a service, or gives one another key or address, once it has given its list. Without `key` it stays with
    /// the one it has, if that is for this address.
    fn set_up(&self, new: &SetUp, key: Option<Secret>) -> Result<Looked, Error>;
    /// Keeps the key of a service, or a Hugging Face token; an empty one forgets it.
    /// For the address `url` that the person was shown; of a token there is none.
    fn set_key(&self, service: &str, url: &str, key: Secret) -> Result<(), Error>;
    /// The person says that `url` is its address.
    fn confirm_service(&self, id: &str, url: &str) -> Result<(), Error>;
    fn forget_service(&self, id: &str) -> Result<(), Error>;
    /// `server/model`; its `window` in tokens where the person typed it.
    fn add_model(&self, name: &str, window: Option<u64>) -> Result<(), Error>;
    /// Takes it off the list; one on this computer is deleted.
    fn remove_model(&self, name: &str) -> Result<(), Error>;
    /// Has `server/model` asked for positions so; None: as skyarch finds.
    fn set_positions(&self, name: &str, unit: Option<Unit>) -> Result<(), Error>;
    /// Finds it, by some requests to the model, which take a while.
    fn check_positions(&self, name: &str) -> Result<(), Error>;

    // The models on this computer.
    fn search(&self, words: &str) -> Result<Vec<Repository>, Error>;
    /// The sizes there are, and that of the part that sees images.
    fn sizes(&self, repository: &str) -> Result<(Vec<Quant>, Option<u64>), Error>;
    /// Gives the download's number.
    fn download(&self, repository: &str, quant: &str) -> Result<u32, Error>;
    fn cancel_download(&self, job: u32) -> Result<(), Error>;
    /// A file the person has; gives the model's name.
    fn import(&self, path: &str) -> Result<String, Error>;
    /// None: none is loaded.
    fn loaded(&self) -> Result<Option<Loaded>, Error>;
    /// Has it let go of its memory.
    fn rest(&self, model: &str) -> Result<(), Error>;
    /// Has it loaded, which takes a while after this.
    fn start(&self, model: &str) -> Result<(), Error>;
    /// How it is with the program that runs them.
    fn program(&self) -> Result<Program, Error>;
    /// Installs it: `Told::Program` tells how far it is. The system asks for a password.
    fn install_program(&self) -> Result<(), Error>;
    /// Removes it, and leaves the models.
    fn remove_program(&self) -> Result<(), Error>;
    /// Gives up either, as far as it can be.
    fn stop_program(&self) -> Result<(), Error>;
}

/// The daemon's, by default over the session bus, on one connection.
#[derive(Debug, Clone, Default)]
pub struct Daemon(Arc<OnceLock<Connection>>);

impl Daemon {
    pub fn on(bus: Connection) -> Daemon {
        Daemon(Arc::new(bus.into()))
    }

    fn bus(&self) -> Result<Connection, Error> {
        match self.0.get() {
            Some(bus) => Ok(bus.clone()),
            None => {
                let bus = Connection::session()?;
                Ok(self.0.get_or_init(|| bus).clone())
            }
        }
    }

    /// A call that the daemon answers by itself.
    fn call<R>(
        &self,
        (path, interface): (&'static str, &'static str),
        method: &str,
        body: &(impl Serialize + DynamicType),
    ) -> Result<R, Error>
    where
        R: for<'d> DynamicDeserialize<'d>,
    {
        proxy(&self.bus()?, SERVICE, path, interface)
            .and_then(|object| bus::get(&object, method, body))
            .map_err(refused)
    }

    /// One that waits for something else: a service, an agent, a disk, or the person at their keyring.
    fn wait<R>(
        &self,
        (path, interface): (&'static str, &'static str),
        method: &str,
        body: &(impl Serialize + DynamicType),
    ) -> Result<R, Error>
    where
        R: for<'d> DynamicDeserialize<'d>,
    {
        proxy(&self.bus()?, SERVICE, path, interface)
            .and_then(|object| bus::unhurried(&object, method, body))
            .map_err(refused)
    }
}

fn read(
    bus: &Connection,
    (path, interface): (&'static str, &'static str),
) -> Result<Properties, Error> {
    proxy(bus, SERVICE, path, "org.freedesktop.DBus.Properties")
        .and_then(|object| bus::get(&object, "GetAll", &(interface,)))
        .map_err(refused)
}

fn agents(bus: &Connection) -> Told {
    Told::Agents(read(bus, AGENTS).map(|all| {
        let listed: String = value(&all, "Agents").unwrap_or_default();
        let listed: Value = serde_json::from_str(&listed).unwrap_or_default();
        Listed {
            agents: list(&listed).filter_map(AgentOption::parse).collect(),
            default: value(&all, "DefaultAgent").unwrap_or_default(),
        }
    }))
}

fn models(bus: &Connection) -> Option<Told> {
    let all = read(bus, AGENT).ok()?;
    let listed: Vec<(String, String, bool, bool)> = all
        .get("Models")
        .and_then(|models| models.try_clone().ok())
        .and_then(|models| models.try_into().ok())
        .unwrap_or_default();
    let models = listed
        .into_iter()
        .map(|(name, server, remote, vision)| ModelOption {
            name,
            server,
            remote,
            vision,
        });
    let active = value(&all, "ActiveModel").unwrap_or_default();
    Some(Told::Models(models.collect(), active))
}

fn usage(bus: &Connection) -> Option<Told> {
    let all = read(bus, USAGE).ok()?;
    Some(Told::Usage {
        limits: value(&all, "Limits").unwrap_or_default(),
        spend: value(&all, "Spend").unwrap_or_default(),
    })
}

/// The properties that a signal says have changed; None: it's another signal.
fn changed(message: &Message) -> Option<Vec<String>> {
    if message.header().member()?.as_str() != "PropertiesChanged" {
        return None;
    }
    let body = message.body();
    let (_, changed, gone): (
        String,
        std::collections::HashMap<String, OwnedValue>,
        Vec<String>,
    ) = body.deserialize().ok()?;
    Some(changed.into_keys().chain(gone).collect())
}

fn of_agents(message: &Message) -> zbus::Result<Option<Told>> {
    let body = message.body();
    Ok(match message.header().member().map(|m| m.as_str()) {
        Some("Asked") => Some(Told::Asked),
        Some("Progress") => {
            let (job, done, total) = body.deserialize()?;
            Some(Told::Installing { job, done, total })
        }
        Some("Done") => {
            let (job, ok, message) = body.deserialize()?;
            Some(Told::Installed { job, ok, message })
        }
        _ => None,
    })
}

fn of_models(message: &Message) -> zbus::Result<Option<Told>> {
    let body = message.body();
    Ok(match message.header().member().map(|m| m.as_str()) {
        Some("Progress") => {
            let (job, file, done, total) = body.deserialize()?;
            Some(Told::Downloading {
                job,
                file,
                done,
                total,
            })
        }
        Some("Done") => {
            let (job, ok, message) = body.deserialize()?;
            Some(Told::Downloaded { job, ok, message })
        }
        Some("ProgramChanged") => {
            let (json,): (String,) = body.deserialize()?;
            serde_json::from_str(&json).ok().map(Told::Program)
        }
        _ => None,
    })
}

impl Agents for Daemon {
    fn follow(&self) -> Result<Receiver<Told>, Error> {
        let bus = self.bus()?;
        let hear = |path, read: fn(&Connection, Option<&Message>) -> Option<Told>| {
            let on = bus.clone();
            bus::hear(&bus, SERVICE, path, move |message| {
                read(&on, message).into_iter().collect()
            })
        };
        let all = hear(AGENTS.0, |bus, message| match message {
            Some(message) if changed(message).is_none() => of_agents(message).unwrap_or_default(),
            _ => Some(agents(bus)),
        })
        .or(hear(AGENT.0, |bus, message| {
            let names = message.map(|message| changed(message).unwrap_or_default());
            let theirs = |name: &String| matches!(name.as_str(), "Models" | "ActiveModel");
            // Its state changes many times while it works.
            match names.is_none_or(|names| names.iter().any(theirs)) {
                true => models(bus),
                false => None,
            }
        }))
        .or(hear(USAGE.0, |bus, _| usage(bus)))
        .or(hear(MODELS.0, |_, message| {
            message.and_then(|message| of_models(message).unwrap_or_default())
        }));
        let (sender, told) = async_channel::unbounded();
        let thread = std::thread::Builder::new().name("agents".into());
        // Without a thread, the receiver finds its channel closed.
        let _ = thread.spawn(move || {
            async_io::block_on(async {
                let mut all = std::pin::pin!(all);
                while let Some(one) = all
                    .next()
                    .or(async {
                        sender.closed().await;
                        None
                    })
                    .await
                {
                    let _ = sender.send(one).await;
                }
            });
        });
        Ok(told)
    }

    fn refresh(&self) -> Result<(), Error> {
        self.call(AGENTS, "Refresh", &())
    }

    fn read_limits(&self, agent: &str) -> Result<(), Error> {
        self.call(USAGE, "Refresh", &(agent,))
    }

    fn use_for_chats(&self, agent: &str) -> Result<(), Error> {
        self.call(AGENTS, "SetDefaultAgent", &(agent,))
    }

    fn set_defaults(&self, agent: &str, model: &str, effort: &str) -> Result<(), Error> {
        self.call(AGENTS, "SetAgentDefaults", &(agent, model, effort))
    }

    fn share_in_terminal(&self, agent: &str, on: bool) -> Result<(), Error> {
        self.call(AGENTS, "ShareInTerminal", &(agent, on))
    }

    fn set_developer(&self, agent: &str, own: bool) -> Result<(), Error> {
        self.call(AGENTS, "SetDeveloper", &(agent, own))
    }

    fn use_model(&self, name: &str) -> Result<(), Error> {
        self.call::<String>(AGENT, "SetModel", &(name,)).map(drop)
    }

    fn install(&self, agent: &str) -> Result<u32, Error> {
        self.call(AGENTS, "Install", &(agent,))
    }

    fn sign_in(&self, agent: &str) -> Result<SignIn, Error> {
        SignIn::read(&self.wait::<String>(AGENTS, "SignIn", &(agent,))?)
    }

    fn sign_out(&self, agent: &str, account: &str) -> Result<(), Error> {
        self.wait(AGENTS, "SignOut", &(agent, account))
    }

    fn add_provider(&self, name: &str, url: &str, variable: &str) -> Result<(), Error> {
        self.wait::<String>(AGENTS, "AddProvider", &(name, url, variable))
            .map(drop)
    }

    fn uninstall(&self, agent: &str, everything: bool) -> Result<(), Error> {
        self.wait(AGENTS, "Uninstall", &(agent, everything))
    }

    fn services(&self) -> Result<Vec<Service>, Error> {
        let listed: String = self.wait(MODELS, "Services", &())?;
        serde_json::from_str(&listed)
            .map_err(|e| Error::Failed(format!("The skyarch daemon is of another version: {e}.")))
    }

    fn offered(&self, service: &str) -> Result<Looked, Error> {
        Looked::read(&self.wait::<String>(MODELS, "Offered", &(service,))?)
    }

    fn refresh_lists(&self) -> Result<(), Error> {
        self.wait(MODELS, "Refresh", &())
    }

    fn set_up(&self, new: &SetUp, key: Option<Secret>) -> Result<Looked, Error> {
        let key = key.as_ref().map_or("", Secret::reveal);
        let what = (&new.id, &new.from, &new.url, &new.api, key, new.anyway);
        Looked::read(&self.wait::<String>(MODELS, "SetUp", &what)?)
    }

    fn set_key(&self, service: &str, url: &str, key: Secret) -> Result<(), Error> {
        self.wait(MODELS, "SetKey", &(service, url, key.reveal()))
    }

    fn confirm_service(&self, id: &str, url: &str) -> Result<(), Error> {
        self.wait(MODELS, "Confirm", &(id, url))
    }

    fn forget_service(&self, id: &str) -> Result<(), Error> {
        self.wait(MODELS, "Forget", &(id,))
    }

    fn add_model(&self, name: &str, window: Option<u64>) -> Result<(), Error> {
        self.wait(MODELS, "AddHosted", &(name, window.unwrap_or(0)))
    }

    fn remove_model(&self, name: &str) -> Result<(), Error> {
        self.wait(MODELS, "Remove", &(name,))
    }

    fn set_positions(&self, name: &str, unit: Option<Unit>) -> Result<(), Error> {
        self.wait(
            MODELS,
            "SetPositions",
            &(name, unit.map_or("", Unit::as_str)),
        )
    }

    fn check_positions(&self, name: &str) -> Result<(), Error> {
        self.wait(MODELS, "CheckPositions", &(name,))
    }

    fn search(&self, words: &str) -> Result<Vec<Repository>, Error> {
        let found: Vec<(String, u64, u64, bool)> = self.wait(MODELS, "Search", &(words,))?;
        let found = found
            .into_iter()
            .map(|(id, downloads, _, vision)| Repository {
                id,
                downloads,
                vision,
            });
        Ok(found.collect())
    }

    fn sizes(&self, repository: &str) -> Result<(Vec<Quant>, Option<u64>), Error> {
        type Files = (Vec<(String, u64, u32)>, Vec<(String, u64)>);
        let (quants, sees): Files = self.wait(MODELS, "Files", &(repository,))?;
        let quants = quants
            .into_iter()
            .map(|(name, size, files)| Quant { name, size, files });
        Ok((quants.collect(), sees.first().map(|(_, size)| *size)))
    }

    fn download(&self, repository: &str, quant: &str) -> Result<u32, Error> {
        self.call(MODELS, "Pull", &(repository, quant))
    }

    fn cancel_download(&self, job: u32) -> Result<(), Error> {
        self.call(MODELS, "Cancel", &(job,))
    }

    fn import(&self, path: &str) -> Result<String, Error> {
        self.wait(MODELS, "Import", &(path, ""))
    }

    fn loaded(&self) -> Result<Option<Loaded>, Error> {
        let told: String = self.call(LOAD, "Look", &())?;
        Ok(loaded(&serde_json::from_str(&told).unwrap_or_default()))
    }

    fn rest(&self, model: &str) -> Result<(), Error> {
        self.wait(MODELS, "Rest", &(model,))
    }

    fn start(&self, model: &str) -> Result<(), Error> {
        self.wait(MODELS, "Start", &(model,))
    }

    fn program(&self) -> Result<Program, Error> {
        let told: String = self.wait(MODELS, "Program", &())?;
        serde_json::from_str(&told)
            .map_err(|e| Error::Failed(format!("The skyarch daemon is of another version: {e}.")))
    }

    fn install_program(&self) -> Result<(), Error> {
        self.wait(MODELS, "InstallProgram", &())
    }

    fn remove_program(&self) -> Result<(), Error> {
        self.wait(MODELS, "RemoveProgram", &())
    }

    fn stop_program(&self) -> Result<(), Error> {
        self.wait(MODELS, "StopProgram", &())
    }
}

fn loaded(told: &Value) -> Option<Loaded> {
    let local = &told["local"];
    let model = local["model"].as_str().filter(|model| !model.is_empty())?;
    let memory = local["memory"].as_u64();
    Some(Loaded {
        // The server knows it by its folder; the list of models has it as this service's.
        model: format!("local/{model}"),
        memory: memory.map(|memory| memory + local["graphics"].as_u64().unwrap_or(0)),
        of: told["has"].as_u64(),
    })
}

/// A stand-in: it has what it is given, and changes as asked. Downloads and installs don't move on by themselves.
#[derive(Debug, Clone, Default)]
pub struct MadeUp {
    has: Arc<Mutex<Pretended>>,
    told: Arc<Mutex<Vec<Sender<Told>>>>,
}

/// What a [`MadeUp`] has.
#[derive(Debug, Clone, Default)]
pub struct Pretended {
    /// None: the daemon isn't there.
    pub listed: Option<Listed>,
    pub services: Vec<Service>,
    pub active: String,
    pub limits: String,
    pub spend: String,
    /// What every service offers.
    pub offered: Vec<Offered>,
    /// Or what is wrong with it.
    pub wrong: Option<(Wrong, String)>,
    /// How long that takes.
    pub takes: std::time::Duration,
    pub found: Vec<Repository>,
    pub sizes: Vec<Quant>,
    pub loaded: Option<Loaded>,
    pub program: Program,
    /// What was asked, in the order it was: `add_model openai/x`. Never a key.
    pub asked: Vec<String>,
}

impl MadeUp {
    pub fn new(has: Pretended) -> MadeUp {
        MadeUp {
            has: Arc::new(Mutex::new(has)),
            told: Arc::default(),
        }
    }

    pub fn has(&self) -> MutexGuard<'_, Pretended> {
        self.has.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn listeners(&self) -> MutexGuard<'_, Vec<Sender<Told>>> {
        self.told.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tells the pages something.
    pub fn tell(&self, told: Told) {
        self.listeners()
            .retain(|to| to.send_blocking(told.clone()).is_ok());
    }

    fn now(&self) -> [Told; 3] {
        let has = self.has();
        let silent = || Error::Silent(NAME.into());
        let models = has.services.iter().flat_map(|service| {
            service.models.iter().map(|model| ModelOption {
                name: model.name.clone(),
                server: service.id.clone(),
                remote: service.id != LOCAL,
                vision: model.vision == Some(true),
            })
        });
        [
            Told::Agents(has.listed.clone().ok_or_else(silent)),
            Told::Models(models.collect(), has.active.clone()),
            Told::Usage {
                limits: has.limits.clone(),
                spend: has.spend.clone(),
            },
        ]
    }

    fn change(&self, asked: String, change: impl FnOnce(&mut Pretended)) -> Result<(), Error> {
        {
            let mut has = self.has();
            has.asked.push(asked);
            change(&mut has);
        }
        self.now().into_iter().for_each(|told| self.tell(told));
        Ok(())
    }

    fn job(&self, asked: String) -> Result<u32, Error> {
        let mut has = self.has();
        has.asked.push(asked);
        let jobs = has
            .asked
            .iter()
            .filter(|asked| asked.starts_with("install ") || asked.starts_with("download"));
        Ok(u32::try_from(jobs.count()).unwrap_or_default())
    }
}

/// How the model `name` (`server/model`) is asked for positions.
fn positions_of<'a>(
    has: &'a mut Pretended,
    name: &'a str,
) -> impl Iterator<Item = &'a mut Positions> {
    has.services
        .iter_mut()
        .flat_map(|service| &mut service.models)
        .filter(move |model| model.name == name)
        .map(|model| &mut model.positions)
}

impl Agents for MadeUp {
    fn follow(&self) -> Result<Receiver<Told>, Error> {
        let (sender, told) = async_channel::unbounded();
        for one in self.now() {
            let _ = sender.send_blocking(one);
        }
        self.listeners().push(sender);
        Ok(told)
    }

    fn refresh(&self) -> Result<(), Error> {
        self.change("refresh".into(), |_| {})?;
        self.tell(Told::Asked);
        Ok(())
    }

    fn read_limits(&self, _agent: &str) -> Result<(), Error> {
        Ok(())
    }

    fn use_for_chats(&self, agent: &str) -> Result<(), Error> {
        self.change(format!("use_for_chats {agent}"), |has| {
            if let Some(listed) = &mut has.listed {
                listed.default = agent.into();
            }
        })
    }

    fn set_defaults(&self, agent: &str, model: &str, effort: &str) -> Result<(), Error> {
        let some = |text: &str| Some(text.to_owned()).filter(|text| !text.is_empty());
        self.change(format!("set_defaults {agent} {model} {effort}"), |has| {
            let agents = has.listed.iter_mut().flat_map(|listed| &mut listed.agents);
            for one in agents.filter(|one| one.id == agent) {
                (one.default_model, one.default_effort) = (some(model), some(effort));
            }
        })
    }

    fn share_in_terminal(&self, agent: &str, on: bool) -> Result<(), Error> {
        self.change(format!("share_in_terminal {agent} {on}"), |has| {
            let agents = has.listed.iter_mut().flat_map(|listed| &mut listed.agents);
            for one in agents.filter(|one| one.id == agent) {
                (one.terminal.shared, one.terminal.copy) = (on, on && one.installed);
            }
        })
    }

    fn set_developer(&self, agent: &str, own: bool) -> Result<(), Error> {
        self.change(format!("set_developer {agent} {own}"), |has| {
            for one in has.listed.iter_mut().flat_map(|listed| &mut listed.agents) {
                one.terminal.develops = (one.id == agent).then_some(own);
            }
        })
    }

    fn use_model(&self, name: &str) -> Result<(), Error> {
        self.change(format!("use_model {name}"), |has| has.active = name.into())
    }

    fn install(&self, agent: &str) -> Result<u32, Error> {
        self.job(format!("install {agent}"))
    }

    fn sign_in(&self, agent: &str) -> Result<SignIn, Error> {
        self.change(format!("sign_in {agent}"), |_| {})?;
        Err(Error::Failed("There is nobody to sign in with.".into()))
    }

    fn sign_out(&self, agent: &str, account: &str) -> Result<(), Error> {
        self.change(format!("sign_out {agent} {account}"), |has| {
            let agents = has.listed.iter_mut().flat_map(|listed| &mut listed.agents);
            for one in agents.filter(|one| one.id == agent) {
                one.accounts.retain(|(id, _)| id != account);
            }
        })
    }

    fn add_provider(&self, name: &str, url: &str, variable: &str) -> Result<(), Error> {
        self.change(format!("add_provider {name} {url} {variable}"), |_| {})
    }

    fn uninstall(&self, agent: &str, everything: bool) -> Result<(), Error> {
        self.change(format!("uninstall {agent} {everything}"), |has| {
            let agents = has.listed.iter_mut().flat_map(|listed| &mut listed.agents);
            for one in agents.filter(|one| one.id == agent) {
                one.installed = false;
            }
        })
    }

    fn services(&self) -> Result<Vec<Service>, Error> {
        Ok(self.has().services.clone())
    }

    fn offered(&self, _service: &str) -> Result<Looked, Error> {
        let has = self.has().clone();
        std::thread::sleep(has.takes);
        Ok(match has.wrong {
            Some((wrong, why)) => Looked::Wrong(wrong, why),
            None => Looked::Models(has.offered),
        })
    }

    fn refresh_lists(&self) -> Result<(), Error> {
        self.has().asked.push("refresh_lists".into());
        Ok(())
    }

    fn set_up(&self, new: &SetUp, key: Option<Secret>) -> Result<Looked, Error> {
        let looked = self.offered(&new.id)?;
        let without = matches!(looked, Looked::Wrong(Wrong::NoList, _)) && new.anyway;
        if matches!(looked, Looked::Wrong(..)) && !without {
            return Ok(looked);
        }
        self.change(format!("set_up {} {}", new.id, new.url), |has| {
            if !has.services.iter().any(|one| one.id == new.id) {
                has.services.push(Service {
                    id: new.id.clone(),
                    name: new.id.clone(),
                    takes_key: key.is_some(),
                    ..Service::default()
                });
            }
            for one in has.services.iter_mut().filter(|one| one.id == new.id) {
                one.url = new.url.clone();
                one.has_key = one.takes_key;
                one.needs = None;
            }
        })?;
        Ok(match without {
            true => Looked::Models(Vec::new()),
            false => looked,
        })
    }

    fn set_key(&self, service: &str, url: &str, key: Secret) -> Result<(), Error> {
        self.change(format!("set_key {service} {url}"), |has| {
            for one in has.services.iter_mut().filter(|one| one.id == service) {
                one.has_key = !key.reveal().is_empty();
            }
        })
    }

    fn confirm_service(&self, id: &str, url: &str) -> Result<(), Error> {
        self.change(format!("confirm_service {id} {url}"), |has| {
            for one in has.services.iter_mut().filter(|one| one.id == id) {
                one.needs = None;
            }
        })
    }

    fn forget_service(&self, id: &str) -> Result<(), Error> {
        self.change(format!("forget_service {id}"), |has| {
            has.services.retain(|one| one.known || one.id != id);
            for one in has.services.iter_mut().filter(|one| one.id == id) {
                one.has_key = false;
                one.models.clear();
            }
        })
    }

    fn add_model(&self, name: &str, window: Option<u64>) -> Result<(), Error> {
        self.change(format!("add_model {name}"), |has| {
            let Some((service, model)) = name.split_once('/') else {
                return;
            };
            for one in has.services.iter_mut().filter(|one| one.id == service) {
                one.models.push(ServiceModel {
                    name: name.into(),
                    model: model.into(),
                    about: About {
                        window,
                        ..About::default()
                    },
                    ..ServiceModel::default()
                });
            }
        })
    }

    fn remove_model(&self, name: &str) -> Result<(), Error> {
        self.change(format!("remove_model {name}"), |has| {
            for one in &mut has.services {
                one.models.retain(|model| model.name != name);
            }
        })
    }

    fn set_positions(&self, name: &str, unit: Option<Unit>) -> Result<(), Error> {
        let what = format!("set_positions {name} {}", unit.map_or("auto", Unit::as_str));
        self.change(what, |has| {
            for one in positions_of(has, name) {
                one.used = unit.unwrap_or(one.automatic);
                one.by = match unit {
                    Some(_) => UnitBy::Person,
                    None if one.checked.is_some() => UnitBy::Check,
                    None if one.tested.is_some() => UnitBy::Tested,
                    None => UnitBy::Guess,
                };
            }
        })
    }

    fn check_positions(&self, name: &str) -> Result<(), Error> {
        self.change(format!("check_positions {name}"), |has| {
            for one in positions_of(has, name) {
                one.checked = Some(Checked {
                    thousandths: 0,
                    pixels: 4,
                    of: 4,
                    untold: None,
                });
                one.found = Some(Found::Pixels);
                one.automatic = Unit::Pixels;
                if one.by != UnitBy::Person {
                    (one.used, one.by) = (Unit::Pixels, UnitBy::Check);
                }
            }
        })
    }

    fn search(&self, _words: &str) -> Result<Vec<Repository>, Error> {
        Ok(self.has().found.clone())
    }

    fn sizes(&self, _repository: &str) -> Result<(Vec<Quant>, Option<u64>), Error> {
        Ok((self.has().sizes.clone(), None))
    }

    fn download(&self, repository: &str, quant: &str) -> Result<u32, Error> {
        self.job(format!("download {repository} {quant}"))
    }

    fn cancel_download(&self, job: u32) -> Result<(), Error> {
        self.change(format!("cancel_download {job}"), |_| {})?;
        self.tell(Told::Downloaded {
            job,
            ok: false,
            message: "stopped".into(),
        });
        Ok(())
    }

    fn import(&self, path: &str) -> Result<String, Error> {
        self.change(format!("import {path}"), |_| {})?;
        Ok("local/imported".into())
    }

    fn loaded(&self) -> Result<Option<Loaded>, Error> {
        Ok(self.has().loaded.clone())
    }

    fn rest(&self, model: &str) -> Result<(), Error> {
        self.change(format!("rest {model}"), |has| has.loaded = None)
    }

    fn start(&self, model: &str) -> Result<(), Error> {
        self.change(format!("start {model}"), |has| {
            has.loaded = Some(Loaded {
                model: format!("local/{model}"),
                ..Loaded::default()
            });
        })
    }

    fn program(&self) -> Result<Program, Error> {
        Ok(self.has().program.clone())
    }

    fn install_program(&self) -> Result<(), Error> {
        self.change("install_program".into(), |has| {
            has.program.busy = Some(Busy {
                words: "Finding out what belongs to it".into(),
                stops: true,
                ..Busy::default()
            });
        })?;
        self.tell(Told::Program(self.program()?));
        Ok(())
    }

    fn remove_program(&self) -> Result<(), Error> {
        self.change("remove_program".into(), |has| {
            has.program = Program {
                offered: true,
                ended: Some(Ended {
                    ok: true,
                    ..Ended::default()
                }),
                ..Program::default()
            };
        })?;
        self.tell(Told::Program(self.program()?));
        Ok(())
    }

    fn stop_program(&self) -> Result<(), Error> {
        self.change("stop_program".into(), |has| has.program.busy = None)?;
        self.tell(Told::Program(self.program()?));
        Ok(())
    }
}

/// The daemon's words as a sentence.
pub fn said(words: &str) -> String {
    sentence(words)
}

/// Why skyarch's daemon didn't do it. It refuses only a program that isn't its own settings.
pub(crate) fn refused(error: zbus::Error) -> Error {
    match Error::of(error, NAME) {
        Error::Refused => Error::Failed(
            "These settings aren't of the skyarch that is running. Close them, and open Settings from the Apps menu."
                .into(),
        ),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signing_in_is_a_page_or_a_command() {
        assert_eq!(
            SignIn::read(r#"{"url":"https://auth.openai.com/x"}"#),
            Ok(SignIn::Browser("https://auth.openai.com/x".into()))
        );
        let words = ["/usr/bin/skyarch", "agent", "sign-in", "claude-code"];
        assert_eq!(
            SignIn::read(r#"{"terminal":["/usr/bin/skyarch","agent","sign-in","claude-code"]}"#),
            Ok(SignIn::Terminal(words.map(str::to_owned).to_vec()))
        );
        // Only a web page is opened, and only whole commands run.
        for bad in [
            r#"{"url":"file:///etc/passwd"}"#,
            r#"{"terminal":[]}"#,
            r#"{"terminal":["claude",1]}"#,
            "",
        ] {
            assert!(SignIn::read(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_shared_model_goes_to_its_own_service() {
        let told = serde_json::json!({ "id": "codex", "name": "Codex", "models": [
            { "id": "gpt", "description": "The best" },
            { "id": "skyarch/openai/x", "description": "OpenAI, paid by use", "shared": true } ],
            "unfit": [{ "name": "Gemini 4", "why": "Doesn't work with Codex" }] });
        let codex = AgentOption::parse(&told).unwrap();
        assert_eq!(codex.service(codex.models.first()), "Codex's service");
        assert_eq!(codex.service(codex.models.last()), "OpenAI");
        assert_eq!(codex.unfit.len(), 1);
    }

    #[test]
    fn a_list_is_read_as_the_daemon_tells_it() {
        let told = r#"{"models":[{"id":"m","title":"M","about":{"window":8192,"tools":false,
            "price":{"input":3000000,"output":1},"speaks":["chat"]}},{"id":"n","about":{}}]}"#;
        let Ok(Looked::Models(models)) = Looked::read(told) else {
            panic!("{told}");
        };
        let about = &models[0].about;
        assert_eq!((about.window, about.tools), (Some(8192), Some(false)));
        assert_eq!(about.pictures, None);
        assert_eq!(models[1].about, About::default());
        let wrong = Looked::read(r#"{"wrong":"no_list","why":"None."}"#);
        assert_eq!(wrong, Ok(Looked::Wrong(Wrong::NoList, "None.".into())));
        let later = Looked::read(r#"{"wrong":"new","why":"?"}"#);
        assert_eq!(later, Ok(Looked::Wrong(Wrong::Failed, "?".into())));
        assert!(Looked::read("{}").is_err());
    }

    #[test]
    fn what_is_loaded_counts_the_graphics_cards_memory_too() {
        let told =
            serde_json::json!({ "has": 16, "local": { "model": "m", "memory": 2, "graphics": 3 } });
        let is = Loaded {
            model: "local/m".into(),
            memory: Some(5),
            of: Some(16),
        };
        assert_eq!(loaded(&told), Some(is));
        assert_eq!(
            loaded(&serde_json::json!({ "local": { "model": "" } })),
            None
        );
        assert_eq!(loaded(&serde_json::json!({ "local": null })), None);
    }

    #[test]
    fn a_service_is_added_once_something_of_it_is_kept() {
        let known = Service {
            known: true,
            ..Service::default()
        };
        assert!(!known.is_added());
        assert!(
            Service {
                has_key: true,
                ..known.clone()
            }
            .is_added()
        );
        assert!(Service::default().is_added());
    }
}
