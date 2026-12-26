//! The agent that answers requests a model is needed for: skyarch's own loop with the active
//! model, or a coding harness that the user had skyarch download and signed in to themselves
//! (docs/architecture.md, "Third-party agents and harnesses"): always skyarch's own copy of it, never
//! one they installed for other work. The choice is kept in the catalog.

use std::path::{Path, PathBuf};

use crate::{Catalog, Error, Paths, Result, antigravity, claude_code, codex, opencode, pi};

/// skyarch's own agent: the built-in loop with the active model.
pub const SKYARCH: &str = "skyarch";

/// An agent to choose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Agent {
    /// How it is named in the catalog and on the command line: `claude-code`.
    pub id: &'static str,
    /// Its name for people: `Claude Code`.
    pub name: &'static str,
    /// The name of a harness's program; empty for skyarch's own.
    pub program: &'static str,
    /// How the user signs in to it, themselves: skyarch never handles a harness's credentials.
    pub sign_in: &'static str,
}

/// Every agent skyarch can use, its own first.
pub const AGENTS: &[Agent] = &[
    Agent {
        id: SKYARCH,
        name: "skyarch",
        program: "",
        sign_in: "",
    },
    Agent {
        id: claude_code::ID,
        name: "Claude Code",
        program: "claude",
        sign_in: "run `skyarch agent sign-in claude-code` in a terminal",
    },
    Agent {
        id: codex::ID,
        name: "Codex",
        program: "codex",
        sign_in: "run `skyarch agent sign-in codex` in a terminal",
    },
    Agent {
        id: pi::ID,
        name: "Pi",
        program: "pi",
        sign_in: "run `skyarch agent sign-in pi` in a terminal",
    },
    Agent {
        id: opencode::ID,
        name: "OpenCode",
        program: "opencode",
        sign_in: "run `skyarch agent sign-in opencode` in a terminal",
    },
    Agent {
        id: antigravity::ID,
        name: "Antigravity",
        program: "agy",
        sign_in: "run `skyarch agent sign-in antigravity` in a terminal",
    },
];

impl Agent {
    /// The agent with this ID.
    pub fn find(id: &str) -> Option<&'static Agent> {
        AGENTS.iter().find(|a| a.id == id)
    }

    /// Whether it is a harness, not skyarch's own loop.
    pub fn is_harness(&self) -> bool {
        !self.program.is_empty()
    }

    /// The version of a harness that skyarch keeps a copy of its own of ([`crate::own`]), and where that
    /// is once it is installed.
    pub fn own_copy(&self) -> Option<(&'static str, Result<PathBuf>)> {
        match self.id {
            claude_code::ID => {
                let places = claude_code::Places::user();
                Some((claude_code::PROGRAM.version, places.map(|p| p.program())))
            }
            codex::ID => {
                let places = codex::Places::user();
                Some((codex::PROGRAM.version, places.map(|p| p.program())))
            }
            pi::ID => Some((pi::PROGRAM.version, pi::Places::user().map(|p| p.program()))),
            opencode::ID => {
                let places = opencode::Places::user();
                Some((opencode::PROGRAM.version, places.map(|p| p.program())))
            }
            antigravity::ID => {
                let places = antigravity::Places::user();
                Some((antigravity::VERSION, places.map(|p| p.program())))
            }
            _ => None,
        }
    }

    /// What is said of it while it is turned off.
    pub fn off(&self) -> String {
        format!(
            "{} is turned off in skyarch: `skyarch agent on {}` turns it on",
            self.name, self.id
        )
    }

    /// Where skyarch's copy of its program is installed. One on `PATH` or in `~/.local/bin` is the
    /// user's own: it isn't the version skyarch was tried with, and has their account and settings.
    pub fn installed(&self) -> Option<PathBuf> {
        let program = self.own_copy()?.1.ok()?;
        is_executable(&program).then_some(program)
    }

    /// That it isn't installed, and that another isn't used.
    pub fn missing(&self) -> String {
        let version = self.own_copy().map_or("", |(version, _)| version);
        format!(
            "{} {version} isn't installed: get it in the settings, under Agents (skyarch uses its own copy, not \
             one on PATH)",
            self.name
        )
    }
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// The chosen agent: skyarch's own unless another was chosen and is still known.
pub fn chosen(paths: &Paths) -> Result<&'static Agent> {
    let catalog = Catalog::load(paths)?;
    Ok(catalog
        .agent
        .as_deref()
        .and_then(Agent::find)
        .unwrap_or(&AGENTS[0]))
}

