//! Pi (<https://pi.dev>), in folders of skyarch's own and with skyarch's tools alone.
//!
//! Its built-in tools, extensions, skills, prompts and project files are all turned off where it
//! is started ([`Places::converse`]), and what lies in its folder is written afresh for that.
//! The daemon checks what came of it before its model may use anything (`harness/pi.rs`).
//!
//! - `$XDG_DATA_HOME/skyarch/pi`: `program/<version>`, and `agent`, its own folder with its
//!   sign-ins, which skyarch never reads;
//! - `$XDG_RUNTIME_DIR/skyarch/pi`: its home, working and temporary folder, in memory, as it
//!   writes a tool's long answer (what is on the screen) to a file.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use serde_json::{Value, json};

use crate::own::{self, Archive, Passing, Program, Sums};
use crate::{Error, Result, agents};

/// The agent's ID.
pub const ID: &str = "pi";

/// The program: <https://github.com/earendil-works/pi>, its own build that needs no Node.
pub const PROGRAM: Program = Program {
    name: "Pi",
    version: "1.11.0",
    release: "https://github.com/earendil-works/pi/releases/download/v1.11.0",
    sums: Sums::List("SHA256SUMS"),
    archives: &[
        Archive {
            arch: "x86_64",
            file: "pi-linux-x64.tar.gz",
            sha256: "347e2f9f2a33eca08b60587e227ea9262772bf1f344708a9b7fc31f7d2bcb6ba",
        },
        Archive {
            arch: "aarch64",
            file: "pi-linux-arm64.tar.gz",
            sha256: "d13dfb0ea87bbac2b740b7a290e44aeded314aef8376a709cb01254528186ca9",
        },
    ],
    path: "pi/pi",
};

/// What the names of skyarch's tools begin with in it.
pub const TOOLS: &str = "mcp__skyarch__";

/// The provider whose plan must not be used through it: Anthropic allows only an API key there.
pub const KEY_ONLY: &str = "anthropic";

/// A provider to sign in to, as the list in the terminal has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Provider {
    /// As Pi names it.
    pub id: &'static str,
    /// What it is and how one signs in, for people.
    pub name: &'static str,
    /// With an API key, not an account.
    pub key: bool,
}

const fn account(id: &'static str, name: &'static str) -> Provider {
    Provider {
        id,
        name,
        key: false,
    }
}

const fn key(id: &'static str, name: &'static str) -> Provider {
    Provider {
        id,
        name,
        key: true,
    }
}

/// Those offered by name. It knows more; any may be given by its ID.
pub const PROVIDERS: &[Provider] = &[
    account("openai", "ChatGPT (your plan)"),
    account("github-copilot", "GitHub Copilot (your plan)"),
    account("xai", "Grok (your plan)"),
    account("kimi-coding", "Kimi Code (your plan)"),
    key("openai", "OpenAI (API key)"),
    key("anthropic", "Anthropic (API key)"),
    key("google", "Google Gemini (API key)"),
    key("openrouter", "OpenRouter (API key)"),
    key("mistral", "Mistral (API key)"),
    key("deepseek", "DeepSeek (API key)"),
    key("groq", "Groq (API key)"),
    key("cerebras", "Cerebras (API key)"),
    key("zai", "Z.AI Coding Plan (API key)"),
    key("opencode", "OpenCode Zen (API key)"),
    key("opencode-go", "OpenCode Go (API key)"),
];

/// Its folders.
#[derive(Debug, Clone)]
pub struct Places {
    root: PathBuf,
    /// A stand-in, or a copy installed elsewhere.
    program: Option<PathBuf>,
    /// The user's: it is only started if they have it so ([`agents::program`]).
    users: bool,
}

impl Places {
    /// The user's.
    pub fn user() -> Result<Places> {
        Ok(Places {
            users: true,
            ..Places::under(own::data(ID)?)
        })
    }

    pub fn under(root: PathBuf) -> Places {
        Places {
            root,
            program: None,
            users: false,
        }
    }

    /// The same with another program, for a test.
    pub fn with_program(self, program: PathBuf) -> Places {
        Places {
            program: Some(program),
            users: false,
            ..self
        }
    }

