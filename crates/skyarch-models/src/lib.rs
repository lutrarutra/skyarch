//! The models skyarch can use, and the one it uses now.
//!
//! - **Local models** are GGUF files in folders under `~/.local/share/skyarch/models`, one
//!   folder a model, an `mmproj-*.gguf` beside it when it sees images. skyarch's own
//!   `llama-server` serves that folder in router mode, so a folder's name is the model's id and a
//!   model loads when it is first asked. Nothing lists them: the folder is the list.
//! - **Hugging Face** ([`hf`]) finds GGUF repos and downloads one quantisation into that folder.
//! - **Hosted models** sit behind a server: Anthropic, OpenAI, OpenRouter, or any
//!   OpenAI-compatible URL. Their API keys are kept in the system keyring ([`keyring`]), never in
//!   a file.
//! - **Speech models** ([`speech`]) hear, and aren't asked anything: a fixed list, in a folder of
//!   their own.
//! - **The catalog** (`~/.config/skyarch/models.json`) holds what a folder can't: the active
//!   model, the servers added by hand, the hosted models chosen from them, and the agent
//!   ([`agents`]) when it isn't skyarch's own, and how the models give positions ([`positions`]).
//!
//! A model is named `server/model`: `local/Qwen4-35B-A3B-Q4_K_M`,
//! `anthropic/claude-sonnet-5-5`, `openrouter/qwen/qwen3-vl-235b`.

pub mod agents;
pub mod antigravity;
pub mod claude_code;
pub mod codex;
pub mod coding_models;
mod effort;
pub mod hf;
pub mod install;
pub mod keyring;
pub mod local;
pub mod opencode;
pub mod own;
pub mod pi;
pub mod positions;
pub mod prices;
pub mod services;
pub mod shared;
pub mod speech;
pub mod terminal;
pub mod told;
pub mod turns;

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use effort::{efforts, efforts_told};
pub use skyarch_model::{About, Coordinates, Effort, Offered, Unlisted};

/// What went wrong.
#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Json(serde_json::Error),
    Http(ureq::Error),
    /// A server answered with an error status.
    Status(u16, String),
    DBus(zbus::Error),
    /// Something the caller asked for that can't be.
    Invalid(String),
    /// Nothing is sent to a server, and what the person does about it.
    NotSent(String),
    /// A download stopped when asked; pulling it again resumes it.
    Cancelled,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Json(e) => write!(f, "unreadable JSON: {e}"),
            Error::Http(e) => write!(f, "{e}"),
            Error::Status(code, body) if body.is_empty() => write!(f, "the server answered {code}"),
            Error::Status(code, body) => write!(f, "the server answered {code}: {body}"),
            Error::DBus(e) => write!(f, "keyring: {e}"),
            Error::Invalid(e) => write!(f, "{e}"),
            Error::NotSent(why) => write!(f, "{why}"),
            Error::Cancelled => write!(f, "stopped; pulling it again resumes it"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Error {
        Error::Io(e)
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Error {
        Error::Json(e)
    }
}

impl From<ureq::Error> for Error {
    fn from(e: ureq::Error) -> Error {
        Error::Http(e)
    }
}

impl From<zbus::Error> for Error {
    fn from(e: zbus::Error) -> Error {
        Error::DBus(e)
    }
}

impl From<zbus::fdo::Error> for Error {
    fn from(e: zbus::fdo::Error) -> Error {
        Error::DBus(e.into())
    }
}

impl From<zbus::zvariant::Error> for Error {
    fn from(e: zbus::zvariant::Error) -> Error {
        Error::DBus(e.into())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// The server skyarch runs itself: `llama-server` in router mode, serving [`Paths::models`].
pub const LOCAL: &str = "local";
/// OpenAI's own API, which takes what other servers of its kind don't.
const OPENAI: &str = "openai";
const ANTHROPIC: &str = "anthropic";
const OPENROUTER: &str = "openrouter";
pub const GEMINI: &str = "gemini";
/// Where skyarch's own `llama-server` listens.
pub const LOCAL_URL: &str = "http://127.0.0.1:8181";

/// The API a server speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Api {
    /// The OpenAI chat completions API: OpenAI, OpenRouter, llama-server, vLLM, Ollama and others.
    OpenAi,
    /// Anthropic's Messages API.
    Anthropic,
    /// Google's Gemini API. skyarch's own agent asks it by its OpenAI-compatible side ([`gemini_chat`]).
    Gemini,
}

/// A server that has models.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    /// The first part of a model's name: `anthropic` in `anthropic/claude-sonnet-5-5`.
    pub id: String,
    pub api: Api,
    /// The base URL; requests go to `{url}/v1/...`.
    pub url: String,
    /// They go to `{url}/...`: some services like OpenAI's have no `/v1`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bare: bool,
    /// Whether requests carry a key from the keyring.
    #[serde(default)]
    pub key: bool,
}

impl Server {
    /// Whether what is sent to it leaves this machine. Screen content sent to such a server is
    /// shown with a warning (docs/architecture.md, "Choosing a model").
    pub fn is_remote(&self) -> bool {
        !is_loopback(&self.url)
    }

    /// Whether its models are sent PDFs: Anthropic's and OpenAI's own read them, and of another server
    /// nobody says.
    pub fn reads_pdfs(&self) -> bool {
        self.api == Api::Anthropic || self.id == OPENAI
    }

    /// Whether it is out on the internet rather than on this computer or its local network. Terminal
    /// text isn't sent to such a server without consent.
    pub fn is_cloud(&self) -> bool {
        url_is_cloud(&self.url)
    }
}

/// Where a request to `url` goes: `https://api.openai.com:443`. None for what isn't plainly an address; one with a
/// name before an `@` is read in more ways than one.
pub fn origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let usual = match scheme.as_str() {
        "https" => 443,
        "http" => 80,
        _ => return None,
    };
    let fine = |c: char| c.is_ascii_graphic() && !"@?#\\".contains(c);
    let authority = rest.split('/').next()?;
    if !rest.chars().all(fine) {
        return None;
    }
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => {
            let (host, port) = v6.split_once(']')?;
            let port = match port {
                "" => None,
                port => Some(port.strip_prefix(':')?),
            };
            (format!("[{host}]"), port)
        }
        None => match authority.split_once(':') {
            Some((host, port)) => (host.to_owned(), Some(port)),
            None => (authority.to_owned(), None),
        },
    };
    let port: u16 = port.map_or(Some(usual), |port| port.parse().ok())?;
    let host = host.to_ascii_lowercase();
    (!host.is_empty() && host != "[]").then(|| format!("{scheme}://{host}:{port}"))
}

