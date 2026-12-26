//! Which agent, model and effort is meant by what a person says: "Claude 5.6 low effort", "Codex on high", "the
//! cheap one for skyarch". Only what the agents themselves say they have is found, never guessed: where several fit,
//! the answer names them.

use serde_json::Value;

use super::pick::{fitting, near, unclear, words};
use crate::desktop::Error;

/// How the setting writes an agent's own default, and a model's own effort.
pub const OWN: &str = "its-own";
pub const AUTO: &str = "auto";
/// What people call efforts, besides their names.
const EFFORTS: [&str; 8] = [
    "none", "minimal", "low", "medium", "high", "xhigh", "max", AUTO,
];
/// Words beside a model's name that name nothing.
const BESIDE: [&str; 17] = [
    // "the system agent" and "my main model" are the one that answers new chats, which comes first anyway.
    "system",
    "agent",
    "agents",
    "main",
    "my",
    "model",
    "models",
    "effort",
    "reasoning",
    "with",
    "at",
    "on",
    "and",
    "the",
    "for",
    "in",
    "version",
];

/// A model of an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub agent: String,
    pub agent_name: String,
    pub id: String,
    pub name: String,
    about: String,
    efforts: Vec<String>,
}

/// What an agent uses in new chats.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Used {
    pub agent: String,
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl Used {
    /// As the setting takes it: `claude-code opus low`.
    pub fn written(&self) -> String {
        format!(
            "{} {} {}",
            self.agent,
            self.model.as_deref().unwrap_or(OWN),
            self.effort.as_deref().unwrap_or(AUTO)
        )
    }

    /// That, read again.
    pub fn read(text: &str) -> Option<Used> {
        let (agent, rest) = text.split_once(' ')?;
        let (model, effort) = rest.rsplit_once(' ')?;
        let some = |text: &str, not: &str| (text != not).then(|| text.to_owned());
        Some(Used {
            agent: agent.to_owned(),
            model: some(model, OWN),
            effort: some(effort, AUTO),
        })
    }
}

/// The models in what `Agents1` tells, of the agents that can be used.
pub fn all(agents: &Value) -> Vec<Model> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let mut all = Vec::new();
    for agent in agents.as_array().into_iter().flatten() {
        if agent["off"] == true || agent["installed"] == false {
            continue;
        }
        for model in agent["models"].as_array().into_iter().flatten() {
            let efforts = model["efforts"].as_array().into_iter().flatten();
            all.push(Model {
                agent: text(&agent["id"]),
                agent_name: text(&agent["name"]),
                id: text(&model["id"]),
                name: text(&model["name"]),
                about: text(&model["description"]),
                efforts: efforts.map(text).collect(),
            });
        }
    }
    all
}

/// What `agent` uses in new chats, as the same tells.
pub fn used(agents: &Value, agent: &str) -> Option<Used> {
    let one = agents.as_array()?.iter().find(|a| a["id"] == agent)?;
    let own = |name: &str| one["defaults"][name].as_str().map(str::to_owned);
    Some(Used {
        agent: agent.to_owned(),
        model: own("model"),
        effort: own("effort"),
    })
}

impl Model {
    /// `Claude Code: Opus 5.6`.
    pub fn told(&self) -> String {
        format!("{}: {}", self.agent_name, self.name)
    }

    fn agents_words(&self) -> Vec<String> {
        words(&format!("{} {}", self.agent_name, self.agent))
    }

    fn own_words(&self) -> Vec<String> {
        words(&format!("{} {}", self.name, self.id))
    }
}

/// The said words, with those that dictation took apart put together: "sky arc" is skyarch, "open code" OpenCode.
fn together(said: Vec<String>, agents: &[String]) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for word in said {
        let joined = words.last().map(|last| format!("{last}{word}"));
        let known = |word: &str| agents.iter().any(|agent| near(agent, word));
        match (joined, words.last_mut()) {
            (Some(joined), Some(last)) if known(&joined) && !known(last) => *last = joined,
            _ => words.push(word),
        }
    }
    words
}

/// What `said` means, `default` being the agent that answers new chats. What isn't said stays as it is: an effort
/// alone is for the model in use.
pub fn meant(said: &str, agents: &Value, default: &str) -> Result<Used, Error> {
    let all = all(agents);
    if let Some(used) = Used::read(said).filter(|used| {
        let known = |m: &Model| m.agent == used.agent && Some(&m.id) == used.model.as_ref();
        let own = used.model.is_none() && all.iter().any(|m| m.agent == used.agent);
        (own || all.iter().any(known)) && used.effort.as_deref().is_none_or(is_effort)
    }) {
        return Ok(used);
    }
    let mut names: Vec<String> = all.iter().flat_map(Model::agents_words).collect();
    names.dedup();
    let mut said_words = together(words(&said.replace("extra high", "xhigh")), &names);
    let effort = take_effort(&mut said_words);
    said_words.retain(|word| !BESIDE.contains(&word.as_str()));
    let model = match said_words.is_empty() {
        true => in_use(agents, &all, default)?,
        false => find(said, &said_words, &all, agents, default)?,
    };
    let before = used(agents, &model.agent);
    let effort = match effort {
        Some(effort) if effort == AUTO => None,
        Some(effort) if model.efforts.contains(&effort) => Some(effort),
        Some(effort) => {
            let takes = match model.efforts.is_empty() {
                true => "takes no effort".to_owned(),
                false => format!("takes the efforts {}", model.efforts.join(", ")),
            };
            return Err(format!("{} {takes}, not {effort}", model.told()).into());
        }
        // The one there was, where this model has it too.
        None => before
            .and_then(|used| used.effort)
            .filter(|effort| model.efforts.contains(effort)),
    };
    Ok(Used {
        agent: model.agent.clone(),
        model: Some(model.id.clone()),
        effort,
    })
}

