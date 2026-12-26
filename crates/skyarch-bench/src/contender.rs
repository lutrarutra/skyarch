//! Who a run measures: skyarch's own agent with a model, or a harness the user installed, as named
//! on the command line and in the results.
//!
//! - `server/model`: skyarch's own agent (`openai/gpt-6-luna`);
//! - `claude-code:haiku`, `codex:gpt-6-luna`: a harness with one of its models; without the colon
//!   and what follows, with its default model;
//! - any of them with `@low`: at that effort, otherwise at the model's own default (for skyarch's
//!   own agent, at the one set in the VM).

use skyarch_models::agents::AGENTS;

/// The harnesses, by the IDs `ai.skyarch.Agents1` has for them: every one that skyarch knows.
pub fn harnesses() -> impl Iterator<Item = &'static str> {
    AGENTS.iter().filter(|a| a.is_harness()).map(|a| a.id)
}

/// The efforts (skyarch-model's `Effort`). Another word after `@` is part of the model's name.
const EFFORTS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contender {
    /// As it was given.
    pub name: String,
    /// The harness's ID; None: skyarch's own agent.
    pub harness: Option<&'static str>,
    /// None: the harness's default. skyarch's own always has one.
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl Contender {
    pub fn parse(name: &str) -> Result<Contender, String> {
        let (rest, effort) = match name.rsplit_once('@') {
            Some((rest, effort)) if EFFORTS.contains(&effort) => (rest, Some(effort.to_owned())),
            _ => (name, None),
        };
        let (agent, model) = match rest.split_once(':') {
            Some((agent, model)) => (agent, Some(model)),
            None => (rest, None),
        };
        let harness = harnesses().find(|id| *id == agent);
        let model = match harness {
            Some(_) => model,
            // A colon may be part of a server's model name.
            None => Some(rest),
        };
        if model.is_some_and(|m| m.trim().is_empty()) {
            return Err(format!("{name:?} names no model"));
        }
        Ok(Contender {
            name: name.to_owned(),
            harness,
            model: model.map(str::to_owned),
            effort,
        })
    }

    /// The agent's ID on the bus.
    pub fn agent(&self) -> &'static str {
        self.harness.unwrap_or("skyarch")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_says_who_answers_with_which_model_and_effort() {
        let parts = |name: &str| {
            let c = Contender::parse(name).unwrap();
            (c.harness, c.model, c.effort)
        };
        let some = |s: &str| Some(s.to_owned());
        assert_eq!(
            parts("openai/gpt-6-luna"),
            (None, some("openai/gpt-6-luna"), None)
        );
        assert_eq!(
            parts("openai/gpt-6-luna@low"),
            (None, some("openai/gpt-6-luna"), some("low"))
        );
        // Neither a colon nor an at sign in a server's model is ours.
        assert_eq!(
            parts("openrouter/a:free"),
            (None, some("openrouter/a:free"), None)
        );
        assert_eq!(parts("cf/@cf/x"), (None, some("cf/@cf/x"), None));
        assert_eq!(
            parts("claude-code:haiku"),
            (Some("claude-code"), some("haiku"), None)
        );
        assert_eq!(
            parts("codex:local/a@high"),
            (Some("codex"), some("local/a"), some("high"))
        );
        assert_eq!(parts("codex@max"), (Some("codex"), None, some("max")));
        assert!(Contender::parse("codex:").is_err());
        assert!(Contender::parse("").is_err());
    }
}