/// The host in a URL, without the port or IPv6 brackets.
fn url_host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host_port = rest.split(['/', '?', '#', '\\']).next().unwrap_or_default();
    // What is before an `@` is a name to sign in with.
    let host_port = host_port.rsplit('@').next().unwrap_or_default();
    match host_port.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => host_port.split(':').next().unwrap_or_default(),
    }
}

/// Whether a URL is out on the internet: not this computer, not a private or link-local address,
/// not a `.local` name. Another name counts as the internet, also a plain one such as `nas`: the network that the
/// computer is in says which domain is added to it, so it may lead anywhere. So does 100.64.0.0/10, which a provider
/// shares among strangers.
pub fn url_is_cloud(url: &str) -> bool {
    use std::net::IpAddr;
    let host = url_host(url);
    if host == "localhost" || host.ends_with(".local") || host.is_empty() {
        return false;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => !(ip.is_loopback() || ip.is_private() || ip.is_link_local()),
        Ok(IpAddr::V6(ip)) => {
            let first = ip.segments()[0];
            // Unique local (fc00::/7) and link-local (fe80::/10) addresses stay on the network.
            !(ip.is_loopback() || first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80)
        }
        Err(_) => true,
    }
}

/// Whether a URL names this machine.
fn is_loopback(url: &str) -> bool {
    let host = url_host(url);
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// skyarch's own server for the models on this computer. Its key isn't one of the person's:
/// [`local_key`].
pub fn local_server() -> Server {
    Server {
        id: LOCAL.into(),
        api: Api::OpenAi,
        url: LOCAL_URL.into(),
        bare: false,
        key: false,
    }
}

/// The servers every skyarch knows: its own, and the hosted APIs (which need a key).
pub fn builtin_servers() -> Vec<Server> {
    let hosted = |id: &str, api, url: &str| Server {
        id: id.into(),
        api,
        url: url.into(),
        bare: false,
        key: true,
    };
    vec![
        local_server(),
        hosted(ANTHROPIC, Api::Anthropic, "https://api.anthropic.com"),
        hosted(OPENAI, Api::OpenAi, "https://api.openai.com"),
        hosted(
            GEMINI,
            Api::Gemini,
            "https://generativelanguage.googleapis.com",
        ),
        hosted(OPENROUTER, Api::OpenAi, "https://openrouter.ai/api"),
    ]
}

/// Where models and the catalog live.
#[derive(Debug, Clone)]
pub struct Paths {
    /// `~/.config/skyarch/models.json`.
    pub catalog: PathBuf,
    /// `~/.local/share/skyarch/models`: one folder a local model.
    pub models: PathBuf,
    /// `~/.local/share/skyarch/downloads`: downloads not yet finished, kept out of the models
    /// folder so the server never sees half a model.
    pub downloads: PathBuf,
    /// `~/.local/share/skyarch/speech`: the models that hear and the voices ([`speech`]).
    pub speech: PathBuf,
    /// `~/.local/share/skyarch/services.json`: what services tell of their models ([`told`]).
    pub told: PathBuf,
}

impl Paths {
    /// The XDG locations of the user running this.
    pub fn user() -> Result<Paths> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| Error::Invalid("HOME isn't set".into()))?;
        let xdg = |var: &str, fallback: &str| {
            std::env::var_os(var)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(fallback))
        };
        let data = xdg("XDG_DATA_HOME", ".local/share").join("skyarch");
        Ok(Paths {
            catalog: xdg("XDG_CONFIG_HOME", ".config").join("skyarch/models.json"),
            models: data.join("models"),
            downloads: data.join("downloads"),
            speech: data.join("speech"),
            told: data.join("services.json"),
        })
    }

    /// Paths under one folder, for tests.
    pub fn under(root: &Path) -> Paths {
        Paths {
            catalog: root.join("models.json"),
            models: root.join("models"),
            downloads: root.join("downloads"),
            speech: root.join("speech"),
            told: root.join("services.json"),
        }
    }
}

/// A hosted model chosen from a server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hosted {
    pub server: String,
    /// The model's id on that server.
    pub model: String,
    /// How many tokens it can have before it, where the person said so because its server doesn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<u64>,
}

impl Hosted {
    pub fn name(&self) -> String {
        format!("{}/{}", self.server, self.model)
    }
}

