//! Where the person's models come from, as the settings show them: each service with its key, its models and the
//! agents that work with it.

use serde::Serialize;

use crate::agents::AGENTS;
use crate::keyring::Keyring;
use crate::told::{OfService, Told};
use crate::{Api, Catalog, Entry, LOCAL, Paths, Result, Server, Unsent, shared, standing};

/// A service, or skyarch's own server of the models on this computer ([`LOCAL`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Service {
    pub id: String,
    pub name: String,
    /// `openai`, `anthropic`, `gemini`.
    pub api: Api,
    pub url: String,
    /// skyarch knows it; the person can't take it off the list, only its key and models.
    pub known: bool,
    /// It takes a key, and one is kept.
    pub takes_key: bool,
    pub has_key: bool,
    /// Why nothing is sent to it, if so: what the person has to do.
    pub needs: Option<Unsent>,
    /// The agents it works with, by name.
    pub works_with: Vec<&'static str>,
    /// Those of them that nobody knows it of: the first request shows it.
    pub unsure: Vec<&'static str>,
    /// Those it doesn't, and why.
    pub not_with: Vec<(&'static str, String)>,
    pub models: Vec<Entry>,
}

/// What people call the server.
pub fn name(server: &str) -> &str {
    match server {
        LOCAL => "This computer",
        crate::ANTHROPIC => "Anthropic",
        crate::OPENAI => "OpenAI",
        crate::OPENROUTER => "OpenRouter",
        crate::GEMINI => "Gemini",
        other => other,
    }
}

/// All of them, that of this computer first.
pub fn services(paths: &Paths) -> Result<Vec<Service>> {
    let catalog = Catalog::load(paths)?;
    let entries = crate::list(paths, &catalog)?;
    let keyring = Keyring::open().ok();
    let told = Told::load(paths);
    let needs = |server: &Server| {
        let kept = keyring.as_ref().and_then(|k| k.standing(server).ok());
        let needs = kept.unwrap_or_else(|| standing(server, None)).err();
        match needs {
            Some(Unsent::NoKey | Unsent::Confirm) if keyring.is_none() => Some(Unsent::NoKeyring),
            needs => needs,
        }
    };
    let servers = catalog.servers().into_iter();
    Ok(servers
        .map(|server| {
            let needs = needs(&server);
            let told = told.of(&server);
            service(server, told, &entries, needs)
        })
        .collect())
}

fn service(
    server: Server,
    told: Option<&OfService>,
    entries: &[Entry],
    needs: Option<Unsent>,
) -> Service {
    let not_with = AGENTS
        .iter()
        .filter_map(|agent| Some((agent.name, shared::fits(agent, &server, told).err()?)))
        .collect();
    let unsure = AGENTS.iter().filter(|agent| {
        let how = shared::fits(agent, &server, told);
        how.is_ok_and(|how| shared::is_unsure(&server, told, how))
    });
    let of_it = entries.iter().filter(|entry| entry.server == server.id);
    Service {
        name: name(&server.id).to_owned(),
        known: crate::builtin_servers().contains(&server),
        takes_key: server.key,
        has_key: server.key && matches!(needs, None | Some(Unsent::Confirm)),
        needs,
        works_with: shared::agents_for(&server, told),
        unsure: unsure.map(|agent| agent.name).collect(),
        not_with,
        models: of_it.cloned().collect(),
        id: server.id,
        api: server.api,
        url: server.url,
    }
}

/// Forgets a service: its key, its models, and itself if the person added it.
pub fn forget(paths: &Paths, server: &str) -> Result<()> {
    let known = Catalog::load(paths)?
        .server(server)
        .filter(|s| s.id != LOCAL);
    let known =
        known.ok_or_else(|| crate::Error::Invalid(format!("no service is named {server}")))?;
    // The key first: were that to fail, the service would still show that it has one.
    if known.key {
        Keyring::open()?.forget(&known)?;
    } else if let Ok(keyring) = Keyring::open() {
        // What is left of it would only spare a question.
        let _ = keyring.forget(&known);
    }
    Told::forget(paths, &known.id)?;
    // The keyring may have asked the person something meanwhile.
    Catalog::change(paths, |catalog| {
        catalog.remove(&known.id);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Hosted;

    #[test]
    fn a_service_says_who_works_with_it() {
        let mut catalog = Catalog::default();
        catalog
            .add_server(Server {
                id: "office".into(),
                api: Api::OpenAi,
                url: "http://10.0.0.2:8000".into(),
                bare: false,
                key: false,
            })
            .unwrap();
        for (server, model) in [("gemini", "g-4"), ("office", "m")] {
            let (server, model) = (server.into(), model.into());
            catalog
                .add_hosted(Hosted {
                    server,
                    model,
                    window: None,
                })
                .unwrap();
        }
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths::under(folder.path());
        let entries = crate::list(&paths, &catalog).unwrap();
        let of = |id: &str| {
            let server = catalog.server(id).unwrap();
            service(server, None, &entries, Some(Unsent::NoKey))
        };
        let gemini = of("gemini");
        assert_eq!(gemini.name, "Gemini");
        assert!(gemini.known && gemini.takes_key && !gemini.has_key);
        assert_eq!(
            gemini.works_with,
            ["skyarch", "Pi", "OpenCode", "Antigravity"]
        );
        assert_eq!(gemini.models.len(), 1);
        assert!(
            gemini
                .not_with
                .contains(&("Claude Code", "Only works with Claude".into()))
        );
        let office = of("office");
        assert!(!office.known && !office.takes_key);
        assert_eq!(office.name, "office");
        assert_eq!(office.works_with, ["skyarch", "Codex", "Pi", "OpenCode"]);
        assert_eq!(office.unsure, ["Codex"]);
        assert!(gemini.unsure.is_empty());
    }
}
