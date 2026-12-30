//! `skyarch models`: the models to choose from, getting more, and choosing one.

use std::io::{self, BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use clap::{Subcommand, ValueEnum};
use skyarch_models::hf::{self, Hub};
use skyarch_models::keyring::{HUGGING_FACE, Keyring};
use skyarch_models::positions::{self, By, Found, Positions};
use skyarch_models::{Api, Catalog, Coordinates, Hosted, LOCAL, Paths, Server};

/// How long the local model server may take to answer once started.
const LOCAL_START: Duration = Duration::from_secs(15);

#[derive(Debug, Subcommand)]
pub enum ModelsCommand {
    /// List the models to choose from; `*` marks the one the agent asks.
    List {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Find GGUF models on Hugging Face.
    Search {
        /// What to look for, such as "qwen3 vl".
        #[arg(required = true)]
        words: Vec<String>,
        /// How many to show.
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Show the quantisations and projectors in a Hugging Face repo.
    Files {
        /// The repo, as owner/name.
        repo: String,
    },
    /// Download a quantisation from Hugging Face, with its projector if it has one.
    Pull {
        /// The repo, as owner/name.
        repo: String,
        /// The quantisation, such as Q4_K_M (`skyarch models files` lists them).
        quant: String,
        /// The model's name; by default the repo's and the quantisation.
        #[arg(long)]
        name: Option<String>,
        /// The projector file to take; by default the most precise.
        #[arg(long)]
        mmproj: Option<String>,
    },
    /// Bring a GGUF file (or a folder of them) in as a local model; hard-linked or copied.
    Import {
        /// The file (a split file's first part) or folder.
        path: PathBuf,
        /// The model's name; by default the file's or the folder's.
        #[arg(long)]
        name: Option<String>,
        /// A projector file kept elsewhere.
        #[arg(long)]
        mmproj: Option<PathBuf>,
    },
    /// List the models a server offers (with its key from the keyring), to `add` one.
    Available {
        /// The server, such as anthropic or openrouter.
        server: String,
    },
    /// Add a hosted model to the list, as server/model: anthropic/claude-sonnet-5-5.
    Add {
        /// server/model.
        name: String,
    },
    /// Add a server with an OpenAI-compatible (or Anthropic) API, or change one added before.
    Server {
        /// Its name: the first part of its models' names.
        id: String,
        /// Its base URL, such as http://10.0.0.2:8000 (requests go to {url}/v1/...).
        url: String,
        #[arg(long, value_enum, default_value_t = ApiArg::Openai)]
        api: ApiArg,
        /// Requests carry an API key (`skyarch models key` keeps it).
        #[arg(long)]
        key: bool,
    },
    /// Keep a server's API key in the system keyring, read from standard input
    /// (`huggingface` for a Hugging Face token).
    Key {
        /// The server.
        server: String,
        /// Forget the key instead.
        #[arg(long)]
        delete: bool,
    },
    /// Make a model the one the agent asks.
    Use {
        /// server/model, as `skyarch models list` shows it.
        name: String,
    },
    /// Show or choose how a model gives positions on a screenshot, or check it.
    ///
    /// skyarch knows it of the models its makers tested. One that clicks beside everything is most likely asked in the
    /// wrong way.
    Positions {
        /// server/model, as `skyarch models list` shows it.
        name: String,
        /// What it is to be asked for; `auto` is as skyarch finds.
        #[arg(value_enum)]
        unit: Option<UnitArg>,
        /// Find it: the model clicks known places on made-up screens, in up to 36 requests, which a service charges for.
        #[arg(long, conflicts_with = "unit")]
        check: bool,
    },
    /// Delete a local model's files, or take a hosted model or a server out of the list.
    Remove {
        /// server/model, or a server's name.
        name: String,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ApiArg {
    Openai,
    Anthropic,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum UnitArg {
    Auto,
    Thousandths,
    Pixels,
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn run(command: ModelsCommand, out: &mut impl Write) -> Result<()> {
    let paths = Paths::user()?;
    match command {
        ModelsCommand::List { json } => {
            let catalog = Catalog::load(&paths)?;
            let entries = skyarch_models::list(&paths, &catalog)?;
            if json {
                writeln!(out, "{}", serde_json::to_string_pretty(&entries)?)?;
            } else if entries.is_empty() {
                writeln!(
                    out,
                    "No models yet: `skyarch models search` and `pull`, `import`, or `add`."
                )?;
            } else {
                for e in entries {
                    let mut notes = Vec::new();
                    if let Some(size) = e.size {
                        notes.push(bytes(size));
                    }
                    if e.vision == Some(true) {
                        notes.push("sees images".into());
                    }
                    if e.remote {
                        notes.push("leaves this computer".into());
                    }
                    let mark = if e.active { '*' } else { ' ' };
                    writeln!(out, "{mark} {:<48} {}", e.name, notes.join(", "))?;
                }
            }
        }
        ModelsCommand::Search { words, limit } => {
            let repos = hub().search(&words.join(" "), limit)?;
            if repos.is_empty() {
                writeln!(out, "Nothing found.")?;
            }
            for repo in repos {
                let vision = if repo.vision() { "sees images" } else { "" };
                writeln!(
                    out,
                    "{:<60} {:>10} downloads  {vision}",
                    repo.id, repo.downloads
                )?;
            }
        }
        ModelsCommand::Files { repo } => {
            let files = hub().files(&repo)?;
            let quants = hf::quants(&files);
            if quants.is_empty() {
                writeln!(out, "{repo} has no GGUF weights.")?;
            }
            for quant in quants {
                let parts = match quant.files.len() {
                    1 => String::new(),
                    n => format!("  ({n} parts)"),
                };
                writeln!(out, "{:<20} {:>10}{parts}", quant.name, bytes(quant.size()))?;
            }
            let projectors = hf::projectors(&files);
            if !projectors.is_empty() {
                writeln!(
                    out,
                    "\nProjectors (for images); the first is taken unless --mmproj says:"
                )?;
                for file in projectors {
                    writeln!(out, "  {:<40} {:>10}", file.name(), bytes(file.size))?;
                }
            }
        }
        ModelsCommand::Pull {
            repo,
            quant,
            name,
            mmproj,
        } => {
            let tty = io::stderr().is_terminal();
            let mut last = (String::new(), u64::MAX);
            let model = hub().pull(
                &paths,
                &repo,
                &quant,
                name.as_deref(),
                mmproj.as_deref(),
                &mut |p| {
                    let percent = (p.done * 100).checked_div(p.total).unwrap_or(100);
                    if tty {
                        eprint!("\r\x1b[K{} {percent}% of {}", p.file, bytes(p.total));
                    } else if last.0 != p.file || percent / 10 != last.1 / 10 {
                        eprintln!("{} {percent}% of {}", p.file, bytes(p.total));
                    }
                    last = (p.file.to_string(), percent);
                    true
                },
            );
            if tty {
                eprintln!();
            }
            let model = model?;
            writeln!(
                out,
                "{LOCAL}/{} is ready ({}).",
                model.id,
                bytes(model.size)
            )?;
        }
        ModelsCommand::Import { path, name, mmproj } => {
            let model =
                skyarch_models::local::import(&paths, &path, name.as_deref(), mmproj.as_deref())?;
            writeln!(
                out,
                "{LOCAL}/{} is ready ({}).",
                model.id,
                bytes(model.size)
            )?;
        }
        ModelsCommand::Available { server } => {
            let catalog = Catalog::load(&paths)?;
            let server = catalog
                .server(&server)
                .ok_or_else(|| format!("no server is named {server}"))?;
            for model in skyarch_models::available(&server)? {
                writeln!(out, "{}/{model}", server.id)?;
            }
        }
        ModelsCommand::Add { name } => {
            let (server, model) = name
                .split_once('/')
                .ok_or("name the model as server/model, such as anthropic/claude-sonnet-5-5")?;
            let server = Catalog::change(&paths, |catalog| {
                catalog.add_hosted(Hosted {
                    server: server.into(),
                    model: model.into(),
                    window: None,
                })?;
                Ok(catalog.server(server))
            })?;
            writeln!(out, "Added {name}.")?;
            if let Some(server) = server {
                say_what_it_needs(out, &server)?;
            }
        }
        ModelsCommand::Server { id, url, api, key } => {
            let server = Server {
                id: id.clone(),
                api: match api {
                    ApiArg::Openai => Api::OpenAi,
                    ApiArg::Anthropic => Api::Anthropic,
                },
                url: url.trim_end_matches('/').into(),
                bare: false,
                key,
            };
            Catalog::change(&paths, |catalog| catalog.add_server(server.clone()))?;
            writeln!(
                out,
                "Added the server {id}; add its models with `skyarch models add {id}/MODEL`."
            )?;
            say_what_it_needs(out, &server)?;
        }
        ModelsCommand::Key { server, delete } => {
            let catalog = Catalog::load(&paths)?;
            if server != HUGGING_FACE && catalog.server(&server).is_none() {
                return Err(format!("no server is named {server}").into());
            }
            let keyring = Keyring::open()?;
            if delete {
                let had = keyring.delete(&server)?;
                writeln!(
                    out,
                    "{}",
                    if had {
                        "Forgotten."
                    } else {
                        "There was no key."
                    }
                )?;
            } else {
                let key = read_secret(&format!("{server} key: "))?;
                if key.is_empty() {
                    return Err("no key given".into());
                }
                match catalog.server(&server) {
                    Some(server) => {
                        keyring.set_for(&server, &key)?;
                        writeln!(out, "Kept in the keyring, for {} alone.", server.url)?;
                    }
                    None => {
                        keyring.set(&server, None, &key)?;
                        writeln!(out, "Kept in the keyring.")?;
                    }
                }
            }
        }
        ModelsCommand::Use { name } => {
            let server = skyarch_models::choose(&paths, &name)?;
            writeln!(out, "The agent now asks {name}.")?;
            if server.is_remote() {
                let host = server
                    .url
                    .split_once("://")
                    .map_or(server.url.as_str(), |(_, rest)| rest)
                    .split('/')
                    .next()
                    .unwrap_or_default();
                writeln!(
                    out,
                    "Warning: {name} runs on {host}. What the agent sends it leaves this computer: \
                     your requests, screenshots, and the text of the windows it reads."
                )?;
            }
        }
        ModelsCommand::Positions { name, unit, check } => {
            if let Some(unit) = unit {
                let chosen = match unit {
                    UnitArg::Auto => None,
                    UnitArg::Thousandths => Some(Coordinates::Thousandths),
                    UnitArg::Pixels => Some(Coordinates::Pixels),
                };
                positions::choose(&paths, &name, chosen)?;
            }
            if check {
                check_positions(&paths, &name)?;
            }
            let catalog = Catalog::load(&paths)?;
            if !skyarch_models::exists(&paths, &catalog, &name)? {
                return Err(format!("{name} isn't in the list").into());
            }
            writeln!(out, "{}", told(&name, &catalog.positions_of(&name)))?;
        }
        ModelsCommand::Remove { name } => {
            if let Some(id) = name.strip_prefix(&format!("{LOCAL}/")) {
                skyarch_models::local::remove(&paths.models, id)?;
                positions::forget(&paths, &name)?;
                writeln!(out, "Deleted {name}.")?;
            } else {
                if !Catalog::change(&paths, |catalog| Ok(catalog.remove(&name)))? {
                    return Err(format!("{name} isn't in the list").into());
                }
                writeln!(out, "Removed {name}.")?;
            }
        }
    }
    Ok(())
}

/// Says why nothing is sent to `server` yet, if so.
fn say_what_it_needs(out: &mut impl Write, server: &Server) -> Result<()> {
    if let Ok(Err(why)) = Keyring::open().and_then(|keyring| keyring.standing(server)) {
        writeln!(out, "Not used yet: {}.", why.told(server))?;
    }
    Ok(())
}

/// Has the model `name` click known places, and keeps what it hits.
fn check_positions(paths: &Paths, name: &str) -> Result<()> {
    let choice =
        skyarch_models::named(paths, name)?.ok_or_else(|| format!("{name} isn't in the list"))?;
    if choice.server.id == LOCAL {
        let until = Instant::now() + LOCAL_START;
        skyarch_models::start_local_server()?;
        while skyarch_models::available(&choice.server).is_err() {
            if Instant::now() > until {
                return Err("the local model server isn't answering".into());
            }
            thread::sleep(Duration::from_millis(200));
        }
    }
    let asked = |coordinates| {
        let choice = skyarch_models::Choice {
            coordinates,
            ..choice.clone()
        };
        skyarch_models::connect(&choice, None)
    };
    let tty = io::stderr().is_terminal();
    let checked = positions::check(asked, |requests| {
        if tty {
            eprint!(
                "\r\x1b[KRequest {} of at most {}",
                requests + 1,
                positions::REQUESTS
            );
        }
        true
    });
    if tty {
        eprintln!();
    }
    Ok(positions::found(paths, name, checked?)?)
}

/// How the model `name` is asked for positions, and why so.
fn told(name: &str, positions: &Positions) -> String {
    let used = positions.used.as_str();
    let why = match (positions.by, positions.tested) {
        (By::Person, _) => "you chose it".into(),
        (By::Check, _) => "a check on this computer found it".into(),
        (By::Tested, Some("API")) => "skyarch's makers tested it".into(),
        (By::Tested, Some(precision)) => format!("skyarch's makers tested it, in {precision}"),
        (By::Tested | By::Service, _) => "all models of its maker do".into(),
        (By::Guess, _) => "most models do; nobody checked this one".into(),
    };
    let mut told = format!("{name} gives positions in {used}: {why}.");
    if positions.by == By::Person && positions.automatic != positions.used {
        told += &format!(
            " By itself skyarch would take {}.",
            positions.automatic.as_str()
        );
    }
    if let Some((checked, found)) = positions.checked.zip(positions.found) {
        told += &format!(
            "\nThe last check: {} of {} places hit in thousandths, {} in pixels{}.",
            checked.thousandths,
            checked.of,
            checked.pixels,
            match found {
                Found::Thousandths | Found::Pixels => "",
                Found::Either => ", so either will do",
                Found::Unclear => ", which is too few to tell",
            }
        );
        if let Some((thousandths, pixels)) = checked.untold {
            told += &format!(
                " Left to itself, it gave thousandths {thousandths} times and pixels {pixels} times."
            );
        }
    }
    told
}

/// A client for Hugging Face, with the token from the keyring if one is kept there.
fn hub() -> Hub {
    let token = Keyring::open()
        .and_then(|k| k.get(HUGGING_FACE))
        .ok()
        .flatten();
    Hub::new(token)
}

/// A line from standard input, not echoed when it is a terminal.
fn read_secret(prompt: &str) -> Result<String> {
    let stdin = io::stdin();
    let mut line = String::new();
    if stdin.is_terminal() {
        eprint!("{prompt}");
        let fd = rustix::stdio::stdin();
        let saved = rustix::termios::tcgetattr(fd)?;
        let mut quiet = saved.clone();
        quiet.local_modes.remove(rustix::termios::LocalModes::ECHO);
        rustix::termios::tcsetattr(fd, rustix::termios::OptionalActions::Now, &quiet)?;
        let read = stdin.lock().read_line(&mut line);
        rustix::termios::tcsetattr(fd, rustix::termios::OptionalActions::Now, &saved)?;
        eprintln!();
        read?;
    } else {
        stdin.lock().read_line(&mut line)?;
    }
    Ok(line.trim().to_string())
}

/// Bytes for people: 4.7 GB.
fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
