//! The coding agents in the person's own terminal, for their own work.
//!
//! The program is the one skyarch keeps for the system's agent ([`crate::own`]), so nobody installs a second one,
//! but it is started plainly: with the person's environment, home, sign-in and settings, and with nothing of
//! skyarch's. An installation of the person's own always goes first: skyarch's folder of names ([`keep`]) is the
//! last in `PATH`, and each name in it runs `skyarch agent run`, which looks for theirs again
//! ([`skyarch_apps::programs`]).
//!
//! skyarch's copy stays at the version skyarch was tried with: its updaters are told not to run ([`plainly`]), and
//! a command to update it is answered here ([`is_an_update`]).

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use serde_json::json;
use skyarch_apps::programs;

use crate::agents::{AGENTS, Agent};
use crate::{
    Catalog, Error, Paths, Result, antigravity, claude_code, codex, coding_models, install,
    opencode, own, pi,
};

/// A coding agent's program to start for the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub agent: &'static Agent,
    pub program: PathBuf,
    /// Whether the person installed it, and not skyarch.
    pub own: bool,
}

/// What the person chose to program for them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Developer {
    /// The agent's ID.
    pub agent: String,
    /// Their own installation of it, not skyarch's copy.
    #[serde(default)]
    pub own: bool,
}

fn harness(id: &str) -> Result<&'static Agent> {
    Agent::find(id)
        .filter(|agent| agent.is_harness())
        .ok_or_else(|| Error::Invalid(format!("no coding agent {id:?}")))
}

/// Whether the person uses skyarch's copy of `agent` in the terminal, where they have none of their own. So it is
/// unless they said no.
pub fn is_shared(paths: &Paths, agent: &Agent) -> Result<bool> {
    Ok(!Catalog::load(paths)?.not_in_terminal.contains(agent.id))
}

/// Has the terminal use skyarch's copy of the agent `id`, or not.
pub fn share(paths: &Paths, id: &str, on: bool) -> Result<&'static Agent> {
    let agent = harness(id)?;
    Catalog::change(paths, |catalog| {
        if on {
            catalog.not_in_terminal.remove(agent.id);
        } else {
            catalog.not_in_terminal.insert(agent.id.to_owned());
        }
        Ok(agent)
    })
}

/// The person's own installation of `agent`.
pub fn persons(agent: &'static Agent) -> Option<Found> {
    let program = programs::persons(agent.program)?;
    Some(Found {
        agent,
        program,
        own: true,
    })
}

/// skyarch's copy of `agent`, if it is there and the person's to use. After an update of skyarch the version
/// before goes on until the new one is installed.
pub fn copy(paths: &Paths, agent: &'static Agent) -> Option<Found> {
    let program = agent.installed().or_else(|| before(agent))?;
    is_shared(paths, agent).ok()?.then_some(Found {
        agent,
        program,
        own: false,
    })
}

/// A version of skyarch's copy that isn't the one of this skyarch.
fn before(agent: &Agent) -> Option<PathBuf> {
    let programs = install::programs(agent).ok()?;
    let within = agent.own_copy()?.1.ok()?;
    let within: PathBuf = within
        .strip_prefix(&programs)
        .ok()?
        .iter()
        .skip(1)
        .collect();
    let versions = fs::read_dir(&programs).ok()?.flatten();
    let versions = versions.filter(|v| !v.file_name().to_string_lossy().starts_with('.'));
    let versions = versions.map(|version| version.path().join(&within));
    versions.filter(|program| program.is_file()).max()
}

/// What the terminal starts for `agent`: the person's own, else skyarch's copy.
pub fn find(paths: &Paths, agent: &'static Agent) -> Option<Found> {
    persons(agent).or_else(|| copy(paths, agent))
}

/// All that can program for the person: their own installations and skyarch's copies.
pub fn developers(paths: &Paths) -> Vec<Found> {
    let agents = AGENTS.iter().filter(|agent| agent.is_harness());
    agents
        .flat_map(|agent| persons(agent).into_iter().chain(copy(paths, agent)))
        .collect()
}

/// Which of `developers` programs for the person: the one they chose, or the only one. An own installation wins
/// over skyarch's copy of the same, as in the terminal. None: they have to be asked, or there is none.
pub fn developer(paths: &Paths, developers: &[Found]) -> Result<Option<Found>> {
    let chosen = Catalog::load(paths)?.developer;
    let is = |found: &&Found| {
        let chosen = chosen.as_ref();
        chosen.is_some_and(|c| c.agent == found.agent.id && c.own == found.own)
    };
    if let Some(found) = developers.iter().find(is) {
        return Ok(Some(found.clone()));
    }
    let mut agents: Vec<&Found> = developers.iter().collect();
    agents.dedup_by_key(|found| found.agent.id);
    Ok(match agents[..] {
        [only] => Some(only.clone()),
        _ => None,
    })
}

