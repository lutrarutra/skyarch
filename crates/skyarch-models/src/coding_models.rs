//! Which model a developer agent of the person's is started with ([`crate::terminal`]), where they chose one in the card.
//!
//! It is given by the agent's own option, for the one start, and nothing is written into its settings. What there is to
//! choose from comes from the very program that will be started: skyarch's copy for its own agent has another sign-in, and
//! so may have other models. It is asked only by commands of its maker's that ask no model and cost nothing:
//!
//! | Agent | The option | The list | Network |
//! |---|---|---|---|
//! | Claude Code | `--model` | the short names its documentation has, each for the latest of its kind | no |
//! | Codex | `--model` | `codex debug models --bundled`: those this version knows | no |
//! | Pi | `--model` | `pi --list-models`, offline and without extensions | no |
//! | Antigravity | `--model` | `agy models`, if it says that it is signed in | yes: Google |
//! | OpenCode | none at its start (version 2; only `run` and `mini` have one) | | |

use std::path::Path;
use std::process::Command;

use serde::Deserialize;
use skyarch_apps::coding::{Model, Models, is_model};

use crate::agents::Agent;
use crate::terminal::{Found, plainly};
use crate::{Error, Result, antigravity, claude_code, codex, pi};

/// Whether `agent` can be told its model as it is started.
pub fn takes_model(agent: &Agent) -> bool {
    matches!(
        agent.id,
        claude_code::ID | codex::ID | pi::ID | antigravity::ID
    )
}

/// Has `command` start `agent` with `model`.
pub(crate) fn give(agent: &Agent, model: &str, command: &mut Command) -> Result<()> {
    if !takes_model(agent) {
        let name = agent.name;
        return Err(Error::Invalid(format!(
            "{name} can't be started with a model"
        )));
    }
    if !is_model(model) {
        return Err(Error::Invalid(format!("{model:?} is no model's name")));
    }
    command.arg("--model").arg(model);
    Ok(())
}

/// How it is found out which models `found` has.
#[derive(Debug)]
pub enum Asks {
    /// It is known.
    Known(Models),
    /// By these, one after the other: each has to succeed, and the last one's output is for [`read`].
    By(Vec<Command>),
}

pub fn asks(found: &Found) -> Asks {
    let agent = found.agent;
    let command = |arguments: &[&str]| {
        let mut command = plainly(found);
        // In no project, whose own settings might have programs started.
        command.args(arguments).current_dir(Path::new("/"));
        command
    };
    match agent.id {
        claude_code::ID => Asks::Known(Models::of(claude())),
        codex::ID => Asks::By(vec![command(&["debug", "models", "--bundled"])]),
        pi::ID => Asks::By(vec![command(&[
            "--offline",
            "--no-extensions",
            "--list-models",
        ])]),
        antigravity::ID => {
            // The person's own isn't to replace itself for this either.
            let quiet = |mut command: Command| {
                command.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
                command
            };
            Asks::By(vec![
                quiet(command(&["login", "--status"])),
                quiet(command(&["models"])),
            ])
        }
        _ => Asks::Known(Models::untaken(&format!(
            "{} can't be started with a model. Choose it in its window, with /models.",
            agent.name
        ))),
    }
}

/// What Claude Code calls the latest of each kind (<https://code.claude.com/docs/en/model-config>).
fn claude() -> Vec<Model> {
    [
        ("fable", "Fable", "For the hardest and longest tasks"),
        ("opus", "Opus", "For most coding and complex work"),
        ("sonnet", "Sonnet", "For lighter, well-defined tasks"),
        ("haiku", "Haiku", "Fast, for simple tasks"),
    ]
    .map(|(id, name, about)| Model {
        id: id.into(),
        name: name.into(),
        about: about.into(),
    })
    .into()
}

/// The models in what `agent` answered; none is said in words too.
pub fn read(agent: &Agent, answer: &str) -> Models {
    let mut models = match agent.id {
        codex::ID => read_codex(answer),
        pi::ID => read_pi(answer),
        antigravity::ID => read_antigravity(answer),
        _ => Vec::new(),
    };
    models.retain(|model| is_model(&model.id));
    if models.is_empty() {
        return Models::unknown(&match agent.id {
            pi::ID => "Pi has no models yet. Start it and sign in with /login.".to_owned(),
            _ => couldnt(agent),
        });
    }
    Models::of(models)
}

/// Said where it couldn't be asked.
pub fn couldnt(agent: &Agent) -> String {
    match agent.id {
        antigravity::ID => {
            "Antigravity lists its models only when it is signed in and online.".to_owned()
        }
        _ => format!("{} didn't say which models it has.", agent.name),
    }
}