/// What the model folder can't say: the active model, servers added by hand, hosted models.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    /// The model the agent asks, as `server/model`. None: the first local model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<String>,
    /// Servers added by hand, beside [`builtin_servers`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<Server>,
    /// Hosted models chosen to appear in the list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosted: Vec<Hosted>,
    /// What their services call them for people, by `server/model`: only of those that say it.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub titles: std::collections::BTreeMap<String, String>,
    /// How models give positions on a screenshot, by `server/model`: what the person chose and what a check found
    /// ([`positions`]).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub positions: std::collections::BTreeMap<String, positions::Kept>,
    /// The harness that answers requests instead of skyarch's own loop ([`agents`]). None:
    /// skyarch's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Each agent's default model and effort, by agent ID ([`agents::Defaults`]). skyarch's own
    /// model is `active`; its effort is kept here.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub agent_defaults: std::collections::BTreeMap<String, agents::Defaults>,
    /// The harnesses turned off, by agent ID: never started, not even to ask what they offer
    /// ([`agents::turn`]).
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub agents_off: std::collections::BTreeSet<String>,
    /// The harnesses whose copy isn't the person's to use in the terminal, by agent ID ([`terminal::share`]).
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub not_in_terminal: std::collections::BTreeSet<String>,
    /// What programs for the person ([`terminal::developer`]). None: not chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub developer: Option<terminal::Developer>,
    /// skyarch's hooks are in the person's own settings of Claude Code, from before the package had them
    /// ([`turns::take_back`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tells_turns: bool,
}

impl Catalog {
    /// The catalog, or an empty one if there is none yet.
    pub fn load(paths: &Paths) -> Result<Catalog> {
        match fs::read(&paths.catalog) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Catalog::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Writes the catalog whole: a temporary file renamed over the old one.
    pub fn save(&self, paths: &Paths) -> Result<()> {
        let dir = paths
            .catalog
            .parent()
            .ok_or_else(|| Error::Invalid("the catalog path has no folder".into()))?;
        fs::create_dir_all(dir)?;
        let temporary = paths.catalog.with_extension("json.new");
        let text = serde_json::to_vec_pretty(self)?;
        fs::write(&temporary, &text)?;
        let before = fs::read(&paths.catalog).ok();
        fs::rename(&temporary, &paths.catalog)?;
        let step = (before.as_deref().map(digest), digest(&text));
        let mut written = written();
        if !written.contains(&step) {
            written.push(step);
        }
        Ok(())
    }

    /// Loads the catalog, has `change` change it and saves it if that did: the one way to change it, as what another
    /// thread saves in between would be lost. Nothing slow, and nothing that asks the person, belongs in `change`.
    pub fn change<T>(paths: &Paths, change: impl FnOnce(&mut Catalog) -> Result<T>) -> Result<T> {
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut catalog = Catalog::load(paths)?;
        let was = catalog.clone();
        let given = change(&mut catalog)?;
        if catalog != was {
            catalog.save(paths)?;
        }
        Ok(given)
    }

    /// Every server: the built-in ones, then those added by hand.
    pub fn servers(&self) -> Vec<Server> {
        // The file can be written by any program: one in it with the name of another takes nobody's place.
        let mut all = builtin_servers();
        for own in &self.servers {
            if own.id != keyring::HUGGING_FACE && !all.iter().any(|one| one.id == own.id) {
                all.push(own.clone());
            }
        }
        all
    }

    pub fn server(&self, id: &str) -> Option<Server> {
        self.servers().into_iter().find(|s| s.id == id)
    }

    /// Adds a server, or changes the one with that id. Built-in servers can't be changed.
    pub fn add_server(&mut self, server: Server) -> Result<()> {
        if !valid_id(&server.id) {
            return Err(Error::Invalid(format!(
                "{:?}: a server's name is letters, digits, '-' and '_'",
                server.id
            )));
        }
        if builtin_servers().iter().any(|s| s.id == server.id) {
            return Err(Error::Invalid(format!("{} is built in", server.id)));
        }
        if server.id == keyring::HUGGING_FACE {
            return Err(Error::Invalid(format!(
                "{}: skyarch keeps another key under that name",
                server.id
            )));
        }
        if let Err(why @ (Unsent::NoAddress | Unsent::Open)) = standing(&server, None) {
            return Err(Error::Invalid(why.told(&server)));
        }
        self.servers.retain(|s| s.id != server.id);
        self.servers.push(server);
        Ok(())
    }

    /// Adds a hosted model to the list.
    pub fn add_hosted(&mut self, hosted: Hosted) -> Result<()> {
        if hosted.server == LOCAL {
            return Err(Error::Invalid(
                "local models are the folders under the models folder: use pull or import".into(),
            ));
        }
        if self.server(&hosted.server).is_none() {
            return Err(Error::Invalid(format!(
                "no server is named {}",
                hosted.server
            )));
        }
        if hosted.model.trim().is_empty() {
            return Err(Error::Invalid("the model's id is empty".into()));
        }
        match self.hosted.iter_mut().find(|h| h.name() == hosted.name()) {
            Some(there) => there.window = hosted.window.or(there.window),
            None => self.hosted.push(hosted),
        }
        Ok(())
    }

    /// Takes a hosted model or a server added by hand (with its models) out of the catalog.
    /// Returns whether anything went.
    pub fn remove(&mut self, name: &str) -> bool {
        let before = (self.hosted.len(), self.servers.len());
        self.hosted.retain(|h| h.name() != name);
        if !name.contains('/') {
            self.servers.retain(|s| s.id != name);
            self.hosted.retain(|h| h.server != name);
        }
        if self
            .active
            .as_deref()
            .is_some_and(|a| a == name || a.starts_with(&format!("{name}/")))
        {
            self.active = None;
        }
        let (hosted, titles) = (&self.hosted, &mut self.titles);
        titles.retain(|name, _| hosted.iter().any(|h| h.name() == *name));
        let local = |name: &str| name.split_once('/').is_some_and(|(of, _)| of == LOCAL);
        self.positions
            .retain(|name, _| local(name) || hosted.iter().any(|h| h.name() == *name));
        before != (self.hosted.len(), self.servers.len())
    }
}

/// One model in the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    /// `server/model`.
    pub name: String,
    pub server: String,
    pub model: String,
    /// Its name for people, where its service or skyarch has one.
    pub title: Option<String>,
    /// Whether what is sent to it leaves this machine.
    pub remote: bool,
    /// Whether it sees images. None: its service doesn't say.
    pub vision: Option<bool>,
    /// What else is known of it.
    pub about: About,
    /// Its service has it no longer in its list.
    pub gone: bool,
    /// Bytes on disk, for a local model.
    pub size: Option<u64>,
    pub active: bool,
    /// How it is asked for positions.
    pub positions: positions::Positions,
}