fn is_effort(word: &str) -> bool {
    EFFORTS.contains(&word)
}

/// The effort among the words, taken out: the one before "effort", else the last one. In "Codex Max high" the first is
/// a part of the name.
fn take_effort(said: &mut Vec<String>) -> Option<String> {
    let before = said.iter().position(|word| near(word, "effort"));
    let at = before
        .and_then(|at| at.checked_sub(1))
        .filter(|at| is_effort(&said[*at]))
        .or_else(|| said.iter().rposition(|word| is_effort(word)))?;
    Some(said.remove(at))
}

/// The model that the system agent uses.
fn in_use<'a>(agents: &Value, all: &'a [Model], default: &str) -> Result<&'a Model, Error> {
    let used = used(agents, default).and_then(|used| used.model);
    let mut its = all.iter().filter(|m| m.agent == default);
    let is = |m: &&Model| Some(&m.id) == used.as_ref();
    its.clone()
        .find(is)
        .or_else(|| its.next())
        .ok_or_else(|| format!("the agent {default} has no models now: is it signed in?").into())
}

fn find<'a>(
    whole: &str,
    said: &[String],
    all: &'a [Model],
    agents: &Value,
    default: &str,
) -> Result<&'a Model, Error> {
    let both = |m: &Model| [m.agents_words(), m.own_words()].concat();
    let mut fit = fitting(said, all, both);
    if fit.is_empty() {
        // An entry such as "Default" says only in its description which one it is.
        fit = fitting(said, all, |m| [both(m), words(&m.about)].concat());
    }
    // Only an agent was named: the model it uses stays.
    let agents_alone = |m: &&Model| {
        let its = m.agents_words();
        said.iter().all(|word| its.iter().any(|w| near(w, word)))
    };
    if let Some(first) = fit.first().filter(|_| fit.iter().all(agents_alone))
        && fit.iter().all(|m| m.agent == first.agent)
    {
        return in_use(agents, all, &first.agent);
    }
    // One whose agent was named, before others that only have a like model.
    let named: Vec<&Model> = fit
        .iter()
        .filter(|m| {
            m.agents_words()
                .iter()
                .any(|w| said.iter().any(|s| s != "code" && near(s, w)))
        })
        .copied()
        .collect();
    if !named.is_empty() {
        fit = named;
    }
    // The same model with two agents: the one that answers new chats, if it is one of them.
    let own: Vec<&Model> = fit.iter().filter(|m| m.agent == default).copied().collect();
    if own.len() == 1 {
        fit = own;
    }
    const TOLD: usize = 8;
    let told = |models: &[&Model]| {
        let mut told: Vec<String> = models.iter().take(TOLD).map(|m| m.told()).collect();
        if models.len() > TOLD {
            told.push(format!("{} more", models.len() - TOLD));
        }
        told.join("; ")
    };
    match fit[..] {
        [one] => Ok(one),
        [] => {
            // Those that share the most with what was said.
            let shares = |m: &Model| {
                let its = both(m);
                said.iter()
                    .filter(|word| its.iter().any(|w| near(w, word)))
                    .count()
            };
            let most = all.iter().map(shares).max().unwrap_or_default();
            let close: Vec<&Model> = all.iter().filter(|m| shares(m) == most).collect();
            Err(format!(
                "no agent here has a model {whole:?}. There are: {}. Ask the person which one they mean",
                told(&close)
            )
            .into())
        }
        _ => Err(unclear(whole, &told(&fit))),
    }
}

/// The models that `said`, a whole request, may be about: those that share the most of its words, the system agent's
/// first. None where it names neither an agent nor a model.
pub fn about<'a>(said: &[String], all: &'a [Model], default: &str) -> Vec<&'a Model> {
    let mut names: Vec<String> = all.iter().flat_map(Model::agents_words).collect();
    names.dedup();
    let said = together(said.to_vec(), &names);
    let shares = |m: &Model| {
        let its = [m.agents_words(), m.own_words()].concat();
        said.iter()
            .filter(|word| its.iter().any(|w| near(w, word)))
            .count()
    };
    let most = all.iter().map(shares).max().unwrap_or_default();
    if most == 0 {
        return all.iter().filter(|m| m.agent == default).collect();
    }
    let mut about: Vec<&Model> = all.iter().filter(|m| shares(m) == most).collect();
    about.sort_by_key(|m| m.agent != default);
    about
}

