//! `skyarch agent`: which agent answers requests that need a model, skyarch's own or a harness
//! (Claude Code, Codex, Pi, OpenCode, Antigravity); and `skyarch mcp`, the MCP server's stdio entry
//! point a harness starts.

use std::ffi::OsString;
use std::io::{self, IsTerminal, Read, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::thread;

use crate::coding;
use clap::Subcommand;
use skyarch_models::Paths;
use skyarch_models::agents::{self, AGENTS};
use skyarch_models::own::Passing;
use skyarch_models::{antigravity, claude_code, codex, opencode, pi};

#[derive(Debug, Subcommand)]
pub enum AgentCommand {
    /// The agents, the chosen one marked (the default when no command is given).
    List,
    /// Choose the agent: `skyarch`, `claude-code`, `codex`, `pi`, `opencode` or `antigravity`. A
    /// harness must be installed, and you sign in to it yourself; skyarch never handles its credentials.
    /// It is skyarch's own copy, apart from one you install yourself: each has its own version, account,
    /// settings and history.
    Use {
        /// The agent's ID, as `skyarch agent list` shows it.
        id: String,
    },
    /// Sign in to skyarch's copy of an agent, with that agent's own sign-in. One you installed yourself
    /// isn't signed in or out by it.
    SignIn {
        /// The agent's ID: `claude-code`, `codex`, `pi`, `opencode` or `antigravity`.
        id: String,
        /// The provider to sign in to, as the agent names it; without one, it is asked for. For Claude
        /// Code the way instead: `claudeai` (a subscription, also without this), `console` or `sso`; for
        /// Codex `device`, with a code. Antigravity has none.
        provider: Option<String>,
        /// With an API key where an account would do too (Codex, Pi; OpenCode asks).
        #[arg(long)]
        api_key: bool,
    },
    /// Sign skyarch's copy of an agent out of a provider or your account. Its open chats begin anew. One
    /// you installed yourself stays signed in.
    SignOut {
        /// The agent's ID: `claude-code`, `codex`, `pi`, `opencode` or `antigravity`.
        id: String,
        /// The provider, as the agent names it; `anthropic` for Claude Code, `openai` for Codex, `google`
        /// for Antigravity.
        provider: String,
    },
    /// Leave an agent alone: skyarch doesn't start its copy any more, not even to ask what it offers.
    Off {
        /// The agent's ID: `claude-code`, `codex`, `pi`, `opencode` or `antigravity`.
        id: String,
    },
    /// Use an agent again that was turned off. It isn't made the default again.
    On {
        /// The agent's ID: `claude-code`, `codex`, `pi`, `opencode` or `antigravity`.
        id: String,
    },
    /// What is left of your Claude Code, Codex and Antigravity plans: every limit they report, as last read.
    Limits {
        /// Read them again first; it takes a few seconds, and asks no model.
        #[arg(long)]
        refresh: bool,
    },
    /// What requests to paid models cost: today, this month and in all, by model.
    Spend,
    /// Start a developer agent for your own work: your own installation if you have one, else skyarch's copy, with
    /// your sign-in and settings and nothing of skyarch's. `claude`, `codex`, `pi`, `opencode` and `agy` do this.
    Run {
        /// The agent's ID: `claude-code`, `codex`, `pi`, `opencode` or `antigravity`.
        id: String,
        /// What the agent gets, after `--`.
        #[arg(last = true)]
        arguments: Vec<OsString>,
    },
    /// The same, in a folder that it asks for first.
    Open {
        /// The agent's ID: `claude-code`, `codex`, `pi`, `opencode` or `antigravity`.
        id: String,
    },
    /// Start a developer agent with the task that you typed for it in the conversation's card.
    #[command(hide = true)]
    Begin { file: PathBuf },
    /// The models that a developer agent of yours can be started with, as JSON, for the conversation's card.
    #[command(hide = true)]
    Models {
        id: String,
        /// Your own installation, not skyarch's copy.
        #[arg(long)]
        own: bool,
    },
    /// By which a developer agent that was handed a task says how it stands.
    #[command(hide = true)]
    Tell {
        socket: PathBuf,
        stand: String,
        #[arg(long)]
        then: Option<String>,
        rest: Vec<OsString>,
    },
    /// By which Claude Code and OpenCode tell that their own turn is over, goes on, or waits for the person.
    #[command(hide = true)]
    Turn { which: String },
}

pub fn run(
    command: Option<AgentCommand>,
    out: &mut impl Write,
) -> Result<(), Box<dyn std::error::Error>> {
    let paths = Paths::user()?;
    match command.unwrap_or(AgentCommand::List) {
        AgentCommand::List => {
            let chosen = agents::chosen(&paths)?;
            for agent in AGENTS {
                let mark = if agent.id == chosen.id { '*' } else { ' ' };
                let state = if !agent.is_harness() {
                    "built in, asks the active model (skyarch models)".to_owned()
                } else {
                    match agent.installed() {
                        Some(_) if agents::is_off(&paths, agent)? => {
                            format!("turned off (`skyarch agent on {}`)", agent.id)
                        }
                        Some(path) => format!("installed at {}", path.display()),
                        None => match agent.own_copy() {
                            Some((version, Ok(place))) => {
                                format!(
                                    "not installed (version {version} goes to {})",
                                    place.display()
                                )
                            }
                            _ => "not installed".to_owned(),
                        },
                    }
                };
                writeln!(out, "{mark} {:<12} {:<12} {state}", agent.id, agent.name)?;
            }
        }
        AgentCommand::Use { id } => {
            let agent = agents::choose(&paths, &id)?;
            if agent.is_harness() {
                writeln!(
                    out,
                    "{} answers requests that need a model from now on; the rest stay with \
                     skyarch's own planner. It acts only through skyarch's tools, with the same \
                     approvals. If you haven't signed in to it yet: {}.",
                    agent.name, agent.sign_in
                )?;
            } else {
                writeln!(out, "skyarch's own agent answers requests again.")?;
            }
        }
        AgentCommand::SignIn {
            id,
            provider,
            api_key,
        } => sign_in(&paths, &id, provider, api_key)?,
        AgentCommand::SignOut { id, provider } => {
            let agent = agents::usable(&paths, &id)?;
            // The daemon does it: it has the processes that go on with the sign-in.
            zbus::blocking::Connection::session()?
                .call_method(
                    Some("ai.skyarch.Agent1"),
                    "/ai/skyarch/Agents1",
                    Some("ai.skyarch.Agents1"),
                    "SignOut",
                    &(agent.id, &provider),
                )
                .map_err(|e| match e {
                    zbus::Error::MethodError(_, Some(why), _) => why,
                    e => format!("skyarchd didn't do it ({e}); is it running?"),
                })?;
            writeln!(out, "{} is signed out of {provider}.", agent.name)?;
        }
        AgentCommand::Off { id } => {
            let was = agents::chosen(&paths)?;
            let agent = agents::turn(&paths, &id, false)?;
            // What it has running ends. A daemon that isn't there runs nothing, and one that doesn't
            // know this sees the choice at its next look.
            let _ = crate::agent_usage::tell_agents("Reread");
            writeln!(out, "skyarch doesn't start {} any more.", agent.name)?;
            if was.id == agent.id {
                writeln!(out, "skyarch's own agent answers requests again.")?;
            }
        }
        AgentCommand::On { id } => {
            let agent = agents::turn(&paths, &id, true)?;
            writeln!(out, "skyarch may start {} again.", agent.name)?;
            let chosen = agents::chosen(&paths)?;
            if chosen.id != agent.id {
                writeln!(
                    out,
                    "It isn't the default, also if it was before it was turned off: {} answers. \
                     `skyarch agent use {}` makes it the default.",
                    if chosen.is_harness() {
                        chosen.name
                    } else {
                        "skyarch's own agent"
                    },
                    agent.id
                )?;
            }
            // The daemon knows nothing of it yet; without a daemon the next one asks at its start.
            let _ = crate::agent_usage::tell_agents("Refresh");
        }
        AgentCommand::Limits { refresh } => crate::agent_usage::limits(refresh, out)?,
        AgentCommand::Spend => crate::agent_usage::spend(out)?,
        AgentCommand::Run { id, arguments } => coding::run(&paths, &id, &arguments)?,
        AgentCommand::Open { id } => coding::open(&paths, &id)?,
        AgentCommand::Begin { file } => coding::begin(&paths, &file)?,
        AgentCommand::Models { id, own } => {
            serde_json::to_writer(&mut *out, &coding::models(&paths, &id, own)?)?;
            writeln!(out)?;
        }
        AgentCommand::Tell {
            socket,
            stand,
            then,
            rest,
        } => coding::tell(&socket, &stand, then.as_deref(), &rest)?,
        AgentCommand::Turn { which } => coding::turn(&which),
    }
    Ok(())
}

/// Runs an agent's own sign-in in this terminal: what the user types goes to it, not to skyarch.
fn sign_in(
    paths: &Paths,
    id: &str,
    provider: Option<String>,
    api_key: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let agent = agents::usable(paths, id)?;
    let done = match agent.id {
        claude_code::ID => sign_in_to_claude_code(provider, api_key),
        codex::ID => sign_in_to_codex(provider, api_key),
        pi::ID => sign_in_to_pi(provider, api_key),
        opencode::ID => sign_in_to_opencode(provider),
        antigravity::ID => sign_in_to_antigravity(),
        _ => Err(match agent.sign_in {
            "" => format!("{} needs no sign-in", agent.name),
            how => format!("to sign in to {}, {how}", agent.name),
        }
        .into()),
    };
    // Started from the window, the terminal closes with this program.
    if let Err(e) = &done
        && io::stdin().is_terminal()
    {
        eprintln!("{e}\nPress Enter to close.");
        let _ = io::stdin().read_line(&mut String::new());
    }
    done
}

/// What is said before the sign-in of an agent that people also install for their own work.
fn whose(name: &str) -> String {
    format!(
        "This signs in skyarch's own copy of {name}. One you installed yourself keeps its own account, \
         and this one doesn't have that.\nYou sign in with {name} itself: skyarch never sees the \
         credentials. If it shows an address, open it in your browser.\n"
    )
}

fn sign_in_to_claude_code(
    way: Option<String>,
    api_key: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if api_key {
        return Err(
            "Claude Code gets its key by itself: `skyarch agent sign-in claude-code console`"
                .into(),
        );
    }
    println!("{}", whose(claude_code::PROGRAM.name));
    let passing = Passing::new(claude_code::ID)?;
    let status = claude_code::Places::user()?
        .sign_in(&passing, way.as_deref())?
        .status()
        .map_err(|e| format!("could not start Claude Code: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("Claude Code isn't signed in".into())
    }
}

fn sign_in_to_codex(way: Option<String>, api_key: bool) -> Result<(), Box<dyn std::error::Error>> {
    println!("{}", whose(codex::PROGRAM.name));
    if api_key && io::stdin().is_terminal() {
        println!(
            "Paste the key, then press Enter and Ctrl+D. Codex reads it, and it shows here.\n"
        );
    }
    let passing = Passing::new(codex::ID)?;
    let status = codex::Places::user()?
        .sign_in(&passing, way.as_deref(), api_key)?
        .status()
        .map_err(|e| format!("could not start Codex: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("Codex isn't signed in".into())
    }
}

fn sign_in_to_pi(
    provider: Option<String>,
    api_key: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let (provider, api_key) = match provider {
        Some(provider) => (provider, api_key),
        None => ask_provider()?,
    };
    // Its command line would take another command's option from it.
    if provider.is_empty() || provider.starts_with('-') {
        return Err("no provider given".into());
    }
    let passing = Passing::new(pi::ID)?;
    let status = pi::Places::user()?
        .sign_in(&passing, &provider, api_key)?
        .status()
        .map_err(|e| format!("could not start Pi: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("Pi isn't signed in to {provider}").into())
    }
}

fn sign_in_to_opencode(provider: Option<String>) -> Result<(), Box<dyn std::error::Error>> {
    let names: Vec<&str> = opencode::NEED_A_PACKAGE.iter().map(|(_, n)| *n).collect();
    println!(
        "OpenCode answers with the models of a provider you have an account or an API key with.\n\
         API keys are paid by use, by you. A Claude plan can't be used here: Anthropic allows it \
         only in its own programs. Nor can OpenCode's own service (Zen, Console): it could give \
         OpenCode other tools than skyarch's.\n{}\nIf it shows an address, open it in your \
         browser.\n",
        opencode::why_not_offered(&names)
    );
    let passing = Passing::new(opencode::ID)?;
    let status = opencode::Places::user()?
        .sign_in(&passing, provider.as_deref())?
        .status()
        .map_err(|e| format!("could not start OpenCode: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("OpenCode isn't signed in".into())
    }
}

/// Becomes Antigravity's own sign-in, confined as it always is. Returns only when it can't.
fn sign_in_to_antigravity() -> Result<(), Box<dyn std::error::Error>> {
    let why = antigravity::Places::user()?.sign_in()?.exec();
    Err(format!("could not start Antigravity: {why}").into())
}

/// Asks which provider Pi is to use, and whether with an API key.
fn ask_provider() -> Result<(String, bool), Box<dyn std::error::Error>> {
    println!("Pi answers with the models of a provider you have an account or an API key with:\n");
    for (n, provider) in pi::PROVIDERS.iter().enumerate() {
        println!("{:>4}. {}", n + 1, provider.name);
    }
    println!(
        "\nAPI keys are paid by use, by you. A Claude plan can't be used here: Anthropic allows it \
         only in its own programs."
    );
    print!("Which one (its number, or another provider's ID as Pi names it)? ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    pick(&answer)
}

/// The provider an answer to [`ask_provider`] names, and whether it takes an API key.
fn pick(answer: &str) -> Result<(String, bool), Box<dyn std::error::Error>> {
    let answer = answer.trim();
    match answer.parse::<usize>() {
        Ok(number) => {
            let provider = number.checked_sub(1).and_then(|at| pi::PROVIDERS.get(at));
            let provider = provider.ok_or_else(|| format!("there is no number {number}"))?;
            Ok((provider.id.to_owned(), provider.key))
        }
        Err(_) => Ok((answer.to_owned(), false)),
    }
}

/// Relays standard input and output to the daemon's MCP socket until either side closes: what
/// a harness starts as its MCP server (`skyarch mcp`). The daemon speaks MCP; this only carries
/// the bytes.
pub fn mcp() -> Result<(), Box<dyn std::error::Error>> {
    let path = skyarch_tools::control::mcp_socket_path().ok_or("XDG_RUNTIME_DIR is not set")?;
    let socket = UnixStream::connect(&path).map_err(|e| {
        format!(
            "cannot reach skyarchd's MCP server at {} ({e}); is it running?",
            path.display()
        )
    })?;
    let mut to_daemon = socket.try_clone()?;
    thread::spawn(move || {
        let _ = io::copy(&mut io::stdin().lock(), &mut to_daemon);
        let _ = to_daemon.shutdown(std::net::Shutdown::Write);
    });
    let mut from_daemon = socket;
    let mut stdout = io::stdout().lock();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = from_daemon.read(&mut buffer)?;
        if read == 0 {
            return Ok(());
        }
        stdout.write_all(&buffer[..read])?;
        stdout.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_provider_is_picked_by_number_or_by_name() {
        assert_eq!(pick("1\n").unwrap(), ("openai".into(), false));
        assert_eq!(pick(" 6 ").unwrap(), ("anthropic".into(), true));
        assert_eq!(pick("together\n").unwrap(), ("together".into(), false));
        assert!(pick("0").is_err());
        assert!(pick("99").is_err());
    }
}