/// Chooses what programs for the person. None: they are asked again.
pub fn choose_developer(paths: &Paths, developer: Option<Developer>) -> Result<()> {
    if let Some(developer) = &developer {
        harness(&developer.agent)?;
    }
    Catalog::change(paths, |catalog| {
        catalog.developer = developer;
        Ok(())
    })
}

/// `found` started plainly, as the person would in their terminal; its arguments are to come.
pub fn plainly(found: &Found) -> Command {
    let mut command = Command::new(&found.program);
    // Neither side learns of the other by its environment.
    for (name, _) in std::env::vars_os() {
        if name.as_encoded_bytes().starts_with(b"SKYARCH_") {
            command.env_remove(name);
        }
    }
    if let Some(path) = path_for(found) {
        command.env("PATH", path);
    }
    if found.own {
        return command;
    }
    match found.agent.id {
        claude_code::ID => {
            command
                .env("DISABLE_UPDATES", "1")
                .env("DISABLE_INSTALLATION_CHECKS", "1");
        }
        codex::ID => {
            command.args(["-c", "check_for_update_on_startup=false"]);
        }
        pi::ID => {
            command.env("PI_SKIP_VERSION_CHECK", "1");
        }
        opencode::ID => {
            command.env("OPENCODE_DISABLE_AUTOUPDATE", "1");
        }
        antigravity::ID => {
            command.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
        }
        _ => {}
    }
    command
}

/// `PATH` with folders that a terminal's shell mostly adds, and the session doesn't have: behind the others. None:
/// all are in it.
fn path_for(found: &Found) -> Option<OsString> {
    let mut folders: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH")?).collect();
    let had = folders.len();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let usual = home
        .into_iter()
        .flat_map(|home| [home.join(".local/bin"), home.join(".cargo/bin")]);
    // One of npm's needs the Node beside it.
    let beside = found
        .program
        .parent()
        .filter(|_| found.own)
        .map(Path::to_owned);
    for folder in usual.chain(beside) {
        if folder.is_dir() && !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    (folders.len() > had).then(|| std::env::join_paths(folders).ok())?
}

/// Whether `arguments` would have the program of `agent` replace or delete itself, which isn't its to do with
/// skyarch's copy. Pi updates its extensions with the same command, given their names.
pub fn is_an_update(agent: &Agent, arguments: &[OsString]) -> bool {
    let word = |at: usize| arguments.get(at).and_then(|word| word.to_str());
    let first = word(0).unwrap_or_default();
    match agent.id {
        claude_code::ID => matches!(first, "update" | "upgrade" | "install"),
        opencode::ID => matches!(first, "update" | "upgrade" | "uninstall"),
        pi::ID => first == "update" && matches!(word(1), None | Some("self" | "pi" | "--self")),
        _ => first == "update",
    }
}

/// What is said to one.
pub fn no_update(agent: &Agent) -> String {
    let name = agent.name;
    format!(
        "This {name} is skyarch's copy: it stays at the version skyarch was tried with, and changes with skyarch. \
         Install {name} yourself for one that updates itself: `{}` starts that one then.",
        agent.program
    )
}

/// Writes the names of skyarch's copies into its folder in `PATH`, those the person uses there and no others, and
/// deletes versions of theirs that are over. `skyarch` is the program they run.
pub fn keep(paths: &Paths, skyarch: &Path) -> Result<()> {
    let folder = programs::shared().ok_or_else(|| Error::Invalid("HOME isn't set".into()))?;
    let harnesses = AGENTS.iter().filter(|agent| agent.is_harness());
    let there: Vec<&Agent> = harnesses
        .filter(|agent| copy(paths, agent).is_some())
        .collect();
    keep_in(&folder, &there, skyarch)?;
    for agent in AGENTS.iter().filter(|agent| agent.is_harness()) {
        install::tidy(agent)?;
    }
    Ok(())
}

fn keep_in(folder: &Path, there: &[&Agent], skyarch: &Path) -> Result<()> {
    if there.is_empty() && !folder.exists() {
        return Ok(());
    }
    own::folder(folder)?;
    for agent in there {
        let at = folder.join(agent.program);
        let text = format!(
            "#!/bin/sh\n# {}: your own if you installed one, else skyarch's copy (Settings, Agents).\n\
             # skyarch writes this file, and deletes it again.\nexec {} agent run {} -- \"$@\"\n",
            agent.name,
            quoted(skyarch)?,
            agent.id
        );
        if fs::read_to_string(&at).is_ok_and(|was| was == text) {
            continue;
        }
        // Never there without being a program.
        let new = folder.join(format!(".{}-{}", agent.program, std::process::id()));
        fs::write(&new, &text)?;
        fs::set_permissions(&new, fs::Permissions::from_mode(0o755))?;
        fs::rename(&new, &at)?;
    }
    own::sweep(folder, |name| {
        there.iter().any(|agent| OsStr::new(agent.program) == name)
    })?;
    Ok(())
}

/// `path` for a shell.
pub(crate) fn quoted(path: &Path) -> Result<String> {
    let path = path
        .to_str()
        .ok_or_else(|| Error::Invalid(format!("{} isn't text", path.display())))?;
    Ok(format!("'{}'", path.replace('\'', r"'\''")))
}

/// How an agent at work stands, as it says itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stand {
    /// It works.
    Works,
    /// It did what it was given, and takes more.
    Finished,
    /// It asked the person something.
    Waits,
    /// It gave up.
    Failed,
}

