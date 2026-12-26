//! OpenCode (<https://opencode.ai>), in folders of skyarch's own and with skyarch's tools alone.
//!
//! Its configuration is one text that it is given in its environment ([`configuration`]); its folder
//! for one is new and empty each time. The daemon has it say what came of that before its model may
//! use anything (`harness/opencode.rs`, [`check_configuration`], [`check_agents`]).
//!
//! - `$XDG_DATA_HOME/skyarch/opencode`: `program/<version>`; `private/opencode.db`, its database,
//!   which has its sign-ins and, while a conversation goes on, that; `cache`, the catalog of
//!   models it fetches; `unfinished`, the conversations still to be deleted;
//! - `$XDG_RUNTIME_DIR/skyarch/opencode`: all else, in memory: its pictures, logs, state, home,
//!   working and temporary folder.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use crate::own::{self, Archive, Passing, Program, Sums};
use crate::{Error, Result, agents};

/// The agent's ID.
pub const ID: &str = "opencode";
const DATABASE: &str = "opencode.db";

/// The program: <https://github.com/anomalyco/opencode>.
pub const PROGRAM: Program = Program {
    name: "OpenCode",
    version: "2.6.6",
    release: "https://github.com/anomalyco/opencode/releases/download/v2.6.6",
    sums: Sums::List("SHA256SUMS"),
    archives: &[
        Archive {
            arch: "x86_64",
            file: "opencode-linux-x64.tar.gz",
            sha256: "66c939505a2f03124afbe472501be419ab12c41458563ae09932c8bc6aa5072e",
        },
        Archive {
            arch: "aarch64",
            file: "opencode-linux-arm64.tar.gz",
            sha256: "503b9673ef2d38ff0ac9253388b9eb51a239d7d11af2fc8388d9872e0a67bba2",
        },
    ],
    path: "opencode",
};

/// The name in it of skyarch's tool `name`: its server's, then that. Only these names are allowed, not
/// all that begin like them, which another server's could.
pub fn tool(name: &str) -> String {
    format!("{AGENT}_{name}")
}

/// The provider whose plan must not be used through it: Anthropic allows only an API key there.
pub const KEY_ONLY: &str = "anthropic";

/// Whether a sign-in to `integration` has OpenCode fetch settings from there: its maker's service has
/// some for each organisation, and an address is one that gives them. They come a while after it has
/// started, again every few minutes, and go before skyarch's: agents, rules and MCP servers. An account
/// can't be told from an organisation's by what `auth list` says, a key even less, so skyarch uses none.
/// It takes `https:example.com` for an address too; no provider has a colon in its ID.
pub fn brings_settings(integration: &str) -> bool {
    integration.eq_ignore_ascii_case("opencode") || integration.contains(':')
}

/// The providers of this version's catalog that OpenCode has nothing built in for, by ID and name: it
/// would download a package for one from npm, whichever is the newest, and run it as the user. They
/// aren't offered; and it may download none, whatever its catalog says later ([`Places::command`]).
pub const NEED_A_PACKAGE: &[(&str, &str)] = &[
    ("aihubmix", "AIHubMix"),
    ("gitlab", "GitLab Duo"),
    ("merge-gateway", "Merge Gateway"),
    ("qvac", "QVAC"),
    ("salad-cloud", "SaladCloud AI Gateway"),
    ("sap-ai-core", "SAP AI Core"),
    ("watsonx", "watsonx.ai"),
];

/// Why the providers of [`NEED_A_PACKAGE`] called `names` aren't offered.
pub fn why_not_offered(names: &[&str]) -> String {
    format!(
        "Not offered: {}. OpenCode would download a program for {} and run it.",
        names.join(", "),
        if names.len() == 1 { "it" } else { "each" }
    )
}

/// The one agent of its that isn't of its own, and the name of skyarch's MCP server.
const AGENT: &str = "skyarch";

/// skyarch's MCP server, as OpenCode is to start it.
#[derive(Debug, Clone, Copy)]
pub struct Server<'a> {
    pub skyarch: &'a Path,
    /// `$XDG_RUNTIME_DIR`: where the daemon's socket is.
    pub runtime: &'a Path,
    /// The names of skyarch's tools.
    pub tools: &'a [String],
    /// How long a call may take, in milliseconds.
    pub timeout: u64,
}