/// Whether the words name the agent or the model of `used`, or, where only the effort is another than in `before`, that.
pub fn names(said: &[String], used: &Used, before: Option<&Used>, all: &[Model]) -> bool {
    let same = before.is_some_and(|b| (&b.agent, &b.model) == (&used.agent, &used.model));
    if same {
        if before.is_some_and(|b| b.effort == used.effort) {
            // Nothing changes.
            return true;
        }
        let effort = used.effort.as_deref().unwrap_or(AUTO);
        return said.iter().any(|w| w == effort || near(w, "effort"));
    }
    let model = all
        .iter()
        .find(|m| m.agent == used.agent && Some(&m.id) == used.model.as_ref());
    let its = match model {
        Some(model) => [model.agents_words(), model.own_words()].concat(),
        None => words(&used.agent),
    };
    let names: Vec<String> = all.iter().flat_map(Model::agents_words).collect();
    let said = together(said.to_vec(), &names);
    // A word that every agent's name may have ("code") names none.
    said.iter()
        .any(|w| w != "code" && its.iter().any(|i| near(i, w)))
}

#[cfg(test)]
pub mod tests {
    use serde_json::json;

    use super::*;

    /// As `Agents1` tells them.
    pub fn agents() -> Value {
        let model = |id: &str, name: &str| json!({ "id": id, "name": name, "description": "", "efforts": ["low", "medium", "high", "max"] });
        json!([
            { "id": "skyarch", "name": "skyarch", "installed": true,
              "models": [model("local/Qwen4-35B", "Qwen4 35B")],
              "defaults": { "model": "local/Qwen4-35B", "effort": null } },
            { "id": "claude-code", "name": "Claude Code", "installed": true,
              "models": [model("opus", "Opus 5.6"), model("sonnet", "Sonnet 5.5"), model("haiku", "Haiku 5")],
              "defaults": { "model": "sonnet", "effort": "high" } },
            { "id": "codex", "name": "Codex", "installed": true,
              "models": [model("gpt-6-luna", "GPT-6 Luna"), model("gpt-6-codex-max", "GPT-6 Codex Max")],
              "defaults": { "model": null, "effort": null } },
            { "id": "pi", "name": "Pi", "installed": false, "models": [] },
        ])
    }

    fn written(said: &str) -> String {
        meant(said, &agents(), "claude-code").unwrap().written()
    }

    #[test]
    fn a_model_is_found_as_people_say_it() {
        assert_eq!(written("Claude 5.6 low effort"), "claude-code opus low");
        assert_eq!(written("cloud 5.6 low effort"), "claude-code opus low");
        assert_eq!(written("Cloud Code Cloud 5.6"), "claude-code opus high");
        assert_eq!(written("Opus"), "claude-code opus high");
        assert_eq!(written("Opus for my system agent"), "claude-code opus high");
        assert_eq!(written("codex luna max"), "codex gpt-6-luna max");
        assert_eq!(
            written("Codex Max high effort"),
            "codex gpt-6-codex-max high"
        );
        assert_eq!(written("sky arc qwen"), "skyarch local/Qwen4-35B auto");
        // What isn't said stays.
        assert_eq!(written("low"), "claude-code sonnet low");
        assert_eq!(written("claude code auto"), "claude-code sonnet auto");
        // And its own words are read again.
        for own in ["claude-code opus low", "codex its-own auto"] {
            assert_eq!(written(own), own);
        }
    }

    #[test]
    fn what_is_unclear_is_told_and_not_guessed() {
        let why =
            |said: &str, agents: &Value| meant(said, agents, "skyarch").unwrap_err().to_string();
        let mut two = agents();
        two[1]["models"][1]["name"] = json!("Sonnet 5.6");
        let said = why("cloud 5.6 low effort", &two);
        assert!(
            said.contains("Opus 5.6") && said.contains("Sonnet 5.6") && said.contains("Ask"),
            "{said}"
        );
        assert!(!said.contains("Haiku"), "{said}");
        let said = why("Claude 4.9", &agents());
        assert!(
            said.contains("no agent here") && said.contains("Opus 5.6"),
            "{said}"
        );
        let said = why("opus minimal effort", &agents());
        assert!(said.contains("low, medium, high, max"), "{said}");
    }

    #[test]
    fn a_change_is_the_persons_only_if_they_named_it() {
        let all = all(&agents());
        let used = |text: &str| Used::read(text).unwrap();
        let named = |said: &str, to: &str| {
            let before = used("claude-code sonnet high");
            names(&words(said), &used(to), Some(&before), &all)
        };
        assert!(named(
            "set cloud 5.6 low effort as my main model",
            "claude-code opus low"
        ));
        assert!(named("use luna", "codex gpt-6-luna auto"));
        assert!(!named(
            "which model is the cheapest",
            "codex gpt-6-luna auto"
        ));
        assert!(named("think less, low effort", "claude-code sonnet low"));
        assert!(!named("summarise this page", "claude-code sonnet low"));
    }
}