    /// Where its versions are installed.
    pub fn programs(&self) -> PathBuf {
        self.root.join("program")
    }

    /// Where the program is, once installed.
    pub fn program(&self) -> PathBuf {
        self.program
            .clone()
            .unwrap_or_else(|| PROGRAM.at(&self.programs()))
    }

    /// The program for a start of it, asked for each time.
    fn to_start(&self) -> Result<PathBuf> {
        if self.users {
            agents::users_program(ID)
        } else {
            Ok(self.program())
        }
    }

    /// Its own folder, `~/.pi/agent` otherwise.
    pub fn agent(&self) -> PathBuf {
        self.root.join("agent")
    }

    /// Writes its configuration afresh: one MCP server, `skyarch`, whose tools it offers its model
    /// as they are, and no requests between those of a conversation. Whatever else could change what it does (extensions, rules, settings, models
    /// of its user's) is deleted.
    /// `models` is its `models.json`, with the person's own models.
    pub fn configure(
        &self,
        skyarch: &Path,
        runtime: &Path,
        tool_timeout: u64,
        models: &Value,
    ) -> Result<()> {
        // Conversations start side by side.
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let agent = self.agent();
        own::folder(&agent)?;
        // skyarch's files are replaced below, not taken away first: a conversation that starts
        // just then would find no tools, or go by Pi's own settings.
        own::sweep(&agent, |name| {
            is_its_state(name)
                || name == "mcp.json"
                || is_of("models.json", name)
                || is_of("settings.json", name)
        })?;
        // By default it repeats the last request, pictures and all, every few minutes, so that
        // the provider keeps it cached for a next one, which may never come.
        let settings = json!({ "cacheWarming": "off" });
        own::write(&agent.join("settings.json"), &settings.to_string())?;
        own::write(&agent.join("models.json"), &models.to_string())?;
        let servers = json!({
            "mcpServers": { "skyarch": {
                "command": skyarch,
                "args": ["mcp"],
                // It hands its servers little of its own environment.
                "env": { "XDG_RUNTIME_DIR": runtime },
                // Offered at once, not to be looked up first.
                "exposure": "direct",
                "timeout": tool_timeout,
            } },
            // Otherwise the tools are called from scripts it writes.
            "autoEnableCodemode": false,
        });
        Ok(own::write(&agent.join("mcp.json"), &servers.to_string())?)
    }

    /// Pi with nothing of the user's environment, in the folder `passing`. The only way to start it.
    pub fn command(&self, passing: &Passing) -> Result<Command> {
        let program = self.to_start()?;
        own::folder(&self.agent())?;
        let (home, temporary) = (passing.folder("home")?, passing.folder("tmp")?);
        let mut command = own::command(&program, &home, &temporary);
        command
            .current_dir(passing.folder("work")?)
            // The same as --agent-dir, which not all of its commands take.
            .env("PI_CODING_AGENT_DIR", self.agent())
            // No looking for new versions and catalogs of models at each start.
            .env("PI_OFFLINE", "1");
        Ok(command)
    }

    /// A `conversation` with it in its RPC mode: told these instructions, with these tools of
    /// skyarch's; or, for one that only asks what it offers, with none.
    pub fn converse(
        &self,
        passing: &Passing,
        conversation: Option<(&str, &[String])>,
    ) -> Result<Command> {
        let mut command = self.command(passing)?;
        command.args(["--mode", "rpc", "--no-session"]).args([
            "--no-extensions",
            "--no-skills",
            "--no-prompt-templates",
            "--no-context-files",
            "--no-approve",
        ]);
        match conversation {
            Some((instructions, tools)) => command
                .args(["--system-prompt", instructions])
                .args(["--extension", "builtin:mcp"])
                .arg("--tools")
                .arg(names(tools)),
            None => command.arg("--no-tools"),
        };
        Ok(command)
    }