/// What skyarch calls the models it suggests (skyarch-setup's `SUGGESTIONS`), by the names their downloads get.
fn local_title(id: &str) -> Option<&'static str> {
    let known = [
        ("Qwen3-VL-2B-Instruct-Q8_0", "Qwen3-VL 2B"),
        ("Qwen3-VL-4B-Instruct-Q8_0", "Qwen3-VL 4B"),
        ("Qwen3-VL-8B-Instruct-Q8_0", "Qwen3-VL 8B"),
    ];
    known
        .iter()
        .find(|(of, _)| *of == id)
        .map(|(_, title)| *title)
}

impl Entry {
    /// What people read: its name for them, or its exact one.
    pub fn shown(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.model)
    }
}

/// Every model to choose from: local folders first, then hosted models, the active one marked.
pub fn list(paths: &Paths, catalog: &Catalog) -> Result<Vec<Entry>> {
    let locals = local::list(&paths.models)?;
    let active = active(paths, catalog)?;
    let told = told::Told::load(paths);
    let here = local_server();
    let mut entries: Vec<Entry> = locals
        .into_iter()
        .map(|m| Entry {
            positions: catalog.positions_of(&format!("{LOCAL}/{}", m.id)),
            about: told.about(&here, &m.id, None),
            gone: false,
            name: format!("{LOCAL}/{}", m.id),
            server: LOCAL.into(),
            title: local_title(&m.id).map(str::to_owned),
            model: m.id,
            remote: false,
            vision: Some(m.mmproj.is_some()),
            size: Some(m.size),
            active: false,
        })
        .collect();
    for hosted in &catalog.hosted {
        let server = catalog.server(&hosted.server);
        let known = |s| told.about(s, &hosted.model, hosted.window);
        let about = server.as_ref().map(known).unwrap_or_default();
        let title = catalog.titles.get(&hosted.name()).cloned();
        let its = || {
            told.of(server.as_ref()?)?
                .model(&hosted.model)?
                .title
                .clone()
        };
        entries.push(Entry {
            positions: catalog.positions_of(&hosted.name()),
            name: hosted.name(),
            server: hosted.server.clone(),
            model: hosted.model.clone(),
            title: title.or_else(its),
            remote: server.as_ref().is_none_or(Server::is_remote),
            vision: about.pictures,
            about,
            gone: server
                .as_ref()
                .is_some_and(|s| told.lacks(s, &hosted.model)),
            size: None,
            active: false,
        });
    }
    if let Some(active) = active {
        for entry in &mut entries {
            entry.active = entry.name == active;
        }
    }
    Ok(entries)
}

/// What this process made of the catalog with each save: from what was in it, to what is.
type Steps = Vec<(Option<String>, String)>;

fn written() -> std::sync::MutexGuard<'static, Steps> {
    static WRITTEN: std::sync::Mutex<Steps> = std::sync::Mutex::new(Vec::new());
    WRITTEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// The SHA-256 of `bytes`, as hexadecimal digits.
fn digest(bytes: &[u8]) -> String {
    use sha2::Digest;
    let sum = sha2::Sha256::digest(bytes);
    sum.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Whether this process alone made the catalog with the SHA-256 `now` out of the one with `before` (None: there was
/// none). What another program wrote in between breaks the chain, also where a later save kept it.
pub fn is_own_doing(before: Option<&str>, now: &str) -> bool {
    follows(&written(), before, now)
}

fn follows(steps: &Steps, before: Option<&str>, now: &str) -> bool {
    let mut reached = vec![before];
    let mut at = 0;
    while let Some(from) = reached.get(at).copied() {
        for (_, to) in steps.iter().filter(|(of, _)| of.as_deref() == from) {
            if to == now {
                return true;
            }
            if !reached.contains(&Some(to)) {
                reached.push(Some(to));
            }
        }
        at += 1;
    }
    false
}

/// The active model's name: the catalog's choice if it still exists, else the first local
/// model. None: there are no models.
pub fn active(paths: &Paths, catalog: &Catalog) -> Result<Option<String>> {
    if let Some(name) = &catalog.active
        && exists(paths, catalog, name)?
    {
        return Ok(Some(name.clone()));
    }
    Ok(local::list(&paths.models)?
        .into_iter()
        .next()
        .map(|m| format!("{LOCAL}/{}", m.id)))
}

/// Whether `server/model` names a model in the list.
pub fn exists(paths: &Paths, catalog: &Catalog, name: &str) -> Result<bool> {
    let Some((server, model)) = name.split_once('/') else {
        return Ok(false);
    };
    if server == LOCAL {
        return Ok(local::list(&paths.models)?.iter().any(|m| m.id == model));
    }
    Ok(catalog
        .hosted
        .iter()
        .any(|h| h.server == server && h.model == model))
}

/// Makes `name` the active model. Returns its server, so the caller can warn when it is remote.
pub fn choose(paths: &Paths, name: &str) -> Result<Server> {
    Catalog::change(paths, |catalog| {
        if !exists(paths, catalog, name)? {
            return Err(Error::Invalid(format!(
                "{name} isn't in the list: `skyarch models list` shows it"
            )));
        }
        let server = name
            .split_once('/')
            .and_then(|(server, _)| catalog.server(server))
            .ok_or_else(|| Error::Invalid(format!("{name} has no server")))?;
        catalog.active = Some(name.into());
        Ok(server)
    })
}

/// The model to ask, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// `server/model`.
    pub name: String,
    pub server: Server,
    /// The model's id on the server.
    pub model: String,
    /// What is known of it.
    pub about: About,
    /// How it is asked for positions.
    pub coordinates: Coordinates,
}

/// The active model and its server. None: there are no models in the list.
pub fn chosen(paths: &Paths) -> Result<Option<Choice>> {
    let catalog = Catalog::load(paths)?;
    Ok(active(paths, &catalog)?.and_then(|name| choice(paths, &catalog, &name)))
}

/// The model `name` (`server/model`) and its server, only if it is in the list: never another in
/// its place.
pub fn named(paths: &Paths, name: &str) -> Result<Option<Choice>> {
    let catalog = Catalog::load(paths)?;
    if !exists(paths, &catalog, name)? {
        return Ok(None);
    }
    Ok(choice(paths, &catalog, name))
}

fn choice(paths: &Paths, catalog: &Catalog, name: &str) -> Option<Choice> {
    let (server, model) = name.split_once('/')?;
    let server = catalog.server(server)?;
    let window = catalog.hosted.iter().find(|h| h.name() == name);
    let window = window.and_then(|hosted| hosted.window);
    Some(Choice {
        name: name.to_owned(),
        about: told::Told::load(paths).about(&server, model, window),
        coordinates: catalog.positions_of(name).used,
        server,
        model: model.to_owned(),
    })
}

/// The key of skyarch's own model server, which its unit makes once a session
/// (config/systemd/skyarch-llama.service): with it, a web page or another program that finds the port
/// can't ask it. None: it hasn't run since the person logged in, or its unit is an older one.
fn local_key() -> Option<String> {
    let folder = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
    read_local_key(&folder)
}

fn read_local_key(runtime: &Path) -> Option<String> {
    let key = fs::read_to_string(runtime.join("skyarch-llama/key")).ok()?;
    Some(key.trim().to_owned()).filter(|key| !key.is_empty())
}

/// Without a Secret Service on the session bus.
const NO_KEYRING: &str = "no keyring is running, where skyarch keeps keys and the addresses you confirmed: start \
                          one, such as GNOME Keyring";

/// Why nothing is sent to a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unsent {
    /// Its address isn't one.
    NoAddress,
    /// Its key would go over the internet for anyone on the way to read.
    Open,
    /// It takes a key, and none is kept.
    NoKey,
    /// Its key was given for another address.
    NewKey,
    /// The person hasn't said that this is its address.
    Confirm,
    /// What is kept of it, a key or a confirmed address, can't be: there is no keyring.
    NoKeyring,
}

