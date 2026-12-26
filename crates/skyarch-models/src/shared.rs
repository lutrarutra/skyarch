//! Which agent can use which of the person's own models: those of a service they added a key for, and those
//! on this computer. They are added once, and every agent that works with them can have them.
//!
//! This is the one table of it. An agent is given a model only where its maker documents an address of the
//! user's own for it, in a protocol the service documents too; nothing is translated on the way
//! (docs/reports/shared-models.md has the sources and what was tried). Where the documents are silent, the
//! answer is no, and [`fits`] says why in a few words for people.
//!
//! In an agent's settings such a model is named `skyarch/<server>/<model>` ([`id`]), so it can't be taken for
//! one of the agent's own, which its own sign-in pays for.

use skyarch_model::{About, Effort};

use crate::agents::{Agent, SKYARCH};
use crate::told::{OfService, Told};
use crate::{Api, LOCAL, Paths, Result, Server};
use crate::{Catalog, Entry, antigravity, claude_code, codex, opencode, pi};

use Speaks::{Chat, Gemini, Messages, Responses};
pub use skyarch_model::Speaks;

/// What the name of a shared model begins with in an agent's settings.
const PREFIX: &str = "skyarch/";

/// How the model `name` (`openai/gpt-6-luna`) is named in an agent's settings.
pub fn id(name: &str) -> String {
    format!("{PREFIX}{name}")
}

/// The shared model that `model` names in an agent's settings; none for one of the agent's own.
pub fn named(model: &str) -> Option<&str> {
    model.strip_prefix(PREFIX)
}

/// What `server` speaks by its maker's documents, the best first; of another one, by what it `told`.
fn of_server(server: &Server, told: Option<&OfService>) -> Vec<Speaks> {
    match (server.api, server.id.as_str()) {
        (Api::Anthropic, _) => vec![Messages],
        (Api::Gemini, _) => vec![Gemini, Chat],
        (Api::OpenAi, crate::OPENAI) => vec![Responses, Chat],
        (Api::OpenAi, LOCAL | crate::OPENROUTER) => vec![Chat, Responses, Messages],
        (Api::OpenAi, _) => {
            let mut all = vec![Chat];
            // As long as it isn't known, a request shows it.
            if told.is_none_or(|told| !told.silent.contains(&Responses)) {
                all.push(Responses);
            }
            if told.is_some_and(|told| told.speaks.contains(&Messages)) {
                all.push(Messages);
            }
            all
        }
    }
}

/// Whether nobody knows yet that `server` can be asked by `how`: it is one of the person's own, and neither said so nor
/// was asked.
pub fn is_unsure(server: &Server, told: Option<&OfService>, how: Speaks) -> bool {
    how == Responses
        && server.api == Api::OpenAi
        && !crate::builtin_servers().contains(server)
        && told.is_none_or(|told| !told.speaks.contains(&how) && !told.silent.contains(&how))
}

/// What the agent speaks to an address that its user sets, by its maker's documents.
fn of_agent(agent: &Agent) -> &'static [Speaks] {
    match agent.id {
        SKYARCH => &[Messages, Chat],
        claude_code::ID => &[Messages],
        codex::ID => &[Responses],
        pi::ID | opencode::ID => &[Messages, Responses, Chat, Gemini],
        antigravity::ID => &[Gemini],
        _ => &[],
    }
}

/// How `agent` asks a model of `server`, or in a few words why it can't.
pub fn fits(
    agent: &Agent,
    server: &Server,
    told: Option<&OfService>,
) -> std::result::Result<Speaks, String> {
    // Anthropic: "doesn't support routing Claude Code to non-Claude models through any gateway", and of keys only
    // its own and three clouds' are named.
    if agent.id == claude_code::ID && server.id != crate::ANTHROPIC {
        return Err("Only works with Claude".into());
    }
    first_of(agent, &of_server(server, told))
}