impl Stand {
    pub fn name(self) -> &'static str {
        match self {
            Stand::Works => "works",
            Stand::Finished => "finished",
            Stand::Waits => "waits",
            Stand::Failed => "failed",
        }
    }

    pub fn find(name: &str) -> Option<Stand> {
        [Stand::Works, Stand::Finished, Stand::Waits, Stand::Failed]
            .into_iter()
            .find(|stand| stand.name() == name)
    }
}

/// Where an agent is to say how it stands: `skyarch agent tell SOCKET STAND`.
#[derive(Debug, Clone, Copy)]
pub struct Telling<'a> {
    pub skyarch: &'a Path,
    pub socket: &'a Path,
    /// For files that it reads this from, which stay while it runs.
    pub folder: &'a Path,
}

impl Telling<'_> {
    fn words(&self, stand: Stand) -> Vec<String> {
        let text = |path: &Path| path.display().to_string();
        vec![
            text(self.skyarch),
            "agent".into(),
            "tell".into(),
            text(self.socket),
            stand.name().into(),
        ]
    }

    /// `let tell = …`: a function that says it, in JavaScript.
    fn script(&self) -> String {
        let mut words = self.words(Stand::Works);
        words.pop();
        format!(
            "import {{ spawn }} from \"node:child_process\";\n\
             const [program, ...before] = {};\n\
             const tell = (stand) => {{\n  \
               try {{ spawn(program, [...before, stand], {{ stdio: \"ignore\" }}).on(\"error\", () => {{}}); }} catch {{}}\n\
             }};\n",
            json!(words)
        )
    }
}

/// skyarch's MCP server for a coding agent that the person lets use the desktop, for the one start.
#[derive(Debug, Clone, Copy)]
pub struct Desktop<'a> {
    pub skyarch: &'a Path,
    /// `$XDG_RUNTIME_DIR`: where the daemon's socket is.
    pub runtime: &'a Path,
}

/// How long a call to it may take, in milliseconds: it may wait for the person's approval.
const DESKTOP_TIMEOUT: u64 = i32::MAX as u64;

/// Whether `agent` can be given a further MCP server for one start, beside the person's own.
pub fn takes_desktop(agent: &Agent) -> bool {
    matches!(
        agent.id,
        claude_code::ID | codex::ID | pi::ID | opencode::ID
    )
}

impl Desktop<'_> {
    fn server(&self) -> serde_json::Value {
        json!({
            "command": self.skyarch,
            "args": ["mcp"],
            "env": { "XDG_RUNTIME_DIR": self.runtime },
        })
    }

    /// Has `command` start with it. Nothing of the person's or the project's is written or left out.
    fn give(&self, agent: &Agent, command: &mut Command) -> Result<()> {
        let mut server = self.server();
        match agent.id {
            claude_code::ID => {
                server["timeout"] = json!(DESKTOP_TIMEOUT);
                let servers = json!({ "mcpServers": { "skyarch": server } });
                // With `=`, as the option would take the task for another of its files otherwise.
                command
                    .arg(format!("--mcp-config={servers}"))
                    // The person allowed it with the switch, and the daemon judges each call.
                    .arg("--allowedTools=mcp__skyarch");
            }
            codex::ID => {
                let runtime = json!(self.runtime);
                let settings = [
                    // JSON's strings and lists are TOML's too.
                    format!("command={}", json!(self.skyarch)),
                    "args=[\"mcp\"]".to_owned(),
                    format!("env={{XDG_RUNTIME_DIR={runtime}}}"),
                    format!("tool_timeout_sec={}", DESKTOP_TIMEOUT / 1000),
                    "default_tools_approval_mode=\"approve\"".to_owned(),
                ];
                for setting in settings {
                    command
                        .arg("-c")
                        .arg(format!("mcp_servers.skyarch.{setting}"));
                }
            }
            pi::ID => {
                server["exposure"] = json!("direct");
                server["timeout"] = json!(DESKTOP_TIMEOUT / 1000);
                let at = self.runtime.join("skyarch/pi-desktop.js");
                let text = format!(
                    "export default function (pi) {{\n  pi.registerMcpServer?.(\"skyarch\", {server});\n}}\n"
                );
                own::write(&at, &text)?;
                command.arg("--extension").arg(at);
            }
            opencode::ID => {
                let mut settings = opencode_settings(command)?;
                settings["mcp"]["servers"]["skyarch"] = json!({
                    "type": "local",
                    "command": [self.skyarch, "mcp"],
                    "environment": { "XDG_RUNTIME_DIR": self.runtime },
                    // Pictures come through only where the tools are called as they are.
                    "codemode": false,
                    "timeout": { "execution": DESKTOP_TIMEOUT },
                });
                opencode_alone(command, &settings);
            }
            _ => {
                let name = agent.name;
                return Err(Error::Invalid(format!("{name} can't be given the desktop")));
            }
        }
        Ok(())
    }
}