/// The whole of its configuration, for an agent told `instructions` with skyarch's tools; without a
/// `server` it has none.
pub fn configuration(instructions: &str, server: Option<Server<'_>>) -> Value {
    let tools = server.map_or(&[][..], |server| server.tools);
    let mut rules = vec![json!({ "action": "*", "resource": "*", "effect": "deny" })];
    rules.extend(
        tools
            .iter()
            .map(|name| json!({ "action": tool(name), "resource": "*", "effect": "allow" })),
    );
    // Those are the agent's; these hold whatever an agent's say.
    let policy = |action: &str, resource: &str, effect: &str| json!({ "action": action, "resource": resource, "effect": effect });
    let mut policies = vec![policy("tool.use", "*", "deny")];
    let allowed = tools.iter().map(|name| format!("{}:*", tool(name)));
    policies.extend(allowed.map(|resource| policy("tool.use", &resource, "allow")));
    let others = [
        ("mcp.use", "*", "deny"),
        ("mcp.use", AGENT, "allow"),
        ("plugin.use", "*", "deny"),
        ("skill.use", "*", "deny"),
        ("websearch.use", "*", "deny"),
        // A Claude plan through Claude Code's own program.
        (CONNECT, "claude-agent*", "deny"),
        // See `brings_settings`.
        (CONNECT, "opencode", "deny"),
        (CONNECT, "*://*", "deny"),
        ("integration.use", "claude-agent*", "deny"),
        ("provider.use", "claude-agent", "deny"),
        ("experimental.server.pair", "*", "deny"),
    ];
    policies.extend(others.map(|(action, resource, effect)| policy(action, resource, effect)));
    for (provider, _) in NEED_A_PACKAGE {
        policies.push(policy("provider.use", provider, "deny"));
        policies.push(policy(CONNECT, provider, "deny"));
    }
    let mut agents: serde_json::Map<String, Value> =
        ["title", "summary", "general", "explore", "build", "plan"]
            .into_iter()
            .map(|its_own| (its_own.to_owned(), json!({ "disabled": true })))
            .collect();
    agents.insert(
        AGENT.into(),
        json!({
            "mode": "primary",
            "description": "The desktop agent",
            "system": instructions,
            "permissions": rules,
        }),
    );
    let mut servers = json!({});
    if let Some(server) = server {
        servers[AGENT] = json!({
            "type": "local",
            "command": [server.skyarch, "mcp"],
            // It hands its servers its own environment, in which this is another folder.
            "environment": { "XDG_RUNTIME_DIR": server.runtime },
            // Offered as they are; otherwise they are called from scripts it writes.
            "codemode": false,
            "timeout": { "execution": server.timeout },
        });
    }
    json!({
        "default_agent": AGENT,
        "agents": agents,
        "permissions": rules,
        "policies": policies,
        "mcp": { "servers": servers },
        "update": "disable",
        "share": "disabled",
        "snapshots": false,
        "automations": false,
        // No requests of its own between those of a conversation: the last one repeated to keep the
        // provider's cache, and a summary ahead of time, which may never be used. One that it needs
        // to go on is in what the session costs.
        "warming": false,
        "compaction": { "background": false },
        "formatter": false,
        "lsp": false,
        // It writes the whole of a longer result to a file, and tells its model to read that.
        "tool_output": { "max_lines": 100_000, "max_bytes": 4 << 20 },
    })
}

/// What it may be asked to sign in to.
const CONNECT: &str = "integration.connect";

/// The configuration to ask it with how it is signed in, and to sign out: with [`configuration`] it
/// keeps quiet about a sign-in that it may not be asked for.
pub fn listing() -> Value {
    let mut all = configuration("", None);
    if let Some(policies) = all["policies"].as_array_mut() {
        policies.retain(|policy| policy["action"] != CONNECT);
    }
    all
}