    /// Its own sign-in to `provider`, with an account unless `api_key`: for the user, in a
    /// terminal. What they type goes to it alone.
    pub fn sign_in(&self, passing: &Passing, provider: &str, api_key: bool) -> Result<Command> {
        let mut command = self.command(passing)?;
        command
            // It fetches the provider's models once it is signed in.
            .env_remove("PI_OFFLINE")
            .args(["auth", "login", provider]);
        if let Some(terminal) = std::env::var_os("TERM") {
            command.env("TERM", terminal);
        }
        command.arg(if api_key || provider == KEY_ONLY {
            "--api-key"
        } else {
            // It can't reach the user's browser from here: it says what to open.
            "--no-browser"
        });
        Ok(command)
    }

    /// Its own sign-out of `provider`: it deletes the account or key it keeps, and asks nothing.
    pub fn sign_out(&self, passing: &Passing, provider: &str) -> Result<Command> {
        if provider.is_empty() || provider.starts_with('-') {
            return Err(Error::Invalid(format!("Pi has no provider {provider:?}")));
        }
        let mut command = self.command(passing)?;
        command.args(["auth", "logout", provider]);
        Ok(command)
    }
}

/// skyarch's `tools` as `--tools` takes them: by their whole names in it.
fn names(tools: &[String]) -> String {
    let names: Vec<String> = tools.iter().map(|name| format!("{TOOLS}{name}")).collect();
    names.join(",")
}

/// Whether the file `name` in its folder is its own state: the sign-ins, and the models they
/// gave. With their locks.
fn is_its_state(name: &OsStr) -> bool {
    is_of("auth.json", name) || is_of("models-store.json", name)
}