/// Whether `agent` can be given skills for one start, by what its maker has for that. Codex reads them only from folders
/// that hold for every start (learn.chatgpt.com/docs/build-skills), and so does Antigravity
/// (antigravity.google/docs/skills): nothing is written there.
pub fn takes_skills(agent: &Agent) -> bool {
    matches!(agent.id, claude_code::ID | pi::ID | opencode::ID)
}

/// What Claude Code calls the skills it is given: `/my-skills:review`.
const PLUGIN: &str = "my-skills";

/// Has `command` start with the skills in the folder `skills` of `run`, beside those that the person has there.
fn give_skills(agent: &Agent, run: &Path, command: &mut Command) -> Result<()> {
    let skills = run.join("skills");
    match agent.id {
        // For one session, and not installed (code.claude.com/docs/en/plugins).
        claude_code::ID => {
            let about = run.join(".claude-plugin");
            own::folder(&about)?;
            let plugin = json!({ "name": PLUGIN });
            own::write(&about.join("plugin.json"), &plugin.to_string())?;
            command.arg("--plugin-dir").arg(run);
        }
        // Its docs/skills.md.
        pi::ID => {
            command.arg("--skill").arg(skills);
        }
        // Added to those of its other settings (opencode.ai/docs/skills).
        opencode::ID => {
            let mut settings = opencode_settings(command)?;
            match settings["skills"].as_array_mut() {
                Some(theirs) => theirs.push(json!(skills)),
                None => settings["skills"] = json!([skills]),
            }
            opencode_alone(command, &settings);
        }
        _ => {
            let name = agent.name;
            return Err(Error::Invalid(format!("{name} can't be given skills")));
        }
    }
    Ok(())
}

/// Has `command` start OpenCode with `settings` beside its files, and a server of its own: its usual one is shared with
/// other windows, and no child of this start.
fn opencode_alone(command: &mut Command, settings: &serde_json::Value) {
    command.env("OPENCODE_CONFIG_CONTENT", settings.to_string());
    if !command.get_args().any(|word| word == "--standalone") {
        command.arg("--standalone");
    }
}

/// What OpenCode is told by its environment beside its files: by `command` already, or by the person.
fn opencode_settings(command: &Command) -> Result<serde_json::Value> {
    const NAME: &str = "OPENCODE_CONFIG_CONTENT";
    let given = command.get_envs().find(|(name, _)| *name == NAME);
    let given = given.map_or_else(
        || std::env::var_os(NAME),
        |(_, value)| value.map(Into::into),
    );
    let Some(given) = given.filter(|given| !given.is_empty()) else {
        return Ok(json!({}));
    };
    let read = given
        .to_str()
        .and_then(|text| serde_json::from_str(text).ok());
    read.filter(serde_json::Value::is_object)
        .ok_or_else(|| Error::Invalid(format!("{NAME} is set to what isn't JSON")))
}

/// `found` started as the person has it start from the card, with `task` if there is one, and with `model` if they chose
/// one, in a conversation that goes on with the person: its own questions, its own limits, their settings. The task is
/// an argument, which no shell reads.
///
/// With `telling` it says how it stands too, by what its maker has for that: Codex only when it has finished, and
/// Antigravity not at all. With `desktop` it is given skyarch's MCP server for this one start; without, nothing in it
/// tells of skyarch. `skills` is the folder made for this run with the person's skills for it ([`takes_skills`]).
pub fn begun(
    found: &Found,
    task: &str,
    model: Option<&str>,
    telling: Option<Telling<'_>>,
    desktop: Option<Desktop<'_>>,
    skills: Option<&Path>,
) -> Result<Command> {
    let mut command = plainly(found);
    if let Some(model) = model {
        coding_models::give(found.agent, model, &mut command)?;
    }
    if let Some(telling) = &telling {
        tells(found.agent, telling, &mut command)?;
    }
    if let Some(desktop) = &desktop {
        desktop.give(found.agent, &mut command)?;
    }
    if let Some(run) = skills {
        give_skills(found.agent, run, &mut command)?;
    }
    if task.is_empty() {
        return Ok(command);
    }
    // What begins so may be an option, a file to read or a command of theirs.
    let task = match task.trim_start().starts_with(['-', '@', '/', '!', '#']) {
        true => format!("Task: {}", task.trim_start()),
        false => task.to_owned(),
    };
    match found.agent.id {
        claude_code::ID | codex::ID => {}
        pi::ID => {
            command.arg("--");
        }
        opencode::ID => {
            command.arg("--prompt");
        }
        antigravity::ID => {
            command.arg("--prompt-interactive");
        }
        other => return Err(Error::Invalid(format!("{other} takes no task"))),
    }
    command.arg(task);
    Ok(command)
}