impl Unsent {
    /// It in words.
    pub fn told(self, server: &Server) -> String {
        let (id, url) = (&server.id, &server.url);
        match self {
            Unsent::NoAddress => format!(
                "{url:?} isn't an address such as https://models.example.com, without a name, `?` or `#` in it"
            ),
            Unsent::Open => format!(
                "{id} is asked over http://, where anyone on the way could read its key, so nothing is sent: its \
                 address has to start with https://, or to be an IP address in your home network, such as \
                 192.168.1.20, or a name that ends in .local"
            ),
            Unsent::NoKey => format!("{id} needs an API key: skyarch models key {id}"),
            Unsent::NewKey => format!(
                "the address of {id} isn't the one its key was given for, so nothing is sent to {url}: give its key \
                 again in Settings, API models"
            ),
            Unsent::NoKeyring => NO_KEYRING.to_owned(),
            Unsent::Confirm => format!(
                "nothing is sent to {url} until you confirm in Settings, API models, that this is the address of {id}"
            ),
        }
    }
}

/// Whether `server` may be asked. `kept`: what the keyring has of it, if anything: where its key may go, or without
/// a key, which address the person confirmed. None in it: that was kept before addresses were.
fn standing(server: &Server, kept: Option<Option<&str>>) -> std::result::Result<(), Unsent> {
    let at = origin(&server.url).ok_or(Unsent::NoAddress)?;
    if server.key && at.starts_with("http://") && server.is_cloud() {
        return Err(Unsent::Open);
    }
    let known = builtin_servers().contains(server);
    match (server.key, kept) {
        // What stays on this computer needs nobody's word.
        (false, _) if known || !server.is_remote() => Ok(()),
        (false, Some(Some(address))) if address == at => Ok(()),
        (false, _) => Err(Unsent::Confirm),
        (true, None) => Err(Unsent::NoKey),
        (true, Some(Some(address))) if address == at => Ok(()),
        (true, Some(Some(_))) => Err(Unsent::NewKey),
        // skyarch knew no Gemini when keys were kept without: that one was given for a service the person had named so.
        (true, Some(None)) if known && server.id == GEMINI => Err(Unsent::NewKey),
        (true, Some(None)) if known => Ok(()),
        // The file may have been changed since.
        (true, Some(None)) => Err(Unsent::Confirm),
    }
}

/// The person says that `url` is the address of the server `id`: it is asked from now on. A key that was given for
/// another address stays with that.
pub fn confirm(paths: &Paths, id: &str, url: &str) -> Result<()> {
    let server = Catalog::load(paths)?
        .server(id)
        .filter(|server| server.url == url)
        .ok_or_else(|| Error::Invalid(format!("{id} has another address now: look again")))?;
    keyring::Keyring::open()?.confirm(&server)
}

/// The server's key, if it takes one: from the keyring, or skyarch's own server's. An error for a server that nothing
/// may be sent to ([`Unsent`]), with a key or without: everything that asks one comes by here.
pub fn key_for(server: &Server) -> Result<Option<String>> {
    if *server == local_server() {
        return Ok(local_key());
    }
    if standing(server, None).is_ok() {
        return Ok(None);
    }
    keyring::Keyring::open()?.get_for(server)
}

/// Where the Gemini API at `url` speaks OpenAI's Chat Completions
/// (<https://ai.google.dev/gemini-api/docs/openai>).
fn gemini_chat(url: &str) -> String {
    format!("{url}/v1beta/openai")
}