/// Codex's catalog, as JSON; some of it is for Codex itself.
fn read_codex(answer: &str) -> Vec<Model> {
    #[derive(Deserialize)]
    struct Catalog {
        models: Vec<One>,
    }
    #[derive(Deserialize)]
    struct One {
        slug: String,
        display_name: String,
        description: Option<String>,
        visibility: String,
    }
    let models = serde_json::from_str(answer).map(|catalog: Catalog| catalog.models);
    let shown = models.unwrap_or_default().into_iter();
    shown
        .filter(|one| one.visibility == "list")
        .map(|one| Model {
            id: one.slug,
            name: one.display_name,
            about: one.description.unwrap_or_default(),
        })
        .collect()
}

/// Pi's table: the provider and the model come first, and neither has a space.
fn read_pi(answer: &str) -> Vec<Model> {
    let mut lines = answer.lines().map(|line| {
        let mut words = line.split_whitespace();
        (words.next(), words.next())
    });
    // Else it is a sentence.
    if !lines.any(|line| line == (Some("provider"), Some("model"))) {
        return Vec::new();
    }
    let model = |(provider, model): (Option<&str>, Option<&str>)| {
        let (provider, model) = (provider?, model?);
        Some(Model {
            id: format!("{provider}/{model}"),
            name: model.into(),
            about: provider.into(),
        })
    };
    lines.filter_map(model).collect()
}

/// Antigravity's lines: a name, a tab, and it in words. The effort is a part of both.
fn read_antigravity(answer: &str) -> Vec<Model> {
    let lines = answer.lines().filter_map(|line| line.split_once('\t'));
    lines
        .map(|(id, words)| Model {
            id: id.trim().into(),
            name: words.trim().into(),
            about: String::new(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(id: &str) -> &'static Agent {
        Agent::find(id).unwrap()
    }

    fn ids(models: &Models) -> Vec<&str> {
        models.models.iter().map(|m| m.id.as_str()).collect()
    }

    /// As version 0.180.0 answers, without what isn't read.
    #[test]
    fn codex_lists_what_people_choose_from() {
        let answer = r#"{"models":[
            {"slug":"a-sol","display_name":"A-Sol","description":"Fast.","visibility":"list","priority":1},
            {"slug":"b","display_name":"B","description":null,"visibility":"list"},
            {"slug":"--yolo","display_name":"C","description":null,"visibility":"list"},
            {"slug":"review","display_name":"Review","description":null,"visibility":"hide"}]}"#;
        let models = read(agent(codex::ID), answer);
        assert_eq!(ids(&models), ["a-sol", "b"]);
        assert_eq!(models.models[0].about, "Fast.");
        assert!(models.takes && models.why.is_none());
        let none = read(agent(codex::ID), "Error: no such command");
        assert!(none.takes && none.models.is_empty());
        assert_eq!(none.why.unwrap(), "Codex didn't say which models it has.");
    }

    /// As version 1.11.0 answers.
    #[test]
    fn pi_lists_a_table_or_says_that_there_is_none() {
        let answer = "\
provider    model                context  max-out  thinking  images
openai      gpt-4.1              1.0M     32.8K    no        yes   
openrouter  qwen/qwen3:free      128K     16.4K    no        yes   
";
        let models = read(agent(pi::ID), answer);
        assert_eq!(
            ids(&models),
            ["openai/gpt-4.1", "openrouter/qwen/qwen3:free"]
        );
        assert_eq!(models.models[1].about, "openrouter");
        let none = "No models available. Use /login to log into a provider via OAuth or API key. See:\n  /x/providers.md\n";
        let none = read(agent(pi::ID), none);
        assert!(none.models.is_empty() && none.why.unwrap().contains("/login"));
    }

    #[test]
    fn antigravity_lists_names_with_their_effort() {
        let answer = "gemini-helium-high\tGemini Helium (High)\nnano\tGemini Nano\nnot a model\n";
        let models = read(agent(antigravity::ID), answer);
        assert_eq!(ids(&models), ["gemini-helium-high", "nano"]);
        assert_eq!(models.models[0].name, "Gemini Helium (High)");
    }

    #[test]
    fn who_takes_a_model_can_be_asked_and_who_doesnt_says_so() {
        for agent in crate::agents::AGENTS.iter().filter(|a| a.is_harness()) {
            let found = Found {
                agent,
                program: "/x/program".into(),
                own: true,
            };
            match asks(&found) {
                Asks::Known(models) => {
                    assert_eq!(models.takes, takes_model(agent));
                    assert_eq!(models.models.is_empty(), !models.takes);
                    assert_eq!(models.why.is_some(), !models.takes);
                    assert!(models.models.iter().all(|model| is_model(&model.id)));
                }
                Asks::By(commands) => {
                    assert!(takes_model(agent) && !commands.is_empty());
                }
            }
        }
    }
}