fn first_of(agent: &Agent, server: &[Speaks]) -> std::result::Result<Speaks, String> {
    let speaks = of_agent(agent);
    let both = server.iter().find(|how| speaks.contains(how)).copied();
    both.ok_or_else(|| match agent.id {
        antigravity::ID => "Only works with Gemini".into(),
        _ => format!("Doesn't work with {}", agent.name),
    })
}

/// The same for one of its models: Antigravity asks only those it knows by name.
pub fn answers(
    agent: &Agent,
    server: &Server,
    told: Option<&OfService>,
    model: &str,
) -> std::result::Result<Speaks, String> {
    let mut speaks = fits(agent, server, told)?;
    // OpenRouter tells it of each model.
    let its = told.and_then(|told| told.model(model)?.about.speaks.as_ref());
    if let Some(its) = its {
        let mut both = of_server(server, told);
        both.retain(|how| its.contains(how));
        speaks = first_of(agent, &both)?;
    }
    let known = antigravity::BY_KEY.iter().any(|(known, _)| *known == model);
    match agent.id == antigravity::ID && !known {
        true => Err("Not one that Antigravity knows".into()),
        false => Ok(speaks),
    }
}

/// The efforts that the person can choose for a model of `server` in `agent`. Pi and OpenCode have to be told
/// what a model that they don't know takes, and skyarch doesn't yet.
pub fn efforts(agent: &Agent, server: &Server, model: &str, about: &About) -> Vec<Effort> {
    match agent.id {
        antigravity::ID => antigravity::BY_KEY
            .iter()
            .find(|(known, _)| *known == model)
            .map_or(Vec::new(), |(_, efforts)| efforts.to_vec()),
        pi::ID | opencode::ID => Vec::new(),
        _ => crate::efforts_told(server, model, about),
    }
}

/// The agents that work with `server`, by name.
pub fn agents_for(server: &Server, told: Option<&OfService>) -> Vec<&'static str> {
    let all = crate::agents::AGENTS.iter();
    all.filter(|agent| fits(agent, server, told).is_ok())
        .map(|agent| agent.name)
        .collect()
}

/// A model the person has added.
#[derive(Debug, Clone)]
pub struct Offer {
    pub entry: Entry,
    pub server: Server,
    /// How an agent asks it, or why it can't.
    pub fits: std::result::Result<Speaks, String>,
}