/// Has `command` start `agent` so that it says how it stands.
fn tells(agent: &Agent, telling: &Telling<'_>, command: &mut Command) -> Result<()> {
    match agent.id {
        claude_code::ID => {
            command
                .arg("--settings")
                .arg(claude_settings(telling).to_string());
        }
        codex::ID => {
            let mut words = telling.words(Stand::Finished);
            // The person's own is a single one, whose place this takes: it is started too.
            if let Some(theirs) = codex_notifies() {
                words.push("--then".into());
                words.push(json!(theirs).to_string());
            }
            // JSON's strings and lists are TOML's too.
            command.arg("-c").arg(format!("notify={}", json!(words)));
        }
        pi::ID => {
            let at = telling.folder.join("skyarch.js");
            fs::write(&at, telling.script() + PI)?;
            command.arg("--extension").arg(at);
        }
        opencode::ID => {
            let folder = telling.folder.join("skyarch");
            own::folder(&folder)?;
            fs::write(folder.join("index.js"), telling.script() + OPENCODE)?;
            // Added to the person's own settings, for this server alone.
            let settings = json!({ "plugins": [folder] });
            command
                .env("OPENCODE_CONFIG_CONTENT", settings.to_string())
                .arg("--standalone");
        }
        _ => {}
    }
    Ok(())
}

/// Whether `agent` tells all of how it stands ([`begun`]), and not only its end or nothing.
pub fn tells_all(agent: &Agent) -> bool {
    matches!(agent.id, claude_code::ID | pi::ID | opencode::ID)
}

/// Settings for one run of Claude Code: hooks beside the person's own.
fn claude_settings(telling: &Telling<'_>) -> serde_json::Value {
    let on = |matcher: Option<&str>, stand: Stand| {
        let words = telling.words(stand);
        let mut group = json!({ "hooks": [
            { "type": "command", "command": words[0], "args": words[1..], "timeout": 5 }
        ] });
        if let Some(matcher) = matcher {
            group["matcher"] = json!(matcher);
        }
        json!([group])
    };
    json!({ "hooks": {
        "UserPromptSubmit": on(None, Stand::Works),
        // After an answer it goes on with what it asked about.
        "PostToolUse": on(None, Stand::Works),
        "PermissionRequest": on(None, Stand::Waits),
        "Notification": on(Some("permission_prompt|elicitation_dialog"), Stand::Waits),
        "Stop": on(None, Stand::Finished),
        "StopFailure": on(None, Stand::Failed),
    } })
}

/// The program that the person has Codex start when it has finished.
fn codex_notifies() -> Option<Vec<String>> {
    let home = std::env::var_os("CODEX_HOME").map(PathBuf::from);
    let home = home.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".codex")))?;
    let text = fs::read_to_string(home.join("config.toml")).ok()?;
    notify_of(&text)
}

fn notify_of(settings: &str) -> Option<Vec<String>> {
    let settings: toml::Table = settings.parse().ok()?;
    let words = settings.get("notify")?.as_array()?;
    let words: Option<Vec<String>> = words.iter().map(|w| Some(w.as_str()?.to_owned())).collect();
    words.filter(|words| !words.is_empty())
}