/// Turns the harness `id` on or off. One that is off is never started, whether to answer, to say
/// what it offers or to read its limits. If it was the agent, skyarch's own is again.
pub fn turn(paths: &Paths, id: &str, on: bool) -> Result<&'static Agent> {
    let agent = find(id)?;
    if !agent.is_harness() {
        return Err(Error::Invalid(
            "skyarch's own agent is always there: choose another with `skyarch agent use`".into(),
        ));
    }
    Catalog::change(paths, |catalog| {
        if on {
            catalog.agents_off.remove(agent.id);
        } else {
            catalog.agents_off.insert(agent.id.to_owned());
            catalog.agent.take_if(|chosen| chosen == agent.id);
        }
        Ok(agent)
    })
}

/// Whether `agent` is turned off.
pub fn is_off(paths: &Paths, agent: &Agent) -> Result<bool> {
    Ok(Catalog::load(paths)?.agents_off.contains(agent.id))
}

/// The program to start the harness `agent` with: everything that starts one asks here, each time,
/// also the folders of those skyarch keeps a copy of its own of (their `Places::command`). An error
/// when it isn't installed, is turned off, or whether it is can't be told.
pub fn program(paths: &Paths, agent: &Agent) -> Result<PathBuf> {
    if is_off(paths, agent)? {
        return Err(Error::Invalid(agent.off()));
    }
    agent
        .installed()
        .ok_or_else(|| Error::Invalid(agent.missing()))
}

/// The same for the harness `id` and the user's choices.
pub(crate) fn users_program(id: &str) -> Result<PathBuf> {
    program(&Paths::user()?, find(id)?)
}

/// Makes `id` the agent. A harness must be installed; signing in to it is the user's.
pub fn choose(paths: &Paths, id: &str) -> Result<&'static Agent> {
    let agent = usable(paths, id)?;
    Catalog::change(paths, |catalog| {
        catalog.agent = agent.is_harness().then(|| agent.id.to_owned());
        Ok(agent)
    })
}

/// An agent's default model and effort: for chats not given their own.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Defaults {
    /// The model, as the agent names it (`opus`, `gpt-6-luna`). None: the agent's own default.
    /// Not used for skyarch's own agent, whose model is the catalog's `active`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The effort (`low` … `max`). None: auto, the model's own default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

/// The default agent, model and effort: who answers a chat without a choice of its own. A chosen
/// agent this version doesn't know is an error: another one doesn't answer in its place.
pub fn defaults(paths: &Paths) -> Result<(&'static Agent, Defaults)> {
    if let Some(id) = Catalog::load(paths)?.agent
        && Agent::find(&id).is_none()
    {
        return Err(Error::Invalid(format!(
            "the agent chosen, {id:?}, isn't known here: choose another"
        )));
    }
    let agent = chosen(paths)?;
    Ok((agent, defaults_of(paths, agent)?))
}

/// The default model and effort of `agent` (skyarch's own: the active model).
pub fn defaults_of(paths: &Paths, agent: &Agent) -> Result<Defaults> {
    let catalog = Catalog::load(paths)?;
    let mut defaults = catalog
        .agent_defaults
        .get(agent.id)
        .cloned()
        .unwrap_or_default();
    if !agent.is_harness() {
        defaults.model = catalog.active.clone();
    }
    Ok(defaults)
}

/// Sets the default `model` and `effort` of the agent `id` (None: its own default, auto), whether
/// or not it is the default agent. For skyarch's own agent a model is chosen as `skyarch models
/// use` does.
pub fn set_defaults(
    paths: &Paths,
    id: &str,
    model: Option<&str>,
    effort: Option<&str>,
) -> Result<&'static Agent> {
    keep_defaults(paths, usable(paths, id)?, model, effort)
}

/// [`set_defaults`] without a look at whether the agent is installed, which the user's folders say, not `paths`.
pub fn keep_defaults(
    paths: &Paths,
    agent: &'static Agent,
    model: Option<&str>,
    effort: Option<&str>,
) -> Result<&'static Agent> {
    if !agent.is_harness()
        && let Some(model) = model
    {
        crate::choose(paths, model)?;
    }
    let defaults = Defaults {
        model: model.filter(|_| agent.is_harness()).map(str::to_owned),
        effort: effort.map(str::to_owned),
    };
    Catalog::change(paths, |catalog| {
        if defaults == Defaults::default() {
            catalog.agent_defaults.remove(agent.id);
        } else {
            catalog.agent_defaults.insert(agent.id.to_owned(), defaults);
        }
        Ok(agent)
    })
}