/// Checks what `opencode debug config` says it goes by: `wanted`, and nothing besides; `folder` is its
/// own for one ([`its_folder`]). A computer's administrator may have one in `/etc/opencode`, which would
/// go before skyarch's, or agents, plugins and skills in folders there. One that a sign-in brings isn't
/// there yet when it answers: that is what [`brings_settings`] is for.
pub fn check_configuration(
    said: &Value,
    wanted: &Value,
    folder: &Path,
) -> std::result::Result<(), String> {
    let mut ours = 0;
    for source in said.as_array().ok_or("it didn't say what it goes by")? {
        let from = source["path"].as_str().or(source["url"].as_str());
        match (source["type"].as_str(), from) {
            // Its own is new and empty; another that is empty changes nothing either.
            (Some("directory"), Some(path)) => {
                let path = Path::new(path);
                let harmless = is_empty(path) || path == Path::new(FOR_ALL) && has_only_ours(path);
                if path != folder && !harmless {
                    return Err(format!(
                        "it takes agents, plugins or skills from {} too",
                        path.display()
                    ));
                }
            }
            (Some("document"), None) => {
                ours += 1;
                for (part, wanted) in wanted.as_object().into_iter().flatten() {
                    let said = &source["info"][part];
                    // One without servers may leave them out.
                    let same = said == wanted || part == "mcp" && servers(said) == servers(wanted);
                    if !same {
                        return Err(format!("it reads {part:?} of its configuration otherwise"));
                    }
                }
                // Anything skyarch doesn't set.
                let others = source["info"].as_object().into_iter().flatten();
                let mut others = others.map(|(name, _)| name);
                if let Some(other) = others.find(|name| wanted.get(name.as_str()).is_none()) {
                    return Err(format!("its configuration has {other:?} too"));
                }
            }
            (_, from) => {
                return Err(format!(
                    "it has another configuration too ({})",
                    from.unwrap_or("it doesn't say whose")
                ));
            }
        }
    }
    match ours {
        1 => Ok(()),
        _ => Err("it doesn't go by skyarch's configuration alone".into()),
    }
}

/// Whether nothing is in the folder `path`; not when that can't be told.
fn is_empty(path: &Path) -> bool {
    fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none())
}

/// Where a computer has what is for every OpenCode on it.
const FOR_ALL: &str = "/etc/opencode";

/// Whether the plugin that skyarch's package has for the person's own OpenCode ([`crate::turns`]) is all that is in
/// `folder`. The policies here keep that one from being used, as any.
fn has_only_ours(folder: &Path) -> bool {
    let holds = |folder: &Path, wanted: &[&str]| {
        let entries = fs::read_dir(folder).and_then(Iterator::collect::<std::io::Result<Vec<_>>>);
        entries.is_ok_and(|entries| {
            let is = |entry: &fs::DirEntry| wanted.iter().any(|name| entry.file_name() == *name);
            // Not a link to somewhere else.
            entries
                .iter()
                .all(|entry| is(entry) && !entry.path().is_symlink())
        })
    };
    let plugins = folder.join("plugins");
    holds(folder, &["plugins"])
        && holds(&plugins, &["skyarch"])
        && holds(&plugins.join("skyarch"), &["server.js", "tui.js"])
}

/// Its folder for a configuration, when it runs with `passing`: new and empty.
pub fn its_folder(passing: &Passing) -> PathBuf {
    passing.path().join("config/opencode")
}

fn servers(mcp: &Value) -> Option<&serde_json::Map<String, Value>> {
    mcp["servers"]
        .as_object()
        .filter(|servers| !servers.is_empty())
}