/// Every model the person has added, and whether `agent` can use it.
pub fn offers(paths: &Paths, agent: &Agent) -> Result<Vec<Offer>> {
    let catalog = Catalog::load(paths)?;
    let entries = crate::list(paths, &catalog)?;
    let told = Told::load(paths);
    Ok(entries
        .into_iter()
        .filter_map(|entry| {
            let server = catalog.server(&entry.server)?;
            let fits = answers(agent, &server, told.of(&server), &entry.model);
            Some(Offer {
                entry,
                server,
                fits,
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::AGENTS;

    #[test]
    fn the_table_is_that_of_the_report() {
        let mut servers = crate::builtin_servers();
        for (id, api) in [("mine", Api::OpenAi), ("other", Api::Anthropic)] {
            servers.push(Server {
                id: id.into(),
                api,
                url: "https://models.example.com".into(),
                bare: false,
                key: true,
            });
        }
        let table: Vec<(&str, Vec<Option<Speaks>>)> = AGENTS
            .iter()
            .map(|agent| {
                let fits = servers.iter().map(|server| fits(agent, server, None).ok());
                (agent.id, fits.collect())
            })
            .collect();
        let columns: Vec<&str> = servers.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            columns,
            [
                "local",
                "anthropic",
                "openai",
                "gemini",
                "openrouter",
                "mine",
                "other"
            ]
        );
        let (m, r, c, g) = (Some(Messages), Some(Responses), Some(Chat), Some(Gemini));
        let all = vec![c, m, r, g, c, c, m];
        assert_eq!(
            table,
            [
                ("skyarch", vec![c, m, c, c, c, c, m]),
                ("claude-code", vec![None, m, None, None, None, None, None]),
                // Of "mine" it isn't known yet.
                ("codex", vec![r, None, r, None, r, r, None]),
                ("pi", all.clone()),
                ("opencode", all),
                ("antigravity", vec![None, None, None, g, None, None, None]),
            ]
        );
    }

    #[test]
    fn antigravity_asks_only_models_it_knows() {
        let gemini = crate::builtin_servers()
            .into_iter()
            .find(|server| server.id == crate::GEMINI)
            .unwrap();
        let agent = |id: &str| Agent::find(id).unwrap();
        let known = answers(agent("antigravity"), &gemini, None, "gemini-4-carbon");
        assert_eq!(known, Ok(Gemini));
        assert!(answers(agent("antigravity"), &gemini, None, "gemini-3-pro-preview").is_err());
        assert_eq!(
            answers(agent("pi"), &gemini, None, "gemini-3-pro-preview"),
            Ok(Gemini)
        );
        assert_eq!(
            efforts(
                agent("antigravity"),
                &gemini,
                "gemini-4-carbon",
                &About::default()
            )
            .len(),
            3
        );
        assert!(efforts(agent("pi"), &gemini, "gemini-4-carbon", &About::default()).is_empty());
    }

    #[test]
    fn what_a_service_speaks_is_by_what_it_said_or_did() {
        let codex = Agent::find("codex").unwrap();
        let claude = Agent::find("skyarch").unwrap();
        let mine = Server {
            id: "mine".into(),
            api: Api::OpenAi,
            url: "https://models.example.com".into(),
            bare: false,
            key: true,
        };
        let of = |speaks: &[Speaks], silent: &[Speaks]| {
            let mut of = OfService::default();
            of.speaks = speaks.to_vec();
            of.silent = silent.to_vec();
            of
        };
        assert_eq!(fits(codex, &mine, None), Ok(Responses));
        assert!(is_unsure(&mine, None, Responses) && !is_unsure(&mine, None, Chat));
        let speaks = of(&[Responses, Messages], &[]);
        assert_eq!(fits(codex, &mine, Some(&speaks)), Ok(Responses));
        assert!(!is_unsure(&mine, Some(&speaks), Responses));
        let silent = of(&[], &[Responses]);
        let why = "Doesn't work with Codex".to_owned();
        assert_eq!(fits(codex, &mine, Some(&silent)), Err(why));
        assert_eq!(fits(claude, &mine, Some(&silent)), Ok(Chat));
        // OpenRouter has models that can be asked in one way only.
        let only = skyarch_model::Offered {
            id: "maker/m".into(),
            about: About {
                speaks: Some(vec![Chat]),
                ..About::default()
            },
            ..skyarch_model::Offered::default()
        };
        let mut told = of(&[], &[]);
        told.models.push(only);
        let known = crate::builtin_servers();
        let openrouter = known.iter().find(|s| s.id == crate::OPENROUTER).unwrap();
        assert!(answers(codex, openrouter, Some(&told), "maker/m").is_err());
        assert_eq!(
            answers(claude, openrouter, Some(&told), "maker/m"),
            Ok(Chat)
        );
        assert_eq!(
            answers(codex, openrouter, Some(&told), "maker/n"),
            Ok(Responses)
        );
    }

    #[test]
    fn a_shared_model_is_told_from_an_agents_own() {
        let id = id("openrouter/qwen/qwen3-vl-235b");
        assert_eq!(id, "skyarch/openrouter/qwen/qwen3-vl-235b");
        assert_eq!(named(&id), Some("openrouter/qwen/qwen3-vl-235b"));
        assert_eq!(named("openai/gpt-6-luna"), None);
        assert_eq!(named("opus"), None);
    }

    #[test]
    fn a_reason_is_a_few_words() {
        for agent in AGENTS {
            for server in crate::builtin_servers() {
                if let Err(why) = fits(agent, &server, None) {
                    assert!(why.split(' ').count() <= 5, "{why}");
                }
            }
        }
    }
}