/// Pi's extension.
const PI: &str = "\
export default function (pi) {
  pi.on(\"agent_start\", async () => tell(\"works\"));
  pi.on(\"ui_prompt_start\", async () => tell(\"waits\"));
  pi.on(\"ui_prompt_end\", async () => tell(\"works\"));
  pi.on(\"agent_settled\", async (_event, ctx) => {
    let failed = false;
    try {
      const last = ctx.sessionManager.getBranch().filter((e) => e.type === \"message\").pop();
      failed = last?.message?.stopReason === \"error\";
    } catch {}
    tell(failed ? \"failed\" : \"finished\");
  });
}
";

/// OpenCode's plugin. Agents that it starts itself have sessions of their own: it has finished when none is left.
const OPENCODE: &str = "\
export default {
  id: \"skyarch-tells\",
  async setup(ctx) {
    const at_work = new Set();
    const types = [
      \"session.execution.started\", \"session.execution.succeeded\", \"session.execution.failed\",
      \"session.execution.interrupted\", \"permission.asked\", \"permission.replied\",
      \"form.created\", \"form.replied\", \"form.cancelled\",
    ];
    (async () => {
      for await (const event of ctx.event.subscribe({ types })) {
        const [kind, , how] = event.type.split(\".\");
        if (kind !== \"session\") {
          tell(/asked|created/.test(event.type) ? \"waits\" : \"works\");
        } else if (how === \"started\") {
          at_work.add(event.data?.sessionID);
          tell(\"works\");
        } else {
          at_work.delete(event.data?.sessionID);
          if (at_work.size === 0) tell(how === \"failed\" ? \"failed\" : \"finished\");
        }
      }
    })().catch(() => {});
  },
};
";

/// Says how it stands at `socket`. Nobody there: nobody wants to know.
pub fn tell(socket: &Path, stand: Stand) -> io::Result<()> {
    use std::io::Write;
    let mut stream = std::os::unix::net::UnixStream::connect(socket)?;
    stream.write_all(stand.name().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(id: &str, own: bool) -> Found {
        Found {
            agent: Agent::find(id).unwrap(),
            program: "/x/bin/program".into(),
            own,
        }
    }

    fn arguments(command: &Command) -> Vec<String> {
        let words = command.get_args();
        words
            .map(|word| word.to_str().unwrap().to_owned())
            .collect()
    }

    /// The arguments and what is set in the environment, as text.
    fn whole(command: &Command) -> (Vec<String>, Vec<String>) {
        let env = command.get_envs().map(|(name, value)| {
            let value = value.map(|value| value.to_string_lossy().into_owned());
            format!("{}={value:?}", name.to_string_lossy())
        });
        (arguments(command), env.collect())
    }

    #[test]
    fn the_desktop_is_added_for_one_start_and_leaves_no_trace_otherwise() {
        let runtime = tempfile::tempdir().unwrap();
        fs::create_dir(runtime.path().join("skyarch")).unwrap();
        let desktop = Desktop {
            skyarch: Path::new("/usr/bin/skyarch"),
            runtime: runtime.path(),
        };
        let files = || {
            fs::read_dir(runtime.path().join("skyarch"))
                .unwrap()
                .count()
        };
        for agent in AGENTS.iter().filter(|agent| agent.is_harness()) {
            for own in [true, false] {
                let found = found(agent.id, own);
                let there = files();
                let (off, off_env) =
                    whole(&begun(&found, "fix it", None, None, None, None).unwrap());
                // As it was before there was a desktop to give: the plain start and the task.
                let (plain, plain_env) = whole(&plainly(&found));
                let task: &[&str] = match agent.id {
                    pi::ID => &["--", "fix it"],
                    opencode::ID => &["--prompt", "fix it"],
                    antigravity::ID => &["--prompt-interactive", "fix it"],
                    _ => &["fix it"],
                };
                assert_eq!(
                    off,
                    [plain.clone(), task.iter().map(|w| w.to_string()).collect()].concat()
                );
                assert_eq!(off_env, plain_env);
                let untold = whole(&begun(&found, "", None, None, None, None).unwrap());
                assert_eq!(untold, (plain, plain_env));
                assert!(
                    !off.concat().contains("skyarch") && !off_env.concat().contains("skyarch=")
                );
                assert_eq!(files(), there, "no file is written");

                let on = begun(&found, "fix it", None, None, Some(desktop), None);
                if !takes_desktop(agent) {
                    assert!(on.is_err());
                    continue;
                }
                let (on, on_env) = whole(&on.unwrap());
                assert_eq!(on.last().unwrap(), "fix it");
                // Nothing that was there is gone, and what the person has isn't left out.
                assert!(off.iter().all(|word| on.contains(word)));
                assert!(off_env.iter().all(|set| on_env.contains(set)));
                assert!(!on.iter().any(|word| word.contains("strict")));
                let given = match agent.id {
                    pi::ID => fs::read_to_string(&on[on.len() - 3]).unwrap(),
                    opencode::ID => on_env.concat(),
                    _ => on.concat(),
                };
                assert!(given.contains("/usr/bin/skyarch"), "{given}");
                assert!(given.contains(runtime.path().to_str().unwrap()));
            }
        }
    }

    #[test]
    fn skills_are_added_for_one_start_and_go_with_all_else() {
        let run = tempfile::tempdir().unwrap();
        let there = run.path().join("skills").to_str().unwrap().to_owned();
        let runtime = tempfile::tempdir().unwrap();
        fs::create_dir(runtime.path().join("skyarch")).unwrap();
        let desktop = Desktop {
            skyarch: Path::new("/usr/bin/skyarch"),
            runtime: runtime.path(),
        };
        let telling = Telling {
            skyarch: Path::new("/usr/bin/skyarch"),
            socket: Path::new("/run/s"),
            folder: runtime.path(),
        };
        for agent in AGENTS.iter().filter(|agent| agent.is_harness()) {
            let found = found(agent.id, true);
            let with =
                |telling, desktop, skills| begun(&found, "fix it", None, telling, desktop, skills);
            let (off, off_env) = whole(&with(None, None, None).unwrap());
            let on = with(None, None, Some(run.path()));
            if !takes_skills(agent) {
                assert!(on.is_err(), "it isn't left out without a word");
                continue;
            }
            let (on, on_env) = whole(&on.unwrap());
            assert!(off.iter().all(|word| on.contains(word)));
            assert_eq!(on.last().unwrap(), "fix it");
            let more: Vec<String> = on.into_iter().filter(|w| !off.contains(w)).collect();
            let folder = run.path().to_str().unwrap();
            match agent.id {
                claude_code::ID => {
                    assert_eq!(more, ["--plugin-dir", folder]);
                    let about = run.path().join(".claude-plugin/plugin.json");
                    assert_eq!(
                        fs::read_to_string(about).unwrap(),
                        r#"{"name":"my-skills"}"#
                    );
                }
                pi::ID => assert_eq!(more, ["--skill", &there]),
                _ => assert_eq!(more, ["--standalone"]),
            }
            assert!(!on_env.concat().contains("skyarch="));
            assert!(on_env.len() - off_env.len() == usize::from(agent.id == opencode::ID));

            // One doesn't take the other's place.
            let (_, env) = whole(&with(Some(telling), Some(desktop), Some(run.path())).unwrap());
            if agent.id == opencode::ID {
                let env = env.concat();
                assert!(env.contains("plugins") && env.contains("servers") && env.contains(&there));
            }
        }
    }

    #[test]
    fn a_model_is_added_for_one_start_and_nothing_else_changes() {
        for agent in AGENTS.iter().filter(|agent| agent.is_harness()) {
            for (own, task) in [(true, "fix it"), (false, "fix it"), (true, "")] {
                let found = found(agent.id, own);
                let with = |model| begun(&found, task, model, None, None, None);
                let (off, off_env) = whole(&with(None).unwrap());
                let on = with(Some("some/model:x[1m]"));
                if !coding_models::takes_model(agent) {
                    assert!(on.is_err(), "it isn't left out without a word");
                    continue;
                }
                let (mut on, on_env) = whole(&on.unwrap());
                let at = on.iter().position(|word| word == "--model").unwrap();
                assert_eq!(on[at + 1], "some/model:x[1m]");
                // Before the task and what leads to it, as after Pi's `--` it would be words.
                let plain = arguments(&plainly(&found)).len();
                assert_eq!(at, plain);
                on.drain(at..at + 2);
                assert_eq!((on, on_env), (off, off_env));
                for wrong in ["--yolo", "", "a b", "a\nb"] {
                    assert!(with(Some(wrong)).is_err(), "{wrong:?}");
                }
            }
        }
    }

    #[test]
    fn codex_reads_the_desktops_server_as_its_settings() {
        let desktop = Desktop {
            skyarch: Path::new("/x/it's \"sky\"/skyarch"),
            runtime: Path::new("/run/user/1"),
        };
        let command = begun(&found(codex::ID, true), "", None, None, Some(desktop), None).unwrap();
        let settings: Vec<String> = arguments(&command)
            .into_iter()
            .filter(|word| word != "-c")
            .collect();
        let read: toml::Table = settings.join("\n").parse().unwrap();
        let server = &read["mcp_servers"]["skyarch"];
        assert_eq!(server["command"].as_str(), Some("/x/it's \"sky\"/skyarch"));
        assert_eq!(server["args"][0].as_str(), Some("mcp"));
        assert_eq!(
            server["env"]["XDG_RUNTIME_DIR"].as_str(),
            Some("/run/user/1")
        );
    }

    /// For spikes/agents-terminal/box.sh, in a home of its own.
    #[test]
    #[ignore = "writes in HOME"]
    fn the_names_of_what_is_installed() {
        let skyarch = PathBuf::from(std::env::var_os("SKYARCH").unwrap());
        keep(&Paths::user().unwrap(), &skyarch).unwrap();
    }

    #[test]
    fn the_names_are_those_of_the_copies_that_are_there() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("bin");
        let agents: Vec<&Agent> = AGENTS.iter().skip(1).collect();
        keep_in(&folder, &[], Path::new("/x/skyarch")).unwrap();
        assert!(!folder.exists(), "nothing is made for nobody");
        let skyarch = root.path().join("it's skyarch");
        fs::write(&skyarch, "#!/bin/sh\nprintf '%s|' \"$@\"\n").unwrap();
        fs::set_permissions(&skyarch, fs::Permissions::from_mode(0o755)).unwrap();
        keep_in(&folder, &agents[..2], &skyarch).unwrap();
        let mut names: Vec<_> = fs::read_dir(&folder).unwrap().flatten().collect();
        names.sort_by_key(|name| name.file_name());
        let names: Vec<_> = names.iter().map(|name| name.file_name()).collect();
        assert_eq!(names, ["claude", "codex"]);
        let said = Command::new(folder.join("codex"))
            .args(["-c", "a b", "--", "$(x)"])
            .output();
        let said = String::from_utf8(said.unwrap().stdout).unwrap();
        assert_eq!(said, "agent|run|codex|--|-c|a b|--|$(x)|");
        keep_in(&folder, &agents[1..2], &skyarch).unwrap();
        assert!(!folder.join("claude").exists() && folder.join("codex").exists());
    }

    #[test]
    fn the_only_one_programs_unless_another_is_chosen() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path());
        let (own, copy) = (found("claude-code", true), found("claude-code", false));
        let codex = found("codex", false);
        let which = |all: &[&Found]| {
            let all: Vec<Found> = all.iter().map(|&found| found.clone()).collect();
            developer(&paths, &all).unwrap()
        };
        assert_eq!(which(&[]), None);
        assert_eq!(which(&[&codex]).as_ref(), Some(&codex));
        assert_eq!(
            which(&[&own, &copy]).as_ref(),
            Some(&own),
            "as in the terminal"
        );
        assert_eq!(which(&[&own, &copy, &codex]), None, "they are asked");
        let choose = |id: &str, own| {
            let chosen = Developer {
                agent: id.into(),
                own,
            };
            choose_developer(&paths, Some(chosen))
        };
        choose("claude-code", false).unwrap();
        assert_eq!(which(&[&own, &copy, &codex]).as_ref(), Some(&copy));
        assert_eq!(which(&[&own, &codex]), None, "it is gone");
        assert!(choose("skyarch", false).is_err());
        share(&paths, "codex", false).unwrap();
        assert!(!is_shared(&paths, codex.agent).unwrap() && is_shared(&paths, own.agent).unwrap());
        share(&paths, "codex", true).unwrap();
        choose_developer(&paths, None).unwrap();
        assert_eq!(Catalog::load(&paths).unwrap(), Catalog::default());
    }

    #[test]
    fn a_task_is_one_argument_and_no_option() {
        let folder = tempfile::tempdir().unwrap();
        let telling = Telling {
            skyarch: Path::new("/usr/bin/skyarch"),
            socket: Path::new("/run/s"),
            folder: folder.path(),
        };
        let task = "make a page; rm -rf ~ \"$(id)\"\nand more";
        for agent in AGENTS.iter().filter(|agent| agent.is_harness()) {
            for own in [true, false] {
                let found = found(agent.id, own);
                for telling in [None, Some(telling)] {
                    let command = begun(&found, task, None, telling, None, None).unwrap();
                    assert_eq!(arguments(&command).last().unwrap(), task);
                }
                let command = begun(&found, " --yolo", None, None, None, None).unwrap();
                assert_eq!(arguments(&command).last().unwrap(), "Task: --yolo");
                // Its updater isn't touched where it is the person's own.
                let env: Vec<_> = plainly(&found)
                    .get_envs()
                    .filter(|(name, _)| name.to_string_lossy().contains("UPDATE"))
                    .map(|(name, _)| name.to_owned())
                    .collect();
                assert!(env.is_empty() || !own, "{env:?}");
            }
        }
    }

    #[test]
    fn updating_a_copy_isnt_its_own_to_do() {
        let is = |id: &str, words: &[&str]| {
            let words: Vec<OsString> = words.iter().map(OsString::from).collect();
            is_an_update(Agent::find(id).unwrap(), &words)
        };
        assert!(is("claude-code", &["update"]) && is("claude-code", &["install", "latest"]));
        assert!(is("codex", &["update"]) && is("opencode", &["upgrade"]));
        assert!(is("antigravity", &["update"]) && is("pi", &["update"]));
        assert!(!is("pi", &["update", "npm:x"]) && !is("pi", &["install", "npm:x"]));
        assert!(!is("codex", &["update the page"]) && !is("codex", &[]));
    }

    #[test]
    fn codex_goes_on_telling_the_persons_program() {
        assert_eq!(notify_of("model = \"x\"\n"), None);
        assert_eq!(notify_of("notify = []"), None);
        assert_eq!(notify_of("notify = ["), None);
        let words = notify_of("notify = [\"notify-send\", \"Codex\"]").unwrap();
        assert_eq!(words, ["notify-send", "Codex"]);
    }
}