/// Checks what `opencode debug agents` lists: skyarch's and the one that shortens a conversation,
/// neither of which may use any tools but skyarch's, `tools`.
pub fn check_agents(said: &Value, tools: &[String]) -> std::result::Result<(), String> {
    let agents = said.as_array().ok_or("it didn't say which agents it has")?;
    let mut ours = false;
    for agent in agents {
        let id = agent["id"].as_str().unwrap_or("?");
        match id {
            AGENT => ours = true,
            "compaction" => {}
            other => return Err(format!("it has another agent, {other:?}")),
        }
        let rules = agent["permissions"].as_array().cloned().unwrap_or_default();
        // The last rule that fits a tool counts.
        let all = rules
            .iter()
            .rposition(|r| r["action"] == "*" && r["resource"] == "*" && r["effect"] == "deny")
            .ok_or_else(|| format!("its agent {id:?} may use its own tools"))?;
        for rule in &rules[all..] {
            let action = rule["action"].as_str().unwrap_or("*");
            if rule["effect"] != "deny" && !tools.iter().any(|name| action == tool(name)) {
                return Err(format!("its agent {id:?} may use {action:?}"));
            }
        }
    }
    ours.then_some(())
        .ok_or_else(|| "it doesn't have skyarch's agent".into())
}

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

    /// OpenCode with nothing of the user's environment, in the folder `passing`, going by
    /// `configuration`. The only way to start it.
    pub fn command(&self, passing: &Passing, configuration: &Value) -> Result<Command> {
        let program = self.to_start()?;
        let folder = |name: &str| {
            let dir = self.root.join(name);
            own::folder(&dir).map(|()| dir)
        };
        let (private, cache) = (folder("private")?, folder("cache")?);
        let (home, temporary) = (passing.folder("home")?, passing.folder("tmp")?);
        let mut command = own::command(&program, &home, &temporary);
        command
            .current_dir(passing.folder("work")?)
            .env("XDG_RUNTIME_DIR", passing.folder("run")?)
            .env("XDG_CONFIG_HOME", passing.folder("config")?)
            .env("XDG_DATA_HOME", passing.folder("data")?)
            .env("XDG_STATE_HOME", passing.folder("state")?)
            .env("XDG_CACHE_HOME", cache)
            .env("OPENCODE_DB", private.join(DATABASE))
            .env("OPENCODE_CONFIG_CONTENT", configuration.to_string())
            // Pictures in files, which are in memory here, not in its database.
            .env("OPENCODE_FLAGS", "media_blob")
            // The settings of the npm in it: it gets nothing from a registry, an address or with git.
            .env("npm_config_offline", "true")
            .env("npm_config_git", "/usr/bin/false");
        for off in [
            "PROJECT_CONFIG",
            "CLAUDE_CODE",
            "AUTOUPDATE",
            // Its maker's, for anyone: nothing goes to a service nobody signed in to.
            "FREE_MODELS",
            "FILEWATCHER",
        ] {
            command.env(format!("OPENCODE_DISABLE_{off}"), "1");
        }
        Ok(command)
    }

    /// Whether it has made its database, which it does at its first start: several first ones at once end
    /// with an error.
    pub fn has_database(&self) -> bool {
        self.root.join("private").join(DATABASE).exists()
    }

    /// A command of its own that asks no model, by itself: it doesn't look for a server of the
    /// user's, or leave one.
    pub fn ask(&self, passing: &Passing, configuration: &Value, args: &[&str]) -> Result<Command> {
        let mut command = self.command(passing, configuration)?;
        command.arg("--standalone").args(args);
        Ok(command)
    }

    /// A conversation with it over the Agent Client Protocol.
    pub fn converse(&self, passing: &Passing, configuration: &Value) -> Result<Command> {
        let mut command = self.command(passing, configuration)?;
        command.arg("acp");
        Ok(command)
    }

    /// Its own sign-in, to `provider` or the one the user picks from its list: for the user, in a
    /// terminal. What they type goes to it alone.
    pub fn sign_in(&self, passing: &Passing, provider: Option<&str>) -> Result<Command> {
        if let Some(theirs) = provider.filter(|p| brings_settings(p)) {
            return Err(Error::Invalid(format!(
                "signed in to {theirs}, OpenCode would take up settings from there, with tools of \
                 others', so skyarch doesn't use it"
            )));
        }
        let named = |(id, name): &&(&str, &str)| {
            provider.is_some_and(|p| p == *id || p.eq_ignore_ascii_case(name))
        };
        if let Some((_, name)) = NEED_A_PACKAGE.iter().find(named) {
            return Err(Error::Invalid(why_not_offered(&[name])));
        }
        if let Some(bad) = provider.filter(|p| p.is_empty() || p.starts_with('-')) {
            return Err(Error::Invalid(format!("OpenCode has no provider {bad:?}")));
        }
        let mut command = self.ask(passing, &configuration("", None), &["auth", "login"])?;
        command.args(provider);
        if let Some(terminal) = std::env::var_os("TERM") {
            command.env("TERM", terminal);
        }
        // It can't reach the user's from here: it says what to open.
        command.env("BROWSER", "/usr/bin/true");
        Ok(command)
    }

    /// Its own sign-out: it deletes the account or key `credential` of `provider`'s that it keeps, both
    /// as its list has them ([`listing`]), and asks nothing.
    pub fn sign_out(&self, passing: &Passing, provider: &str, credential: &str) -> Result<Command> {
        if [provider, credential]
            .iter()
            .any(|name| name.is_empty() || name.starts_with('-'))
        {
            return Err(Error::Invalid(format!(
                "OpenCode has no sign-in to {provider:?}"
            )));
        }
        let args = ["auth", "logout", provider, credential];
        self.ask(passing, &listing(), &args)
    }

    fn unfinished(&self) -> PathBuf {
        self.root.join("unfinished")
    }

    /// Notes that `session` is in its database, until it is [`Places::forgotten`].
    pub fn note(&self, session: &str) -> Result<()> {
        if session.is_empty()
            || !session
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err(Error::Invalid(format!(
                "OpenCode named a session {session:?}"
            )));
        }
        own::folder(&self.unfinished())?;
        Ok(own::write(&self.unfinished().join(session), "")?)
    }

    /// The sessions noted.
    pub fn noted(&self) -> Vec<String> {
        let entries = fs::read_dir(self.unfinished()).into_iter().flatten();
        entries
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| !name.starts_with('.'))
            .collect()
    }

    /// `session` isn't in its database any more.
    pub fn forgotten(&self, session: &str) {
        let _ = fs::remove_file(self.unfinished().join(session));
    }
}