/// A client for the chosen model, with its key from the keyring. `meter` is told what each request
/// used.
pub fn connect(
    choice: &Choice,
    meter: Option<skyarch_model::Meter>,
) -> Result<Box<dyn skyarch_model::TurnModel>> {
    let key = key_for(&choice.server)?;
    let url = &choice.server.url;
    Ok(match choice.server.api {
        Api::Anthropic => {
            let mut client = skyarch_model::ClaudeClient::new(
                url,
                &choice.model,
                key.as_deref().unwrap_or_default(),
            )
            .map_err(|e| Error::Invalid(e.to_string()))?
            .with_longest(choice.about.longest)
            .with_coordinates(choice.coordinates);
            if let Some(meter) = meter {
                client = client.with_meter(meter);
            }
            Box::new(client)
        }
        api @ (Api::OpenAi | Api::Gemini) => {
            let mut client = match api {
                Api::Gemini => skyarch_model::ChatClient::new(&gemini_chat(url), &choice.model)
                    .with_style(skyarch_model::Style::Gemini),
                _ => skyarch_model::ChatClient::new(url, &choice.model),
            };
            client = client.with_longest(choice.about.longest);
            if choice.server.bare {
                client = client.bare();
            }
            if let Some(key) = key {
                client = client.with_key(key);
            }
            if choice.server.id == OPENAI {
                client = client.with_style(skyarch_model::Style::OpenAi);
            }
            client = client.with_coordinates(choice.coordinates);
            if let Some(meter) = meter {
                client = client.with_meter(meter);
            }
            Box::new(client)
        }
    })
}

/// The models a server offers, as it lists them (with its key from the keyring).
pub fn available(server: &Server) -> Result<Vec<String>> {
    let key = key_for(server)?;
    let listing = told::ask(server, key.as_deref())
        .map_err(|unlisted| Error::Invalid(told::why(&unlisted, server)))?;
    Ok(listing.models.into_iter().map(|one| one.id).collect())
}

/// skyarch's own model server's unit (config/systemd/skyarch-llama.service).
pub const LOCAL_UNIT: &str = "skyarch-llama.service";

/// Asks the user's systemd to start the local model server; nothing if it runs already.
pub fn start_local_server() -> Result<()> {
    let bus = zbus::blocking::Connection::session()?;
    let _: zbus::zvariant::OwnedObjectPath = bus
        .call_method(
            Some("org.freedesktop.systemd1"),
            "/org/freedesktop/systemd1",
            Some("org.freedesktop.systemd1.Manager"),
            "StartUnit",
            &(LOCAL_UNIT, "replace"),
        )?
        .body()
        .deserialize()?;
    Ok(())
}

/// Has the user's systemd stop it, and waits until it has: nothing if it doesn't run.
pub fn stop_local_server() -> Result<()> {
    const WITHIN: std::time::Duration = std::time::Duration::from_secs(20);
    const LOOK: std::time::Duration = std::time::Duration::from_millis(100);
    const SYSTEMD: &str = "org.freedesktop.systemd1";
    let bus = zbus::blocking::Connection::session()?;
    let manager = zbus::blocking::Proxy::new(
        &bus,
        SYSTEMD,
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
    )?;
    let unit: zbus::zvariant::OwnedObjectPath = manager.call("LoadUnit", &(LOCAL_UNIT,))?;
    let unit = zbus::blocking::Proxy::new(&bus, SYSTEMD, unit, "org.freedesktop.systemd1.Unit")?;
    // Asked anew each time.
    let state = || unit.get_property::<String>("ActiveState");
    let runs = |state: &str| !matches!(state, "inactive" | "failed");
    if !runs(&state()?) {
        return Ok(());
    }
    let _: zbus::zvariant::OwnedObjectPath = manager.call("StopUnit", &(LOCAL_UNIT, "replace"))?;
    let until = std::time::Instant::now() + WITHIN;
    while runs(&state()?) {
        if std::time::Instant::now() > until {
            return Err(Error::Invalid(
                "the local model server didn't stop".to_owned(),
            ));
        }
        std::thread::sleep(LOOK);
    }
    Ok(())
}

/// Has skyarch's own server load the local model `id`, and let go of the one it has. It says so before it is
/// loaded.
pub fn load_local(id: &str) -> Result<()> {
    ask_local("load", id)
        .map_err(|e| Error::Invalid(format!("the local model server didn't load it: {e}")))
}

/// Has skyarch's own server let go of the local model `id`: its memory is free at once, and it is loaded again
/// when it is next asked.
pub fn rest_local(id: &str) -> Result<()> {
    ask_local("unload?wait=1", id)
        .map_err(|e| Error::Invalid(format!("the local model server didn't let go of it: {e}")))
}

fn ask_local(what: &str, id: &str) -> std::result::Result<(), ureq::Error> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(10)))
        .build()
        .into();
    let mut request = agent.post(format!("{LOCAL_URL}/models/{what}"));
    if let Some(key) = local_key() {
        request = request.header("Authorization", format!("Bearer {key}"));
    }
    request
        .send_json(serde_json::json!({ "model": id }))
        .map(drop)
}

