//! `skyarch`: the command-line tool for the skyarch agent.
//!
//! Queries that only read (`skyarch windows`, `skyarch events`, `skyarch apps`) go to Hyprland
//! and the desktop entries directly. Everything that acts or looks at the screen goes to
//! `skyarchd` over its control socket, so it is audited, and only the daemon holds the screen
//! capture permission.

mod agent;
mod agent_usage;
mod aim;
mod coding;
mod icons;
mod models;
mod own;
mod terminal;

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use serde_json::{Value, json};
use skyarch_a11y::{A11y, Limits, States};
use skyarch_apps::{App, Apps};
use skyarch_hypr::{EventStream, Instance, Window};
use skyarch_skills::SkillKind;
use skyarch_tools::control::{Call, Client};
use skyarch_tools::{Action, Arrange, MouseButton, Point, Spot};

/// Command-line tool for the skyarch agent.
#[derive(Debug, Parser)]
#[command(name = "skyarch", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

/// What `skyarch usage` does.
#[derive(Debug, Clone, Copy, ValueEnum)]
enum UsageCommand {
    /// Show what was recorded.
    Show,
    /// Record from now on.
    On,
    /// Stop recording; what was recorded stays.
    Off,
    /// Forget what was recorded.
    Forget,
}

/// What `skyarch skills` does besides listing.
#[derive(Debug, Subcommand)]
enum SkillsCommand {
    /// A skill's header, tools and instructions, as the agent would get them.
    Show {
        /// The skill's ID, as `skyarch skills` lists it.
        id: String,
    },
    /// Turn a skill on: the shell shows everything it does, and asks you to confirm with a key
    /// press or a click.
    On {
        /// The skill's ID.
        id: String,
    },
    /// Turn a skill off.
    Off {
        /// The skill's ID.
        id: String,
    },
    /// Run one of a skill's tools, confined as the agent runs it, and print what it gives.
    Run {
        /// The skill's ID.
        id: String,
        /// The tool's name.
        tool: String,
        /// Its parameters, as a JSON object: `{"folder": "Inbox"}`.
        #[arg(default_value = "{}")]
        params: String,
    },
    /// Check a skill: its header, its tools and what they may reach. Nothing is loaded or run.
    Check {
        /// The skill's directory, or an installed skill's ID; the current directory if not given.
        skill: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum Command {
    /// List the windows; `*` marks the focused one.
    Windows {
        /// Print JSON instead of a table.
        #[arg(long)]
        json: bool,
    },
    /// List the monitors.
    Monitors {
        /// Print JSON instead of a table.
        #[arg(long)]
        json: bool,
    },
    /// Print Hyprland's events as they happen, one JSON object per line, until interrupted.
    Events,
    /// Type text into the focused window (through skyarchd), key by key on the keyboard layout;
    /// into kitty any character works. `\n` in the argument is typed as Enter only if the shell
    /// passes a real newline.
    Type {
        /// The text to type.
        text: String,
    },
    /// Press key combinations in the focused window, in order, such as `ctrl+l`, `enter`. They
    /// go to the window, not to Hyprland's key bindings.
    Key {
        /// The combinations, pressed one after another.
        #[arg(required = true)]
        combos: Vec<String>,
    },
    /// Move the pointer to a position in layout coordinates.
    Move {
        /// Horizontal position.
        x: i32,
        /// Vertical position.
        y: i32,
    },
    /// List installed applications, or those matching a query (best first).
    Apps {
        /// A name or kind, such as `firefox` or `terminal`.
        query: Option<String>,
    },
    /// Launch an application and wait until its window is open and focused.
    Launch {
        /// A name or kind, such as `firefox` or `terminal`.
        query: String,
        /// Also wait until the screen stops changing, and report when it did.
        #[arg(long)]
        settle: bool,
    },
    /// Save a screenshot of a monitor, or of one window, as PNG.
    Screenshot {
        /// Where to write the PNG.
        file: PathBuf,
        /// The monitor; the focused one if not given.
        #[arg(long, conflicts_with = "window")]
        output: Option<String>,
        /// One window alone, by its address (`skyarch windows`), even on a workspace that isn't
        /// shown.
        #[arg(long, value_name = "ADDRESS")]
        window: Option<String>,
        /// Wait until the screen has been still this many milliseconds first.
        #[arg(long, value_name = "MS")]
        settle: Option<u64>,
    },
    /// Ask the agent in words, such as "open a terminal and type hello world".
    Ask {
        /// The request; several words are joined with spaces.
        #[arg(required_unless_present = "skill")]
        words: Vec<String>,
        /// Run a skill: its first trigger is said, then the words, if any.
        #[arg(long, value_name = "ID")]
        skill: Option<String>,
    },
    /// Show how you use your apps (windows opened, time in focus, last used), as skyarchd records
    /// it on this computer only; or turn recording off or on, or forget what was recorded.
    Usage {
        #[arg(value_enum, default_value_t = UsageCommand::Show)]
        command: UsageCommand,
    },
    /// The skills: what you and packages taught the agent, each on or off.
    Skills {
        #[command(subcommand)]
        command: Option<SkillsCommand>,
    },
    /// Show what the agent would be told about a request besides the screen: the status lines and
    /// what the request's words call for. Nothing is done.
    Context {
        /// The request; several words are joined with spaces.
        #[arg(required = true)]
        words: Vec<String>,
    },
    /// The settings the agent can change, with their values; those matching the words, or all.
    Settings {
        /// A few words; none for every setting.
        words: Vec<String>,
    },
    /// Change a setting as the agent would: `skyarch set theme dark`, `skyarch set wifi off`.
    Set {
        /// The setting, as `skyarch settings` names it.
        setting: String,
        /// Its new value.
        #[arg(required = true)]
        value: Vec<String>,
    },
    /// Arrange the windows: maximize, hide, float or tile one, place it and size it, or lay out several.
    ///
    /// Windows are given by their address, as `skyarch windows` lists them.
    Arrange {
        /// The window.
        window: Option<String>,
        /// What becomes of it: maximized, normal, hidden, floating, tiled, left, right, top, bottom, center or
        /// swap.
        #[arg(long, value_parser = spot)]
        to: Option<Spot>,
        /// The window that it goes beside, or swaps with; otherwise a side is one of the workspace.
        #[arg(long)]
        beside: Option<String>,
        /// Its width, in percent of the screen.
        #[arg(long)]
        width: Option<u8>,
        /// Its height, in percent of the screen.
        #[arg(long)]
        height: Option<u8>,
        /// The workspace it goes to.
        #[arg(long)]
        workspace: Option<u32>,
        /// A column of windows from the top, apart by commas. Give one for each column, from the left.
        #[arg(long = "column")]
        columns: Vec<String>,
    },
    /// Put back the setting the agent changed last, or the windows it arranged.
    Revert,
    /// Look something up as the model would: `apps`, `windows` or `time`, and a query.
    Lookup {
        /// What to look in.
        what: String,
        /// A few words; none for everything.
        query: Vec<String>,
    },
    /// Find files: by name, kind, age, size and content, newest first. Searches home (hidden
    /// places only with --hidden; never ~/.ssh, ~/.gnupg, keyrings, browser profiles or caches).
    Find {
        /// Words of the name, or a glob such as `*.pdf`.
        name: Vec<String>,
        /// Where to look (repeatable); home if not given.
        #[arg(long = "in", value_name = "DIR")]
        roots: Vec<PathBuf>,
        /// A kind (document, pdf, image, audio, video, archive, spreadsheet, presentation, ebook,
        /// package) or a ripgrep file type (rust, py, markdown…); repeatable, any of them.
        #[arg(long = "type", short = 't', value_name = "KIND")]
        kinds: Vec<String>,
        /// Modified within this long: 30m, 6h, 2d, 3w, today, week, month, year.
        #[arg(long, value_name = "AGE")]
        since: Option<String>,
        /// At least this big: 500, 64k, 10M, 2G.
        #[arg(long, value_name = "SIZE")]
        min_size: Option<String>,
        /// At most this big.
        #[arg(long, value_name = "SIZE")]
        max_size: Option<String>,
        /// Text the file contains, case ignored.
        #[arg(long, short = 'c', value_name = "TEXT")]
        contains: Option<String>,
        /// Also hidden files and directories.
        #[arg(long)]
        hidden: bool,
        /// The most results.
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Print JSON instead of a table.
        #[arg(long)]
        json: bool,
    },
    /// Show the accessibility tree: the applications on the accessibility bus, and the controls
    /// of the focused window (or of the application named).
    A11y {
        /// The application, by name; the focused window's if not given.
        #[arg(long)]
        app: Option<String>,
        /// How deep to read.
        #[arg(long, default_value_t = 40)]
        depth: usize,
        /// Also read what isn't showing.
        #[arg(long)]
        hidden: bool,
        /// Only list the applications.
        #[arg(long)]
        apps: bool,
        /// Register for focus events first, and wait this long (ms) before reading.
        #[arg(long)]
        listen: Option<u64>,
        /// Print the controls as JSON, with screen positions.
        #[arg(long)]
        json: bool,
    },
    /// Show whether skyarchd is running, and what it holds.
    Status,
    /// The models the agent can ask: list, find and download, import, add, choose.
    Models {
        #[command(subcommand)]
        command: models::ModelsCommand,
    },
    /// A version of skyarch of your own: its source to change, and builds of that beside the official version, which
    /// stays. Without a command: which one runs, and what is different in yours.
    Own {
        #[command(subcommand)]
        command: Option<own::OwnCommand>,
    },
    /// Draw icons for the apps: for a developer agent that was started for that.
    #[command(hide = true)]
    Icons {
        #[command(subcommand)]
        command: icons::IconsCommand,
    },
    /// Which agent answers requests that need a model: skyarch's own, or a harness you
    /// installed.
    Agent {
        #[command(subcommand)]
        command: Option<agent::AgentCommand>,
    },
    /// skyarchd's MCP server on standard input and output: what a harness agent starts to use
    /// skyarch's tools.
    Mcp,
    /// What runs in the window where the agent's commands are seen: skyarchd starts it there.
    #[command(hide = true)]
    Terminal {
        /// Where skyarchd waits for it.
        socket: PathBuf,
    },
    /// Click, at a position in layout coordinates if given, otherwise where the pointer is.
    Click {
        /// Horizontal position.
        x: Option<i32>,
        /// Vertical position.
        #[arg(requires = "x")]
        y: Option<i32>,
        /// Which button.
        #[arg(long, value_enum, default_value_t = ButtonArg::Left)]
        button: ButtonArg,
    },
    /// Drag: press at one position in layout coordinates, move to another, release there.
    Drag {
        /// Where the press is, horizontally.
        from_x: i32,
        /// Where the press is, vertically.
        from_y: i32,
        /// Where the release is, horizontally.
        to_x: i32,
        /// Where the release is, vertically.
        to_y: i32,
        /// Which button.
        #[arg(long, value_enum, default_value_t = ButtonArg::Left)]
        button: ButtonArg,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ButtonArg {
    Left,
    Right,
    Middle,
}

fn spot(name: &str) -> Result<Spot, String> {
    Spot::parse(name)
        .ok_or_else(|| format!("it is one of {}", Spot::ALL.map(Spot::name).join(", ")))
}

/// Where each window is after an arrangement.
fn print_places(out: &mut impl Write, result: &Value) -> std::io::Result<()> {
    for w in result["windows"].as_array().into_iter().flatten() {
        writeln!(
            out,
            "{} {} {} on workspace {}: {}",
            w["address"].as_str().unwrap_or("?"),
            w["class"].as_str().unwrap_or("?"),
            w["title"],
            w["workspace"],
            w["place"].as_str().unwrap_or("?")
        )?;
    }
    if let Some(note) = result["arranged_note"].as_str() {
        writeln!(out, "{note}")?;
    }
    Ok(())
}

impl From<ButtonArg> for MouseButton {
    fn from(button: ButtonArg) -> MouseButton {
        match button {
            ButtonArg::Left => MouseButton::Left,
            ButtonArg::Right => MouseButton::Right,
            ButtonArg::Middle => MouseButton::Middle,
        }
    }
}

fn main() -> ExitCode {
    // The way back is always the official one's.
    if std::env::args_os()
        .nth(1)
        .is_none_or(|first| first != "own")
    {
        skyarch_own::hand_over("skyarch");
    }
    let cli = Cli::parse();
    match run(cli.command) {
        Ok(()) => ExitCode::SUCCESS,
        // Whoever read it has enough, as `head` does.
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::BrokenPipe) =>
        {
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("skyarch: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<(), Box<dyn std::error::Error>> {
    let mut out = io::stdout().lock();
    match command {
        Command::Windows { json: true } => {
            serde_json::to_writer_pretty(&mut out, &Instance::find()?.windows()?)?;
            writeln!(out)?;
        }
        Command::Windows { json: false } => print_windows(&mut out, &Instance::find()?.windows()?)?,
        Command::Monitors { json: true } => {
            serde_json::to_writer_pretty(&mut out, &Instance::find()?.monitors()?)?;
            writeln!(out)?;
        }
        Command::Monitors { json: false } => {
            writeln!(
                out,
                "  {:<12} {:>11} {:>9} {:>6}  WORKSPACE",
                "NAME", "SIZE", "AT", "SCALE"
            )?;
            for m in Instance::find()?.monitors()? {
                writeln!(
                    out,
                    "{} {:<12} {:>11} {:>9} {:>6}  {}",
                    if m.focused { '*' } else { ' ' },
                    m.name,
                    format!("{}x{}", m.width, m.height),
                    format!("{},{}", m.x, m.y),
                    m.scale,
                    m.active_workspace.name,
                )?;
            }
        }
        Command::Events => {
            for event in EventStream::connect(&Instance::find()?)? {
                serde_json::to_writer(&mut out, &event?)?;
                writeln!(out)?;
                out.flush()?;
            }
        }
        Command::Apps { query } => {
            let apps = Apps::load();
            let list: Vec<&App> = match &query {
                Some(query) => apps.matches(query),
                None => apps.all().iter().collect(),
            };
            for app in list {
                writeln!(out, "{:<36} {:<24} {}", app.id, app.name, app.exec)?;
            }
        }
        Command::Find {
            name,
            roots,
            kinds,
            since,
            min_size,
            max_size,
            contains,
            hidden,
            limit,
            json,
        } => {
            let size = |text: Option<String>| -> Result<Option<u64>, String> {
                text.map(|t| skyarch_files::parse_size(&t).ok_or(format!("{t:?} is no size")))
                    .transpose()
            };
            let modified_since = since
                .map(|t| {
                    skyarch_files::parse_age(&t)
                        .map(|age| std::time::SystemTime::now() - age)
                        .ok_or(format!("{t:?} is no age"))
                })
                .transpose()?;
            let query = skyarch_files::Query {
                roots,
                name: (!name.is_empty()).then(|| name.join(" ")),
                kinds,
                contains,
                modified_since,
                min_size: size(min_size)?,
                max_size: size(max_size)?,
                hidden,
                limit,
                time_limit: std::time::Duration::from_secs(10),
            };
            let results = skyarch_files::search(&query)?;
            if json {
                let found: Vec<Value> = results.found.iter().map(found_json).collect();
                writeln!(
                    out,
                    "{}",
                    json!({ "found": found, "more": results.more, "complete": results.complete })
                )?;
            } else {
                for f in &results.found {
                    writeln!(
                        out,
                        "{:>16}  {:>8}  {:<12}  {}",
                        skyarch_files::human_age(f.modified, std::time::SystemTime::now()),
                        skyarch_files::human_size(f.size),
                        f.kind.unwrap_or(""),
                        f.path.display()
                    )?;
                    if let Some((number, line)) = &f.line {
                        writeln!(out, "{:>40}{number}: {line}", "")?;
                    }
                }
                if results.more > 0 {
                    writeln!(
                        out,
                        "({} more; narrow the search or raise --limit)",
                        results.more
                    )?;
                }
                if !results.complete {
                    writeln!(
                        out,
                        "(stopped after {:.1} s: not every folder was searched)",
                        results.took.as_secs_f64()
                    )?;
                }
            }
        }
        Command::Usage { command } => {
            let mut usage = skyarch_apps::usage::Usage::load();
            match command {
                UsageCommand::Show => {
                    let apps = Apps::load();
                    let mut list: Vec<_> = usage.apps.iter().collect();
                    list.sort_by_key(|(_, u)| std::cmp::Reverse(u.last_used));
                    let now = std::time::SystemTime::now();
                    for (id, u) in list {
                        let name = apps.by_id(id).map_or(id.as_str(), |a| a.name.as_str());
                        writeln!(
                            out,
                            "{name:<28} {:>4} opened  {:>6} min in focus  last used {}",
                            u.opened,
                            u.focus_seconds / 60,
                            skyarch_files::human_age(u.last_used(), now)
                        )?;
                    }
                    if !usage.enabled {
                        writeln!(out, "(recording is off: skyarch usage on)")?;
                    }
                }
                UsageCommand::On | UsageCommand::Off => {
                    usage.enabled = matches!(command, UsageCommand::On);
                    usage.save()?;
                }
                UsageCommand::Forget => {
                    usage.apps.clear();
                    usage.save()?;
                }
            }
        }
        Command::Skills { command } => skills(&mut out, command)?,
        Command::Own { command } => own::run(&mut out, command)?,
        Command::Icons { command } => icons::run(&mut out, command)?,
        Command::Context { words } => {
            let r = daemon()?.call(Call::Context {
                text: words.join(" "),
            })?;
            for (tier, title) in [("status", "Status"), ("injected", "For these words")] {
                writeln!(out, "{title}:")?;
                let lines = r[tier].as_array().map(Vec::as_slice).unwrap_or_default();
                if lines.is_empty() {
                    writeln!(out, "  (nothing)")?;
                }
                for line in lines {
                    let text = line["text"].as_str().unwrap_or("");
                    let source = line["source"].as_str().unwrap_or("");
                    writeln!(out, "  [{source}] {text}")?;
                }
            }
        }
        Command::Settings { words } => {
            let r = daemon()?.call(Call::Settings {
                query: words.join(" "),
            })?;
            for s in r["settings"].as_array().into_iter().flatten() {
                let now = match (s["value"].as_str(), s["unavailable"].as_str()) {
                    (Some(value), _) => value.to_owned(),
                    (None, Some(why)) => format!("({why})"),
                    _ => String::new(),
                };
                writeln!(
                    out,
                    "{:<14} {:<12} {} ({})",
                    s["setting"].as_str().unwrap_or(""),
                    now,
                    s["title"].as_str().unwrap_or(""),
                    s["takes"].as_str().unwrap_or("")
                )?;
            }
        }
        Command::Set { setting, value } => {
            let r = act(Action::Set {
                setting,
                value: value.join(" "),
            })?;
            writeln!(
                out,
                "{}: {} (was {})",
                r["setting"].as_str().unwrap_or(""),
                r["value"].as_str().unwrap_or(""),
                r["was"].as_str().unwrap_or("")
            )?;
        }
        Command::Arrange {
            window,
            to,
            beside,
            width,
            height,
            workspace,
            columns,
        } => {
            let column = |column: &String| column.split(',').map(|w| w.trim().to_owned()).collect();
            let r = act(Action::Arrange(Arrange {
                window,
                to,
                beside,
                width,
                height,
                workspace,
                columns: columns.iter().map(column).collect(),
            }))?;
            print_places(&mut out, &r)?;
        }
        Command::Revert => {
            let r = act(Action::Revert)?;
            if r["windows"].is_array() {
                return Ok(print_places(&mut out, &r)?);
            }
            writeln!(
                out,
                "{}: {} (was {})",
                r["setting"].as_str().unwrap_or(""),
                r["value"].as_str().unwrap_or(""),
                r["was"].as_str().unwrap_or("")
            )?;
        }
        Command::Lookup { what, query } => {
            let r = daemon()?.call(Call::Lookup {
                what,
                query: query.join(" "),
            })?;
            for line in r["lines"].as_array().into_iter().flatten() {
                writeln!(out, "{}", line["text"].as_str().unwrap_or(""))?;
            }
        }
        Command::Ask { words, skill } => {
            let mut text = words.join(" ");
            let mut calls = None;
            if let Some(id) = skill {
                let found = skyarch_skills::find();
                let skill = found.get(&id).ok_or_else(|| format!("no skill {id:?}"))?;
                match skill.kind {
                    SkillKind::System => text = says(skill, &text)?,
                    SkillKind::Workflow => {
                        text = format!("/{id} {text}").trim().to_owned();
                        calls = Some(id);
                    }
                    SkillKind::Developer => {
                        return Err(format!("{id} is for developer agents").into());
                    }
                }
            }
            let r = daemon()?.call(Call::Ask { text, skill: calls })?;
            for step in r["steps"].as_array().into_iter().flatten() {
                if let Some(goal) = step["goal"].as_str() {
                    let reply = &step["model"]["reply"];
                    let said = match reply["steps"].as_array() {
                        Some(list) => {
                            let names: Vec<&str> =
                                list.iter().filter_map(|s| s["action"].as_str()).collect();
                            names.join(", ")
                        }
                        None => reply["action"].as_str().unwrap_or("?").to_owned(),
                    };
                    writeln!(
                        out,
                        "  model   {goal:?}, turn {}: {said} ({} ms)",
                        step["turn"], step["model"]["ms"]
                    )?;
                }
                if let Some(why) = step["stopped"].as_str() {
                    writeln!(out, "  stop    {why}")?;
                    continue;
                }
                let check = &step["check"];
                let check = match check["ok"].as_bool() {
                    Some(true) => Some(format!("ok: {}", check["seen"].as_str().unwrap_or("?"))),
                    Some(false) => {
                        Some(format!("failed: {}", check["why"].as_str().unwrap_or("?")))
                    }
                    None => None,
                };
                if let Some(answer) = step["answer"].as_str() {
                    writeln!(out, "  answer  {answer}")?;
                    continue;
                }
                if step["asked"] == "screenshot" {
                    writeln!(out, "  look    the model asked to see the screen")?;
                    continue;
                }
                let action = &step["action"];
                if action.is_null() {
                    // What was done without the desktop: a page read, a search, questions asked.
                    if let Some(said) = step["said"].as_str() {
                        writeln!(out, "  did     {said}")?;
                    } else if let Some(check) = check {
                        writeln!(out, "  check   {check}")?;
                    }
                    continue;
                }
                let detail = match action["action"].as_str() {
                    // A password's step has no more than these words.
                    _ if step["result"]["private"].is_string() => {
                        step["said"].as_str().unwrap_or("?").to_owned()
                    }
                    Some("type") => format!("{} characters", step["result"]["chars"]),
                    Some("activate") => {
                        let by = &step["result"]["by"];
                        match step["result"]["why"].as_str() {
                            Some(why) => format!(
                                "{} by {} ({why})",
                                action["control"].as_str().unwrap_or("?"),
                                by.as_str().unwrap_or("?")
                            ),
                            None => format!(
                                "{} by {}",
                                action["control"].as_str().unwrap_or("?"),
                                by.as_str().unwrap_or("?")
                            ),
                        }
                    }
                    Some("launch") => format!(
                        "{} ready in {} ms",
                        step["result"]["name"].as_str().unwrap_or("?"),
                        step["result"]["ready_ms"]
                    ),
                    Some("open") => format!(
                        "{} in {}: {:?}, ready in {} ms",
                        action["url"].as_str().unwrap_or("?"),
                        step["result"]["name"].as_str().unwrap_or("?"),
                        step["result"]["title"].as_str().unwrap_or("?"),
                        step["result"]["ready_ms"]
                    ),
                    Some("arrange") => step["result"]["place"].as_str().unwrap_or("?").to_owned(),
                    Some("revert") if step["result"]["arranged_back"] == true => {
                        "put the windows back".to_owned()
                    }
                    Some("set" | "revert") => format!(
                        "{} to {} (was {})",
                        step["result"]["setting"].as_str().unwrap_or("?"),
                        step["result"]["value"].as_str().unwrap_or("?"),
                        step["result"]["was"].as_str().unwrap_or("?")
                    ),
                    Some("tool") => format!(
                        "{}.{} gave {} bytes{}",
                        action["skill"].as_str().unwrap_or("?"),
                        action["tool"].as_str().unwrap_or("?"),
                        step["result"]["output"].as_str().map_or(0, str::len),
                        match step["result"]["code"].as_i64() {
                            Some(0) => String::new(),
                            Some(code) => format!(", exit {code}"),
                            None => ", stopped".into(),
                        }
                    ),
                    _ => action.to_string(),
                };
                writeln!(
                    out,
                    "  {:<7} {detail} ({} ms)",
                    action["action"].as_str().unwrap_or("?"),
                    step["result"]["ms"]
                )?;
                if let Some(check) = check {
                    writeln!(out, "  check   {check}")?;
                }
            }
            writeln!(
                out,
                "done in {} ms ({})",
                r["ms"],
                r["planner"].as_str().unwrap_or("?")
            )?;
        }
        Command::A11y {
            app,
            depth,
            hidden,
            apps,
            listen,
            json,
        } => a11y(&mut out, app.as_deref(), depth, hidden, apps, listen, json)?,
        Command::Models { command } => models::run(command, &mut out)?,
        Command::Agent { command } => agent::run(command, &mut out)?,
        Command::Mcp => agent::mcp()?,
        Command::Terminal { socket } => terminal::run(&socket)?,
        Command::Status => {
            let hello = daemon()?.call(Call::Hello)?;
            writeln!(
                out,
                "skyarchd {} (pid {}, protocol {}) on Hyprland {}, capturing {}",
                hello["version"].as_str().unwrap_or("?"),
                hello["pid"],
                hello["protocol"],
                hello["hyprland"].as_str().unwrap_or("?"),
                list(&hello["screens"]),
            )?;
        }
        Command::Launch { query, settle } => {
            let r = act(Action::Launch { query, settle })?;
            write!(
                out,
                "{} ({}) ready in {} ms: window {} {} on workspace {}",
                r["name"].as_str().unwrap_or("?"),
                r["app"].as_str().unwrap_or("?"),
                r["ready_ms"],
                r["window"].as_str().unwrap_or("?"),
                r["title"],
                r["workspace"].as_str().unwrap_or("?"),
            )?;
            match r["settled"].as_bool() {
                Some(true) => writeln!(out, "; screen still from {} ms", r["still_ms"])?,
                Some(false) => writeln!(out, "; screen still changing after 10 s")?,
                None => writeln!(out)?,
            }
        }
        Command::Screenshot {
            file,
            output,
            window,
            settle,
        } => {
            let path = std::path::absolute(&file)?;
            let r = daemon()?.call(Call::Screenshot {
                path,
                output,
                window,
                settle_ms: settle,
            })?;
            writeln!(
                out,
                "{} {}x{}, unchanged for {} ms, saved in {} ms: {}",
                r["output"].as_str().unwrap_or("?"),
                r["width"],
                r["height"],
                r["unchanged_ms"],
                r["saved_ms"],
                file.display()
            )?;
            if r["redrawn"] == false {
                writeln!(
                    out,
                    "the hidden window drew nothing new when woken: the picture may be from when \
                     it was last shown"
                )?;
            }
        }
        Command::Type { text } => {
            act(Action::Type { text })?;
        }
        Command::Key { combos } => {
            act(Action::Key { combos })?;
        }
        Command::Move { x, y } => {
            act(Action::Move { at: Point { x, y } })?;
        }
        Command::Click { x, y, button } => {
            let at = x.zip(y).map(|(x, y)| Point { x, y });
            act(Action::Click {
                at,
                button: button.into(),
                double: false,
            })?;
        }
        Command::Drag {
            from_x,
            from_y,
            to_x,
            to_y,
            button,
        } => {
            act(Action::Drag {
                from: Point {
                    x: from_x,
                    y: from_y,
                },
                to: Point { x: to_x, y: to_y },
                button: button.into(),
            })?;
        }
    }
    Ok(())
}

/// Prints the accessibility tree (see `Command::A11y`).
fn a11y(
    out: &mut impl Write,
    app: Option<&str>,
    depth: usize,
    hidden: bool,
    apps_only: bool,
    listen: Option<u64>,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let bus = A11y::connect()?;
    if let Some(ms) = listen {
        bus.listen(&["object:state-changed:focused", "window:activate"])?;
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
    let started = std::time::Instant::now();
    let apps = bus.applications()?;
    if !json {
        writeln!(
            out,
            "{} applications on the accessibility bus ({} ms):",
            apps.len(),
            started.elapsed().as_millis()
        )?;
    }
    for a in apps.iter().filter(|_| !json) {
        writeln!(
            out,
            "  {:<28} {:<10} pid {:<7} {}",
            a.name,
            a.toolkit,
            a.pid.map(|p| p.to_string()).unwrap_or_default(),
            a.root.bus
        )?;
    }
    if apps_only {
        return Ok(());
    }
    // The window to read, and where it is on screen.
    let hyprland = Instance::find()?;
    let focused = hyprland.active_window()?;
    let target = match app {
        Some(name) => apps
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("no application named {name:?} on the accessibility bus"))?,
        None => {
            let window = focused.as_ref().ok_or("no window has focus")?;
            skyarch_a11y::owner(&apps, window.pid as u32).ok_or_else(|| {
                format!(
                    "the focused window ({}, pid {}) has no accessibility tree",
                    window.class, window.pid
                )
            })?
        }
    };
    // The focused window, if it is the target's.
    let own = focused
        .as_ref()
        .filter(|w| skyarch_a11y::owner(std::slice::from_ref(target), w.pid as u32).is_some());
    let offset = own.map(|w| (w.at[0], w.at[1]));
    // An application's children are its windows; read the active one, or all.
    let windows = bus.children(&target.root)?;
    // Without --hidden, what is outside the window is skipped too.
    let clip = own.filter(|_| !hidden).map(|w| skyarch_a11y::Extents {
        x: 0,
        y: 0,
        width: w.size[0],
        height: w.size[1],
    });
    let limits = Limits {
        depth,
        showing_only: !hidden,
        clip,
        ..Limits::default()
    };
    let mut controls = Vec::new();
    for window in windows {
        let info = bus.info(&window, 0)?;
        if !hidden && !info.states.has(States::ACTIVE) && windows_active(&bus, &target.root) {
            continue;
        }
        let walk = bus.walk(&window, limits);
        if json {
            for node in &walk.nodes {
                let rect = match (node.extents, offset) {
                    (Some(e), Some((x, y))) if e.width > 0 => {
                        json!([x + e.x, y + e.y, e.width, e.height])
                    }
                    _ => Value::Null,
                };
                controls.push(json!({
                    "depth": node.depth,
                    "role": node.role,
                    "name": node.name,
                    "states": node.states.names(),
                    "rect": rect,
                }));
            }
            continue;
        }
        writeln!(
            out,
            "\n{} {:?}: {} nodes, {} D-Bus calls, {} ms{}",
            info.role,
            info.name,
            walk.nodes.len(),
            walk.calls,
            walk.took.as_millis(),
            if walk.truncated { ", truncated" } else { "" }
        )?;
        for node in &walk.nodes {
            let at = match (node.extents, offset) {
                (Some(e), Some((x, y))) if e.width > 0 => {
                    format!(" @{},{} {}x{}", x + e.x, y + e.y, e.width, e.height)
                }
                (Some(e), None) if e.width > 0 => {
                    format!(" @win {},{} {}x{}", e.x, e.y, e.width, e.height)
                }
                _ => String::new(),
            };
            let states = node.states.names();
            let states: Vec<&str> = states.into_iter().filter(|s| *s != "showing").collect();
            // A document says where it comes from.
            let url = if node.role.starts_with("document") {
                bus.document_attributes(&node.node)
                    .ok()
                    .and_then(|a| a.get("DocURL").or(a.get("URI")).cloned())
                    .map(|u| format!(" <{u}>"))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            writeln!(
                out,
                "{}{} {:?}{}{}{url}",
                "  ".repeat(node.depth + 1),
                node.role,
                node.name,
                if states.is_empty() {
                    String::new()
                } else {
                    format!(" [{}]", states.join(","))
                },
                at
            )?;
        }
    }
    if json {
        let report = json!({
            "app": target.name,
            "toolkit": target.toolkit,
            "pid": target.pid,
            "window_at": offset.map(|(x, y)| [x, y]),
            "controls": controls,
        });
        writeln!(out, "{}", serde_json::to_string_pretty(&report)?)?;
    }
    Ok(())
}

/// Whether any of the application's windows says it is active (some toolkits never do).
fn windows_active(bus: &A11y, root: &skyarch_a11y::Node) -> bool {
    bus.children(root)
        .unwrap_or_default()
        .iter()
        .any(|w| bus.info(w, 0).is_ok_and(|i| i.states.has(States::ACTIVE)))
}

/// A connection to skyarchd, as a person at the command line.
/// A found file as JSON: path, kind, size in bytes, modified time in seconds since 1970.
fn found_json(f: &skyarch_files::Found) -> Value {
    let modified = f
        .modified
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    json!({
        "path": f.path,
        "kind": f.kind,
        "size": f.size,
        "modified": modified,
        "line": f.line.as_ref().map(|(n, text)| json!({ "number": n, "text": text })),
        "contents": f.contents.map(|c| json!({
            "files": c.files,
            "folders": c.folders,
            "hidden": c.hidden,
        })),
    })
}

/// `text` after the words that a system skill is followed at.
fn says(skill: &skyarch_skills::Skill, text: &str) -> Result<String, String> {
    let trigger = skill.header.triggers.first();
    let trigger = trigger.ok_or_else(|| format!("{} has no trigger to say", skill.id))?;
    Ok(format!("{trigger} {text}").trim().to_owned())
}

/// `skyarch skills`: the list, one skill, or a check.
fn skills(
    out: &mut impl Write,
    command: Option<SkillsCommand>,
) -> Result<(), Box<dyn std::error::Error>> {
    use skyarch_skills::{Origin, Skill, State};
    let found = skyarch_skills::find();
    let state = State::load();
    match command {
        None => {
            for skill in &found.skills {
                let status = match skill.hash() {
                    Ok(hash) => state.status(skill, &hash).as_str(),
                    Err(_) => "unreadable",
                };
                let h = &skill.header;
                let mut extra = Vec::new();
                if !h.tools.is_empty() {
                    let n = h.tools.len();
                    extra.push(format!("{n} tool{}", if n == 1 { "" } else { "s" }));
                }
                if let Some(schedule) = &h.schedule {
                    extra.push(format!("runs {schedule}"));
                }
                let extra = if extra.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", extra.join(", "))
                };
                writeln!(
                    out,
                    "{:<24} {:<9} {:<7} {:<24} {}{extra}",
                    skill.id, skill.kind, skill.origin, status, h.name
                )?;
            }
            for broken in &found.broken {
                let (id, root, why) = (&broken.id, &broken.root, &broken.why);
                let (kind, origin) = (root.kind, root.origin);
                writeln!(out, "{id:<24} {kind:<9} {origin:<7} can't be read: {why}")?;
            }
            if found.skills.is_empty() && found.broken.is_empty() {
                writeln!(out, "(no skills)")?;
            }
        }
        Some(SkillsCommand::Show { id }) => {
            let skill = found.get(&id).ok_or_else(|| format!("no skill {id:?}"))?;
            let h = &skill.header;
            writeln!(
                out,
                "{} ({}, {}, {})",
                h.name, skill.id, skill.kind, skill.origin
            )?;
            writeln!(out, "{}", h.description)?;
            if !h.triggers.is_empty() {
                writeln!(out, "Said as: {}", h.triggers.join("; "))?;
            }
            if !h.apps.is_empty() {
                writeln!(out, "With: {}", h.apps.join(", "))?;
            }
            if let Some(b) = h.budget {
                let turns = b.turns.map(|t| format!("{t} turns")).into_iter();
                let seconds = b.seconds.map(|s| format!("{s} s"));
                let budget: Vec<_> = turns.chain(seconds).collect();
                writeln!(out, "Budget: {}", budget.join(", "))?;
            }
            if let Some(schedule) = &h.schedule {
                writeln!(out, "Runs: {schedule}")?;
            }
            for tool in &h.tools {
                writeln!(out, "Tool {}: {}", tool.name, tool.description)?;
                writeln!(out, "  runs {}", tool.run.join(" "))?;
                for (name, kind) in &tool.params {
                    writeln!(out, "  takes {name} ({kind:?})")?;
                }
                for (what, list) in [("reads", &tool.reads), ("writes", &tool.writes)] {
                    if !list.is_empty() {
                        writeln!(out, "  {what} {}", list.join(", "))?;
                    }
                }
                if !tool.net.is_empty() {
                    let ports: Vec<_> = tool.net.iter().map(u16::to_string).collect();
                    writeln!(out, "  connects to ports {}", ports.join(", "))?;
                }
                let tier = if tool.read_only {
                    "changes nothing"
                } else {
                    "asks first"
                };
                writeln!(out, "  {tier}")?;
            }
            for program in skill.programs() {
                writeln!(out, "Program: {}", program.display())?;
            }
            writeln!(out, "\n{}", skill.body)?;
        }
        Some(SkillsCommand::On { id }) => {
            eprintln!("Confirm in the shell…");
            let r = daemon()?.call(Call::Skill {
                skill: id,
                on: true,
            })?;
            let id = r["skill"].as_str().unwrap_or("");
            match r["was_on"].as_bool() {
                Some(true) => writeln!(out, "{id} was on already")?,
                _ => writeln!(out, "{id} is on")?,
            }
        }
        Some(SkillsCommand::Off { id }) => {
            let r = daemon()?.call(Call::Skill {
                skill: id,
                on: false,
            })?;
            let id = r["skill"].as_str().unwrap_or("");
            match r["was_on"].as_bool() {
                Some(true) => writeln!(out, "{id} is off")?,
                _ => writeln!(out, "{id} was off already")?,
            }
        }
        Some(SkillsCommand::Run { id, tool, params }) => {
            let skill = found.get(&id).ok_or_else(|| format!("no skill {id:?}"))?;
            let tool = skill
                .tool(&tool)
                .ok_or_else(|| format!("{id} has no tool {tool:?}"))?;
            let params: Value = serde_json::from_str(&params)?;
            let params = params
                .as_object()
                .ok_or("the parameters are a JSON object")?;
            let output = skyarch_skills::run::run(skill, tool, params, &|| false)?;
            write!(out, "{}", output.text)?;
            if output.cut {
                writeln!(out, "\n(cut at {} bytes)", skyarch_skills::run::MAX_OUTPUT)?;
            }
            if !output.errors.is_empty() {
                eprintln!("{}", output.errors);
            }
            if output.timed_out {
                return Err(format!("stopped after {:.1} s", output.took.as_secs_f64()).into());
            }
            if !output.succeeded() {
                return Err(format!("{} failed ({:?})", tool.name, output.code).into());
            }
        }
        Some(SkillsCommand::Check { skill }) => {
            let given = skill.unwrap_or_else(|| ".".into());
            let skill = match found.get(&given) {
                Some(skill) if !given.contains('/') && given != "." => skill.clone(),
                _ => {
                    let dir = std::path::Path::new(&given).canonicalize()?;
                    // As what it is by its place; one that is written elsewhere, as a system skill.
                    let within = dir.parent().and_then(|folder| folder.file_name());
                    let is = |kind: &SkillKind| within.is_some_and(|name| name == kind.folder());
                    let kind = SkillKind::ALL.into_iter().find(is);
                    Skill::read(&dir, kind.unwrap_or(SkillKind::System), Origin::User)?
                }
            };
            let problems = skill.problems();
            if problems.is_empty() {
                writeln!(out, "{}: fine", skill.id)?;
            } else {
                for problem in &problems {
                    writeln!(out, "{}: {problem}", skill.id)?;
                }
                let n = problems.len();
                return Err(format!("{n} problem{}", if n == 1 { "" } else { "s" }).into());
            }
        }
    }
    Ok(())
}

fn daemon() -> Result<Client, Box<dyn std::error::Error>> {
    Ok(Client::connect("cli")?)
}

/// Has skyarchd carry out `action`.
fn act(action: Action) -> Result<Value, Box<dyn std::error::Error>> {
    Ok(daemon()?.call(Call::Act { action })?)
}

/// A JSON array of strings, comma-separated.
fn list(value: &Value) -> String {
    let items: Vec<&str> = value
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if items.is_empty() {
        "nothing".into()
    } else {
        items.join(", ")
    }
}

fn print_windows(out: &mut impl Write, windows: &[Window]) -> io::Result<()> {
    writeln!(
        out,
        "  {:<16} {:>4}  {:<16} {:>11} {:>11}  TITLE",
        "ADDRESS", "WS", "CLASS", "AT", "SIZE"
    )?;
    for w in windows {
        writeln!(
            out,
            "{} {:<16} {:>4}  {:<16} {:>11} {:>11}  {}",
            if w.has_focus() { '*' } else { ' ' },
            w.address.to_string(),
            w.workspace.name,
            w.class,
            format!("{},{}", w.at[0], w.at[1]),
            format!("{}x{}", w.size[0], w.size[1]),
            w.title,
        )?;
    }
    Ok(())
}