fn find(id: &str) -> Result<&'static Agent> {
    Agent::find(id).ok_or_else(|| {
        let ids: Vec<&str> = AGENTS.iter().map(|a| a.id).collect();
        Error::Invalid(format!("no agent {id:?}: choose one of {}", ids.join(", ")))
    })
}

/// The agent `id`, if it can be chosen: known, and a harness that may be started ([`program`]).
pub fn usable(paths: &Paths, id: &str) -> Result<&'static Agent> {
    let agent = find(id)?;
    if agent.is_harness() {
        program(paths, agent)?;
    }
    Ok(agent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skyarch_is_the_default_and_is_kept_out_of_the_file() {
        let root = std::env::temp_dir().join(format!("skyarch-agents-{}", std::process::id()));
        let paths = Paths::under(&root);
        assert_eq!(chosen(&paths).unwrap().id, SKYARCH);
        assert!(choose(&paths, "no-such-agent").is_err());
        choose(&paths, SKYARCH).unwrap();
        assert_eq!(Catalog::load(&paths).unwrap().agent, None);
        // A choice the catalog names but this skyarch doesn't know is shown as its own.
        let mut catalog = Catalog::load(&paths).unwrap();
        catalog.agent = Some("gone".into());
        catalog.save(&paths).unwrap();
        assert_eq!(chosen(&paths).unwrap().id, SKYARCH);
        // It doesn't answer in the other's place, though.
        assert!(super::defaults(&paths).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn defaults_are_kept_per_agent() {
        let root = std::env::temp_dir().join(format!("skyarch-defaults-{}", std::process::id()));
        let paths = Paths::under(&root);
        let (agent, defaults) = super::defaults(&paths).unwrap();
        assert_eq!((agent.id, defaults), (SKYARCH, Defaults::default()));
        set_defaults(&paths, SKYARCH, None, Some("high")).unwrap();
        choose(&paths, SKYARCH).unwrap();
        let (agent, defaults) = super::defaults(&paths).unwrap();
        assert_eq!(
            (agent.id, defaults.effort.as_deref()),
            (SKYARCH, Some("high"))
        );
        // Back to auto: nothing kept.
        set_defaults(&paths, SKYARCH, None, None).unwrap();
        assert!(Catalog::load(&paths).unwrap().agent_defaults.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_harness_turned_off_is_neither_chosen_nor_started() {
        let root = std::env::temp_dir().join(format!("skyarch-off-{}", std::process::id()));
        let paths = Paths::under(&root);
        let harnesses = || AGENTS.iter().filter(|a| a.is_harness());
        for harness in harnesses() {
            let mut catalog = Catalog::load(&paths).unwrap();
            catalog.agent = Some(harness.id.into());
            catalog.save(&paths).unwrap();
            assert!(!is_off(&paths, harness).unwrap());
            turn(&paths, harness.id, false).unwrap();
            for other in harnesses() {
                assert_eq!(is_off(&paths, other).unwrap(), other.id == harness.id);
            }
            // skyarch's own answers in its place.
            assert_eq!(super::defaults(&paths).unwrap().0.id, SKYARCH);
            // Said whether or not it is installed here.
            let off = |e: Error| assert!(e.to_string().contains(&harness.off()), "{e}");
            off(program(&paths, harness).unwrap_err());
            off(choose(&paths, harness.id).unwrap_err());
            off(set_defaults(&paths, harness.id, None, Some("low")).unwrap_err());
            turn(&paths, harness.id, true).unwrap();
            assert!(!is_off(&paths, harness).unwrap());
        }
        let codex = Agent::find("codex").unwrap();
        assert!(turn(&paths, SKYARCH, false).is_err());
        assert!(turn(&paths, "no-such-agent", false).is_err());
        // What can't be told isn't started.
        std::fs::write(&paths.catalog, "{cut o").unwrap();
        assert!(program(&paths, codex).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ids_are_unique() {
        let mut ids: Vec<&str> = AGENTS.iter().map(|a| a.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), AGENTS.len());
        assert!(!AGENTS[0].is_harness());
    }
}