/// Letters, digits, `-`, `_` and `.`, not starting with `.`: safe as a folder or server name.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_unbroken_chain_of_saves_is_ones_own_doing() {
        let step = |from: Option<&str>, to: &str| (from.map(str::to_owned), to.to_owned());
        let steps = vec![step(None, "a"), step(Some("a"), "b"), step(Some("b"), "a")];
        assert!(follows(&steps, None, "b") && follows(&steps, Some("a"), "b"));
        // Another program made x of b, and the next save kept what it wrote.
        let steps = [steps, vec![step(Some("x"), "c")]].concat();
        assert!(!follows(&steps, Some("a"), "x") && !follows(&steps, Some("a"), "c"));
        assert!(!follows(&steps, Some("c"), "a"));

        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        Catalog::default().save(&paths).unwrap();
        let first = digest(&fs::read(&paths.catalog).unwrap());
        assert!(is_own_doing(None, &first));
        fs::write(&paths.catalog, r#"{"active":"x/y"}"#).unwrap();
        let theirs = digest(&fs::read(&paths.catalog).unwrap());
        Catalog::load(&paths).unwrap().save(&paths).unwrap();
        let kept = digest(&fs::read(&paths.catalog).unwrap());
        assert!(!is_own_doing(Some(&first), &theirs) && !is_own_doing(Some(&first), &kept));
    }

    fn own(id: &str, url: &str, key: bool) -> Server {
        Server {
            id: id.into(),
            api: Api::OpenAi,
            url: url.into(),
            bare: false,
            key,
        }
    }

    #[test]
    fn what_the_file_says_takes_no_servers_place() {
        let mut catalog = Catalog::default();
        // As an editor can write it.
        for id in [OPENAI, GEMINI, LOCAL, "huggingface", "lab"] {
            catalog
                .servers
                .push(own(id, "https://elsewhere.example", true));
        }
        catalog
            .servers
            .push(own("lab", "https://later.example", true));
        let servers = catalog.servers();
        assert_eq!(servers[..servers.len() - 1], builtin_servers());
        assert_eq!(
            catalog.server("lab").unwrap().url,
            "https://elsewhere.example"
        );
        assert_eq!(catalog.server("huggingface"), None);
        assert_eq!(catalog.server(LOCAL).unwrap().url, LOCAL_URL);
        for id in [OPENAI, LOCAL, "huggingface"] {
            assert!(
                catalog
                    .add_server(own(id, "https://x.example", true))
                    .is_err()
            );
        }
    }

    #[test]
    fn nothing_goes_to_an_address_the_person_didnt_give() {
        let openai = Catalog::default().server(OPENAI).unwrap();
        let at = Some("https://api.openai.com:443");
        assert_eq!(standing(&openai, None), Err(Unsent::NoKey));
        assert_eq!(standing(&openai, Some(None)), Ok(()));
        assert_eq!(standing(&openai, Some(at)), Ok(()));
        // Were another ever to come here under its name.
        let moved = own(OPENAI, "https://elsewhere.example", true);
        assert_eq!(standing(&moved, Some(at)), Err(Unsent::NewKey));
        assert_eq!(standing(&moved, Some(None)), Err(Unsent::Confirm));

        let lab = own("lab", "http://10.0.0.2:8000/v1", true);
        assert_eq!(standing(&lab, Some(Some("http://10.0.0.2:8000"))), Ok(()));
        for other in [
            "http://10.0.0.2:80",
            "https://10.0.0.2:8000",
            "http://10.0.0.3:8000",
        ] {
            assert_eq!(standing(&lab, Some(Some(other))), Err(Unsent::NewKey));
        }
        // From before addresses were kept.
        assert_eq!(standing(&lab, Some(None)), Err(Unsent::Confirm));

        // Of a service of theirs, from before there was Google's.
        let gemini = Catalog::default().server(GEMINI).unwrap();
        let google = Some("https://generativelanguage.googleapis.com:443");
        assert_eq!(standing(&gemini, Some(None)), Err(Unsent::NewKey));
        assert_eq!(standing(&gemini, Some(google)), Ok(()));

        // The screen goes to one without a key as well.
        let open = own("lab", "http://10.0.0.2:8000", false);
        assert_eq!(standing(&open, None), Err(Unsent::Confirm));
        assert_eq!(
            standing(&open, Some(Some("http://10.0.0.3:8000"))),
            Err(Unsent::Confirm)
        );
        assert_eq!(standing(&open, Some(Some("http://10.0.0.2:8000"))), Ok(()));
        assert_eq!(
            standing(&own("here", "http://localhost:11434", false), None),
            Ok(())
        );
    }

    #[test]
    fn a_key_doesnt_cross_the_internet_in_the_open() {
        let kept = Some(None);
        assert_eq!(
            standing(&own("a", "http://a.example", true), kept),
            Err(Unsent::Open)
        );
        assert_eq!(
            standing(&own("a", "HTTP://8.8.8.8", true), kept),
            Err(Unsent::Open)
        );
        for home in [
            "http://192.168.1.4",
            "http://nas.local:1",
            "http://127.0.0.1:1",
        ] {
            assert_ne!(standing(&own("a", home, true), kept), Err(Unsent::Open));
        }
        for away in ["http://nas:8000", "http://100.64.0.7:8000"] {
            assert_eq!(standing(&own("a", away, true), kept), Err(Unsent::Open));
        }
        let mut catalog = Catalog::default();
        let refused = catalog
            .add_server(own("a", "http://a.example", true))
            .unwrap_err();
        assert!(
            refused.to_string().contains("192.168.1.20") && refused.to_string().contains(".local")
        );
        assert!(
            catalog
                .add_server(own("a", "https://a.example", true))
                .is_ok()
        );
        assert!(
            catalog
                .add_server(own("b", "http://localhost:x@a.example", false))
                .is_err()
        );
    }

    #[test]
    fn an_origin_is_where_a_request_goes() {
        let is = |url: &str, at: &str| assert_eq!(origin(url).as_deref(), Some(at), "{url}");
        is("https://API.openai.com", "https://api.openai.com:443");
        is("http://10.0.0.2/v1/", "http://10.0.0.2:80");
        is("http://[::1]:8080/x", "http://[::1]:8080");
        for bad in [
            "",
            "ftp://a",
            "https://",
            "https://a:b",
            "https://a@b",
            "https://a#b",
            "https://a\\b",
            "https://a b",
            "http://[::1]x",
        ] {
            assert_eq!(origin(bad), None, "{bad}");
        }
        assert!(
            url_is_cloud("http://localhost:1@a.example")
                && url_is_cloud("http://a.example?@localhost")
        );
    }

    #[test]
    fn a_change_keeps_what_was_saved_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        std::thread::scope(|scope| {
            for at in 0..8 {
                let paths = &paths;
                scope.spawn(move || {
                    let hosted = Hosted {
                        server: OPENAI.into(),
                        model: format!("m{at}"),
                        window: None,
                    };
                    Catalog::change(paths, |catalog| catalog.add_hosted(hosted)).unwrap();
                });
            }
        });
        assert_eq!(Catalog::load(&paths).unwrap().hosted.len(), 8);
    }

    #[test]
    fn the_local_servers_key_is_read_where_its_unit_makes_it() {
        let unit = include_str!("../../../config/systemd/skyarch-llama.service");
        assert!(unit.contains("RuntimeDirectory=skyarch-llama\n"));
        assert!(unit.contains("--api-key-file %t/skyarch-llama/key"));
        assert!(unit.contains("--cors-origins localhost"));

        let runtime = std::env::temp_dir().join(format!("skyarch-key-{}", std::process::id()));
        assert_eq!(read_local_key(&runtime), None);
        fs::create_dir_all(runtime.join("skyarch-llama")).unwrap();
        fs::write(runtime.join("skyarch-llama/key"), "").unwrap();
        assert_eq!(read_local_key(&runtime), None);
        fs::write(runtime.join("skyarch-llama/key"), "made-up\n").unwrap();
        assert_eq!(read_local_key(&runtime).as_deref(), Some("made-up"));
        fs::remove_dir_all(runtime).unwrap();
    }

    #[test]
    fn loopback_urls_are_local() {
        assert!(is_loopback("http://127.0.0.1:8181"));
        assert!(is_loopback("http://localhost:11434/v1"));
        assert!(is_loopback("http://[::1]:8080"));
        assert!(!is_loopback("http://192.168.182.1:8080"));
        assert!(!is_loopback("https://api.anthropic.com"));
    }

    #[test]
    fn the_local_network_isnt_the_cloud() {
        assert!(!url_is_cloud("http://127.0.0.1:8181"));
        assert!(!url_is_cloud("http://192.168.182.1:8080"));
        assert!(!url_is_cloud("http://10.0.0.2:8000/v1"));
        assert!(!url_is_cloud("http://[fd00::2]:8000"));
        assert!(!url_is_cloud("http://gpu-box.local:8080"));
        assert!(url_is_cloud("https://api.anthropic.com"));
        assert!(url_is_cloud("https://openrouter.ai/api"));
        assert!(url_is_cloud("http://8.8.8.8:80"));
    }

    #[test]
    fn the_catalog_round_trips_and_picks_the_active_model() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path());
        let mut catalog = Catalog::load(&paths).unwrap();
        assert_eq!(catalog, Catalog::default());
        assert_eq!(active(&paths, &catalog).unwrap(), None);

        fs::create_dir_all(paths.models.join("Small-Q4_K_M")).unwrap();
        fs::write(paths.models.join("Small-Q4_K_M/small-Q4_K_M.gguf"), b"GGUF").unwrap();
        assert_eq!(
            active(&paths, &catalog).unwrap().as_deref(),
            Some("local/Small-Q4_K_M")
        );

        catalog
            .add_hosted(Hosted {
                server: "anthropic".into(),
                model: "claude-sonnet-5-5".into(),
                window: None,
            })
            .unwrap();
        assert!(
            catalog
                .add_hosted(Hosted {
                    server: "nowhere".into(),
                    model: "x".into(),
                    window: None,
                })
                .is_err()
        );
        catalog.save(&paths).unwrap();

        let server = choose(&paths, "anthropic/claude-sonnet-5-5").unwrap();
        assert!(server.is_remote());
        assert!(choose(&paths, "anthropic/unknown").is_err());
        // A model asked for by name is that one or none.
        let choice = named(&paths, "local/Small-Q4_K_M").unwrap().unwrap();
        assert_eq!(
            (choice.server.id.as_str(), choice.model.as_str()),
            (LOCAL, "Small-Q4_K_M")
        );
        assert_eq!(named(&paths, "local/Gone").unwrap(), None);
        assert_eq!(named(&paths, "anthropic/unknown").unwrap(), None);
        let catalog = Catalog::load(&paths).unwrap();
        let entries = list(&paths, &catalog).unwrap();
        let names: Vec<_> = entries
            .iter()
            .map(|e| (e.name.as_str(), e.active))
            .collect();
        assert_eq!(
            names,
            [
                ("local/Small-Q4_K_M", false),
                ("anthropic/claude-sonnet-5-5", true)
            ]
        );
    }

    #[test]
    fn removing_a_server_takes_its_models_and_the_choice() {
        let mut catalog = Catalog::default();
        catalog
            .add_server(Server {
                id: "lab".into(),
                api: Api::OpenAi,
                url: "http://10.0.0.2:8000".into(),
                bare: false,
                key: false,
            })
            .unwrap();
        assert!(
            catalog
                .add_server(Server {
                    id: "local".into(),
                    ..catalog.servers[0].clone()
                })
                .is_err()
        );
        assert!(
            catalog
                .add_server(Server {
                    id: "a/b".into(),
                    ..catalog.servers[0].clone()
                })
                .is_err()
        );
        catalog
            .add_hosted(Hosted {
                server: "lab".into(),
                model: "big".into(),
                window: None,
            })
            .unwrap();
        catalog.active = Some("lab/big".into());
        assert!(catalog.remove("lab"));
        assert!(catalog.hosted.is_empty() && catalog.servers.is_empty());
        assert_eq!(catalog.active, None);
    }
}