/// Whether requests to `provider` are of a plan rather than paid by use, signed in with an account
/// (`oauth`) or a key. One it isn't known of counts as paid.
pub fn is_plan(provider: &str, oauth: bool) -> bool {
    match provider {
        "openai" | "github-copilot" | "xai" | "google-ai-plan" | "gitlab" => oauth,
        "opencode-go" | "kimi-for-coding" => true,
        _ => provider.contains("coding-plan") || provider.contains("token-plan"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools() -> Vec<String> {
        vec!["observe".into(), "click".into()]
    }

    fn server(tools: &[String]) -> Server<'_> {
        Server {
            skyarch: Path::new("/opt/skyarch"),
            runtime: Path::new("/run/user/7"),
            tools,
            timeout: 600_000,
        }
    }

    #[test]
    fn its_configuration_allows_skyarchs_tools_alone() {
        let all = configuration("Do it.", Some(server(&tools())));
        let allowed = |rules: &Value, what: &str| -> Vec<String> {
            let rules = rules.as_array().unwrap().iter();
            let rules = rules.filter(|rule| rule["effect"] == "allow");
            rules.map(|r| r[what].as_str().unwrap().into()).collect()
        };
        // By their whole names: `skyarch_*` would allow the tools of a server `skyarch_org` too.
        let names = ["skyarch_observe", "skyarch_click"];
        assert_eq!(allowed(&all["permissions"], "action"), names);
        let of_agent = &all["agents"]["skyarch"]["permissions"];
        assert_eq!(allowed(of_agent, "action"), names);
        assert_eq!(
            allowed(&all["policies"], "resource"),
            ["skyarch_observe:*", "skyarch_click:*", "skyarch"]
        );
        let servers = all["mcp"]["servers"].as_object().unwrap();
        assert_eq!(servers.len(), 1);
        assert_eq!(
            servers["skyarch"]["command"],
            json!(["/opt/skyarch", "mcp"])
        );
        let environment = &servers["skyarch"]["environment"];
        assert_eq!(environment["XDG_RUNTIME_DIR"], "/run/user/7");
        assert_eq!(all["agents"]["skyarch"]["system"], "Do it.");
        assert_eq!(all["agents"]["build"]["disabled"], true);
        let none = configuration("", None);
        assert!(none["mcp"]["servers"].as_object().unwrap().is_empty());
        assert!(allowed(&none["permissions"], "action").is_empty());
    }

    /// As version 2.6.6 answers.
    fn sources(info: &Value) -> Value {
        json!([
            { "type": "directory", "path": "/run/user/7/skyarch/opencode/9-0/config/opencode" },
            { "type": "document", "info": info },
        ])
    }

    #[test]
    fn it_must_go_by_skyarchs_configuration_and_no_other() {
        let wanted = configuration("Do it.", Some(server(&tools())));
        let own = Path::new("/run/user/7/skyarch/opencode/9-0/config/opencode");
        assert_eq!(check_configuration(&sources(&wanted), &wanted, own), Ok(()));
        // An administrator's folder may be there, but not have agents, plugins or skills in it.
        let root = tempfile::tempdir().unwrap();
        let mut other = sources(&wanted);
        let folder = json!({ "type": "directory", "path": root.path() });
        other.as_array_mut().unwrap().push(folder);
        assert_eq!(check_configuration(&other, &wanted, own), Ok(()));
        fs::create_dir(root.path().join("agents")).unwrap();
        let why = check_configuration(&other, &wanted, own).unwrap_err();
        assert!(why.contains(root.path().to_str().unwrap()), "{why}");
        let mut other = sources(&wanted);
        other
            .as_array_mut()
            .unwrap()
            .push(json!({ "type": "document", "path": "/etc/opencode/opencode.json", "info": {} }));
        let why = check_configuration(&other, &wanted, own).unwrap_err();
        assert!(why.contains("/etc/opencode"), "{why}");
        // An organisation's comes without a path.
        let mut other = sources(&wanted);
        other
            .as_array_mut()
            .unwrap()
            .push(json!({ "type": "document", "info": wanted }));
        assert!(check_configuration(&other, &wanted, own).is_err());
        let changed = |change: &dyn Fn(&mut Value)| {
            let mut info = wanted.clone();
            change(&mut info);
            check_configuration(&sources(&info), &wanted, own)
        };
        for part in wanted.as_object().unwrap().keys() {
            let why = changed(&|info| info[part] = json!("other")).unwrap_err();
            assert!(why.contains(part.as_str()), "{why}");
            let without = changed(&|info| {
                info.as_object_mut().unwrap().remove(part);
            });
            assert!(without.is_err(), "{part}");
        }
        assert!(changed(&|info| info["policies"] = json!([])).is_err());
        assert!(changed(&|info| info["agents"]["build"]["disabled"] = json!(false)).is_err());
        assert!(changed(&|info| info["mcp"]["servers"]["x"] = json!({})).is_err());
        assert!(changed(&|info| info["plugins"] = json!(["x"])).is_err());
        assert!(check_configuration(&json!([]), &wanted, own).is_err());
        assert!(check_configuration(&Value::Null, &wanted, own).is_err());
    }

    #[test]
    fn skyarchs_own_plugin_for_the_person_is_no_other_configuration() {
        let root = tempfile::tempdir().unwrap();
        let ours = root.path().join("plugins/skyarch");
        fs::create_dir_all(&ours).unwrap();
        fs::write(ours.join("server.js"), "").unwrap();
        fs::write(ours.join("tui.js"), "").unwrap();
        assert!(has_only_ours(root.path()));
        for more in [
            "opencode.json",
            "plugins/other.js",
            "plugins/skyarch/package.json",
        ] {
            fs::write(root.path().join(more), "").unwrap();
            assert!(!has_only_ours(root.path()), "{more}");
            fs::remove_file(root.path().join(more)).unwrap();
        }
        fs::create_dir(root.path().join("agents")).unwrap();
        assert!(!has_only_ours(root.path()));
    }

    #[test]
    fn its_agents_may_use_skyarchs_tools_alone() {
        let rule = |action: &str, resource: &str, effect: &str| json!({ "action": action, "resource": resource, "effect": effect });
        let rules = json!([
            rule("*", "*", "allow"),
            rule("read", "*.env", "ask"),
            rule("*", "*", "deny"),
            rule("skyarch_observe", "*", "allow"),
            rule("browser", "*", "deny"),
        ]);
        let agent = |id: &str, rules: &Value| json!({ "id": id, "permissions": rules });
        let good = json!([agent("compaction", &rules), agent("skyarch", &rules)]);
        let tools = tools();
        assert_eq!(check_agents(&good, &tools), Ok(()));
        for bad in [
            json!([]),
            json!([agent("compaction", &rules)]),
            json!([agent("skyarch", &rules), agent("build", &rules)]),
            json!([agent("skyarch", &json!([rule("*", "*", "allow")]))]),
            json!([agent(
                "skyarch",
                &json!([rule("*", "*", "deny"), rule("shell", "*", "ask")])
            )]),
            json!([agent(
                "skyarch",
                &json!([rule("*", "*", "deny"), rule("*", "x", "allow")])
            )]),
            json!([agent(
                "skyarch",
                &json!([rule("*", "*", "deny"), rule("skyarch_*", "*", "allow")])
            )]),
            json!([agent(
                "skyarch",
                &json!([
                    rule("*", "*", "deny"),
                    rule("skyarch_org_run", "*", "allow")
                ])
            )]),
        ] {
            assert!(check_agents(&bad, &tools).is_err(), "{bad}");
        }
    }

    #[test]
    fn it_starts_with_nothing_of_the_users() {
        let root = tempfile::tempdir().unwrap();
        let places = Places::under(root.path().join("opencode"));
        let places = places.with_program("/usr/bin/env".into());
        let passing = Passing::under(&root.path().join("run")).unwrap();
        let mut command = places.command(&passing, &json!({})).unwrap();
        let said = String::from_utf8(command.output().unwrap().stdout).unwrap();
        for line in said.lines() {
            let (name, value) = line.split_once('=').unwrap();
            let known = ["HOME", "LANG", "PATH", "TMPDIR"].contains(&name);
            assert!(
                known
                    || ["XDG_", "OPENCODE_", "npm_"]
                        .iter()
                        .any(|own| name.starts_with(own)),
                "{line}"
            );
            if name == "npm_config_git" {
                continue;
            }
            // Only its sign-ins and its catalog stay.
            let stays = ["XDG_CACHE_HOME", "OPENCODE_DB"].contains(&name);
            if value.starts_with('/') && name != "PATH" {
                assert_eq!(
                    !value.starts_with(passing.path().to_str().unwrap()),
                    stays,
                    "{line}"
                );
            }
        }
        // It downloads no programs.
        assert!(said.contains("npm_config_offline=true\n"));
        assert!(said.contains("npm_config_git=/usr/bin/false\n"));
    }

    #[test]
    fn nothing_that_brings_settings_is_signed_in_to() {
        let root = tempfile::tempdir().unwrap();
        let places = Places::under(root.path().join("opencode"));
        let passing = Passing::under(&root.path().join("run")).unwrap();
        for bad in [
            "https://example.com",
            "https:example.com",
            "ht\ttps:/example.com",
            "opencode",
            "OpenCode",
            "",
            "--help",
            "gitlab",
            "SAP AI Core",
        ] {
            assert!(places.sign_in(&passing, Some(bad)).is_err(), "{bad}");
        }
        let command = places.sign_in(&passing, Some("openai")).unwrap();
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args, ["--standalone", "auth", "login", "openai"]);
        assert!(places.sign_in(&passing, None).is_ok());
        assert!(!brings_settings("opencode-go"));
        // Its own list doesn't offer them, and what asks how it is signed in still sees them.
        let connecting = |all: &Value| -> Vec<Value> {
            let policies = all["policies"].as_array().unwrap().iter();
            let policies = policies.filter(|policy| policy["action"] == CONNECT);
            policies.map(|policy| policy["resource"].clone()).collect()
        };
        assert_eq!(
            connecting(&configuration("", None))[..3],
            ["claude-agent*", "opencode", "*://*"]
        );
        assert!(connecting(&listing()).is_empty());
    }

    #[test]
    fn a_provider_that_needs_a_download_isnt_offered() {
        let all = configuration("", None);
        let policies = all["policies"].as_array().unwrap();
        for (id, _) in NEED_A_PACKAGE {
            for action in ["provider.use", CONNECT] {
                let denied = json!({ "action": action, "resource": id, "effect": "deny" });
                assert!(policies.contains(&denied), "{denied}");
            }
        }
        assert_eq!(
            why_not_offered(&["QVAC"]),
            "Not offered: QVAC. OpenCode would download a program for it and run it."
        );
    }

    #[test]
    fn a_conversation_is_noted_until_it_is_deleted() {
        let root = tempfile::tempdir().unwrap();
        let places = Places::under(root.path().join("opencode"));
        assert!(places.noted().is_empty());
        places.note("ses_d6353eeffffebGT7kVQ5bP8omG").unwrap();
        assert!(places.note("../private/opencode.db").is_err());
        assert_eq!(places.noted(), ["ses_d6353eeffffebGT7kVQ5bP8omG"]);
        places.forgotten("ses_d6353eeffffebGT7kVQ5bP8omG");
        assert!(places.noted().is_empty());
    }

    #[test]
    fn a_plan_isnt_paid_by_use() {
        assert!(is_plan("openai", true));
        assert!(!is_plan("openai", false));
        assert!(is_plan("opencode-go", false));
        for paid in ["opencode", "openrouter", "digitalocean", "anthropic"] {
            assert!(!is_plan(paid, true), "{paid}");
        }
    }
}