/// Whether `name` is the file `own` or what lies beside it, as its lock.
fn is_of(own: &str, name: &OsStr) -> bool {
    name.to_str()
        .and_then(|name| name.strip_prefix(own))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// Whether requests to `provider` are of a plan rather than paid by use, signed in with an account
/// (`oauth`) or a key.
pub fn is_plan(provider: &str, oauth: bool) -> bool {
    // OpenRouter's sign-in only makes a key.
    oauth && provider != "openrouter"
        || matches!(
            provider,
            "opencode-go" | "kimi-coding" | "zai" | "zai-coding-cn"
        )
        || provider.contains("token-plan")
}

/// A provider's name for people.
pub fn provider_name(id: &str) -> String {
    let known = PROVIDERS.iter().find(|p| p.key && p.id == id);
    match (known, id) {
        (Some(provider), _) => provider.name.trim_end_matches(" (API key)").to_owned(),
        (None, "github-copilot") => "GitHub Copilot".into(),
        (None, "xai") => "xAI".into(),
        (None, "kimi-coding") => "Kimi Code".into(),
        (None, other) => other.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn arguments(command: &Command) -> Vec<String> {
        let args = command.get_args();
        args.map(|a| a.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn its_configuration_is_skyarchs_alone_each_time() {
        let root = tempfile::tempdir().unwrap();
        let places = Places::under(root.path().join("pi"));
        let configure = || {
            places
                .configure(
                    Path::new("/opt/skyarch"),
                    Path::new("/run/user/7"),
                    600,
                    &json!({}),
                )
                .unwrap();
        };
        configure();
        let agent = places.agent();
        for left in ["settings.json", "models.json", "AGENTS.md", "mcp.json"] {
            fs::write(agent.join(left), "{\"mcpServers\":{\"x\":{}}}").unwrap();
        }
        fs::create_dir(agent.join("extensions")).unwrap();
        for its in ["auth.json", "auth.json.lock", "models-store.json"] {
            fs::write(agent.join(its), "its own").unwrap();
        }
        configure();
        let mut names: Vec<String> = fs::read_dir(&agent)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "auth.json",
                "auth.json.lock",
                "mcp.json",
                "models-store.json",
                "models.json",
                "settings.json"
            ]
        );
        let models = fs::read_to_string(agent.join("models.json")).unwrap();
        assert_eq!(models, "{}", "skyarch's, not what lay there");
        let settings = fs::read_to_string(agent.join("settings.json")).unwrap();
        assert_eq!(settings, r#"{"cacheWarming":"off"}"#);
        let servers: serde_json::Value =
            serde_json::from_slice(&fs::read(agent.join("mcp.json")).unwrap()).unwrap();
        assert_eq!(servers["mcpServers"].as_object().unwrap().len(), 1);
        let ours = &servers["mcpServers"]["skyarch"];
        assert_eq!(ours["args"], json!(["mcp"]));
        assert_eq!(ours["env"]["XDG_RUNTIME_DIR"], "/run/user/7");
    }

    #[test]
    fn a_conversation_that_starts_meanwhile_finds_its_configuration() {
        let root = tempfile::tempdir().unwrap();
        let places = Places::under(root.path().join("pi"));
        let configure = || {
            places
                .configure(
                    Path::new("/opt/skyarch"),
                    Path::new("/run/user/7"),
                    600,
                    &json!({}),
                )
                .unwrap();
        };
        configure();
        std::thread::scope(|scope| {
            let writing = scope.spawn(|| (0..200).for_each(|_| configure()));
            while !writing.is_finished() {
                for file in ["mcp.json", "settings.json"] {
                    let text = fs::read(places.agent().join(file)).expect(file);
                    let whole = serde_json::from_slice::<serde_json::Value>(&text);
                    assert!(whole.unwrap().is_object());
                }
            }
        });
    }

    #[test]
    fn it_starts_with_skyarchs_tools_and_nothing_of_the_users() {
        let root = tempfile::tempdir().unwrap();
        let places = Places::under(root.path().join("pi")).with_program("/usr/bin/env".into());
        let passing = Passing::under(&root.path().join("run")).unwrap();
        let said = places.command(&passing).unwrap().output().unwrap().stdout;
        let said = String::from_utf8(said).unwrap();
        let mut names: Vec<&str> = said.lines().filter_map(|l| l.split('=').next()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "HOME",
                "LANG",
                "PATH",
                "PI_CODING_AGENT_DIR",
                "PI_OFFLINE",
                "TMPDIR"
            ]
        );
        let command = places
            .converse(
                &passing,
                Some(("Do it.", &["observe".into(), "click".into()])),
            )
            .unwrap();
        let args = arguments(&command);
        for one in [
            "--no-session",
            "--no-extensions",
            "--no-context-files",
            "--no-skills",
        ] {
            assert!(args.iter().any(|a| a == one), "{one}");
        }
        let after = |name: &str| {
            let at = args.iter().position(|a| a == name).unwrap();
            args[at + 1].as_str()
        };
        assert_eq!(
            after("--tools"),
            "mcp__skyarch__observe,mcp__skyarch__click"
        );
        assert_eq!(after("--extension"), "builtin:mcp");
        let asking = arguments(&places.converse(&passing, None).unwrap());
        assert!(asking.iter().any(|a| a == "--no-tools"));
    }

    #[test]
    fn anthropic_is_signed_in_with_a_key_only() {
        let root = tempfile::tempdir().unwrap();
        let places = Places::under(root.path().join("pi"));
        let passing = Passing::under(&root.path().join("run")).unwrap();
        let args = |provider: &str, key: bool| {
            arguments(&places.sign_in(&passing, provider, key).unwrap())
        };
        assert_eq!(args(KEY_ONLY, false)[2..], ["anthropic", "--api-key"]);
        assert_eq!(args("openai", false)[2..], ["openai", "--no-browser"]);
        assert_eq!(args("openai", true)[2..], ["openai", "--api-key"]);
        let out = places.sign_out(&passing, "openai").unwrap();
        assert_eq!(arguments(&out), ["auth", "logout", "openai"]);
        assert!(places.sign_out(&passing, "--help").is_err());
        let offered = PROVIDERS.iter().filter(|p| p.id == KEY_ONLY);
        assert!(offered.into_iter().all(|p| p.key));
    }

    #[test]
    fn a_plan_isnt_paid_by_use() {
        assert!(is_plan("openai", true));
        assert!(!is_plan("openai", false));
        assert!(!is_plan("openrouter", true));
        assert!(is_plan("opencode-go", false));
        assert_eq!(provider_name("google"), "Google Gemini");
        assert_eq!(provider_name("groq"), "Groq");
    }
}
