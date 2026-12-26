//! What a request used, for keeping track of what cloud models cost.
//!
//! A client with a [`Meter`] tells it each billed use as soon as the provider's answer is read,
//! before anything is made of the reply: one that turns out cut off, declined or unusable was
//! billed all the same. A request that was sent but whose answer never came whole may be billed too,
//! and nobody says for how much: the meter is told an empty use of the model. One that didn't get
//! through, or was refused with an error, isn't billed.

use std::fmt;
use std::sync::Arc;

use serde_json::Value;

/// How a request was run, where that changes its price.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Rate {
    /// The provider's standard prices.
    #[default]
    Standard,
    /// Kept to the United States, which Anthropic charges more for.
    UsOnly,
    /// Another speed or tier (priority, fast, flex, batch).
    Other,
}

/// What one request to one model used.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Use {
    /// The model that ran it, as the provider names it.
    pub model: String,
    /// Prompt tokens neither read from the cache nor written to it.
    pub input: u64,
    /// Prompt tokens read from the cache.
    pub cache_read: u64,
    /// Prompt tokens written to the cache for its usual, short lifetime.
    pub cache_write: u64,
    /// Prompt tokens written to the cache for the longer lifetime.
    pub cache_write_long: u64,
    /// Tokens of the reply, reasoning included.
    pub output: u64,
    /// The reasoning among `output`.
    pub reasoning: u64,
    pub rate: Rate,
    /// What it cost in US dollars, when the provider says.
    pub cost: Option<f64>,
}

impl Use {
    /// Every token of the prompt, cached or not: what long-context prices go by.
    pub fn prompt(&self) -> u64 {
        self.input + self.cache_read + self.cache_write + self.cache_write_long
    }

    /// Whether anything was used.
    pub fn is_empty(&self) -> bool {
        self.prompt() + self.output == 0 && self.cost.is_none()
    }
}

/// Is told each use.
#[derive(Clone)]
pub struct Meter(Arc<dyn Fn(Use) + Send + Sync>);

impl Meter {
    pub fn new(tell: impl Fn(Use) + Send + Sync + 'static) -> Meter {
        Meter(Arc::new(tell))
    }

    pub(crate) fn tell(&self, used: Use) {
        if !used.is_empty() {
            (self.0)(used);
        }
    }

    /// A request to `model` was sent, and what it used will never be known.
    pub(crate) fn tell_unknown(&self, model: &str) {
        (self.0)(Use {
            model: model.to_owned(),
            ..Use::default()
        });
    }
}

impl fmt::Debug for Meter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Meter")
    }
}

/// The use in an OpenAI-compatible chat answer; `asked` is the model asked for. None: the answer
/// doesn't say.
///
/// `prompt_tokens` counts the cached ones too. `cost` is OpenRouter's, in credits of one US
/// dollar; with a provider key of the user's own (`is_byok`) it is only OpenRouter's fee, and the
/// provider's charge comes beside it.
pub(crate) fn of_chat(answer: &Value, asked: &str) -> Option<Use> {
    let usage = answer.get("usage").filter(|u| u.is_object())?;
    let count = |v: &Value| v.as_u64().unwrap_or(0);
    let prompt = &usage["prompt_tokens_details"];
    let cache_read = count(&prompt["cached_tokens"]);
    let written = count(&prompt["cache_write_tokens"]);
    let cache_write_long =
        count(&prompt["cache_write_tokens_details"]["ttl_12h_tokens"]).min(written);
    let upstream = (usage["is_byok"] == true)
        .then(|| usage["cost_details"]["upstream_inference_cost"].as_f64())
        .flatten()
        .unwrap_or(0.0);
    Some(Use {
        model: answer["model"]
            .as_str()
            .filter(|m| !m.is_empty())
            .unwrap_or(asked)
            .to_owned(),
        input: count(&usage["prompt_tokens"]).saturating_sub(cache_read + written),
        cache_read,
        cache_write: written - cache_write_long,
        cache_write_long,
        output: count(&usage["completion_tokens"]),
        reasoning: count(&usage["completion_tokens_details"]["reasoning_tokens"]),
        rate: match answer["service_tier"].as_str() {
            None | Some("default" | "standard" | "auto") => Rate::Standard,
            Some(_) => Rate::Other,
        },
        cost: usage["cost"].as_f64().map(|cost| cost + upstream),
    })
}

/// The categories of refusal Anthropic bills even before any output.
const BILLED_REFUSALS: [&str; 3] = ["bio", "frontier_llm", "reasoning_extraction"];

/// The billed uses in an answer of Anthropic's Messages API: one for each model that ran, since a
/// request one model declined may have been answered by another
/// (platform.claude.com, "Refusals and fallback pricing").
pub fn of_message(message: &Value) -> Vec<Use> {
    let usage = &message["usage"];
    let rate = match (
        usage["service_tier"].as_str(),
        usage["speed"].as_str(),
        usage["inference_geo"].as_str(),
    ) {
        (Some(tier), _, _) if tier != "standard" => Rate::Other,
        (_, Some(speed), _) if speed != "standard" => Rate::Other,
        (_, _, Some("us")) => Rate::UsOnly,
        _ => Rate::Standard,
    };
    let answered = message["model"].as_str().unwrap_or_default();
    let read = |counts: &Value| {
        let count = |v: &Value| v.as_u64().unwrap_or(0);
        let written = count(&counts["cache_creation_input_tokens"]);
        let long = count(&counts["cache_creation"]["ephemeral_1h_input_tokens"]).min(written);
        Use {
            model: counts["model"].as_str().unwrap_or(answered).to_owned(),
            input: count(&counts["input_tokens"]),
            cache_read: count(&counts["cache_read_input_tokens"]),
            cache_write: written - long,
            cache_write_long: long,
            output: count(&counts["output_tokens"]),
            reasoning: count(&counts["output_tokens_details"]["thinking_tokens"]),
            rate,
            cost: None,
        }
    };
    let billed = |used: &Use, declined: Option<Option<&str>>| match declined {
        Some(category) => used.output > 0 || category.is_some_and(|c| BILLED_REFUSALS.contains(&c)),
        None => true,
    };
    let refused =
        (message["stop_reason"] == "refusal").then(|| message["stop_details"]["category"].as_str());

    let iterations = usage["iterations"].as_array().filter(|i| !i.is_empty());
    let Some(iterations) = iterations else {
        let used = read(usage);
        return Some(used)
            .filter(|used| billed(used, refused))
            .into_iter()
            .collect();
    };
    // Each attempt but the last was declined; why is on the `fallback` block that follows it.
    let mut categories = message["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "fallback")
        .map(|block| block["trigger"]["category"].as_str());
    let attempts: Vec<usize> = iterations
        .iter()
        .enumerate()
        .filter(|(_, i)| i["type"] == "message" || i["type"] == "fallback_message")
        .map(|(at, _)| at)
        .collect();
    let fell_back = iterations.iter().any(|i| i["type"] == "fallback_message");
    iterations
        .iter()
        .enumerate()
        .filter_map(|(at, iteration)| {
            let used = read(iteration);
            let declined = if attempts.last() == Some(&at) {
                refused
            } else if fell_back && attempts.contains(&at) {
                Some(categories.next().flatten())
            } else {
                None
            };
            billed(&used, declined).then_some(used)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chat_usage_tells_the_cached_tokens_apart() {
        // OpenAI's own numbers, from its prompt caching guide.
        let openai = json!({ "model": "gpt-6.2-sol", "service_tier": "default", "usage": {
            "prompt_tokens": 12000, "completion_tokens": 300,
            "prompt_tokens_details": { "cached_tokens": 4000, "cache_write_tokens": 7000,
                "cache_write_tokens_details": { "ttl_30m_tokens": 3000, "ttl_12h_tokens": 4000 } },
            "completion_tokens_details": { "reasoning_tokens": 200 },
        } });
        let used = of_chat(&openai, "gpt").unwrap();
        assert_eq!(
            (
                used.input,
                used.cache_read,
                used.cache_write,
                used.cache_write_long
            ),
            (1000, 4000, 3000, 4000)
        );
        assert_eq!((used.output, used.reasoning), (300, 200));
        assert_eq!((used.prompt(), used.cost), (12000, None));
        assert_eq!(
            (used.model.as_str(), used.rate),
            ("gpt-6.2-sol", Rate::Standard)
        );

        let fast = json!({ "service_tier": "priority", "usage": { "prompt_tokens": 5 } });
        let used = of_chat(&fast, "asked").unwrap();
        assert_eq!((used.model.as_str(), used.rate), ("asked", Rate::Other));
        assert!(of_chat(&json!({ "choices": [] }), "m").is_none());
    }

    #[test]
    fn openrouter_says_what_it_cost() {
        let answer = |byok: bool| {
            json!({ "model": "qwen/qwen3-vl-235b", "usage": {
                "prompt_tokens": 194, "completion_tokens": 2, "cost": 0.95, "is_byok": byok,
                "cost_details": { "upstream_inference_cost": 19 },
            } })
        };
        assert_eq!(of_chat(&answer(false), "m").unwrap().cost, Some(0.95));
        assert_eq!(of_chat(&answer(true), "m").unwrap().cost, Some(19.95));
    }

    #[test]
    fn claude_usage_has_a_use_for_each_model_that_was_billed() {
        let plain = json!({ "model": "claude-opus-5-5", "stop_reason": "max_tokens", "usage": {
            "input_tokens": 100, "output_tokens": 50, "cache_read_input_tokens": 1000,
            "cache_creation_input_tokens": 300,
            "cache_creation": { "ephemeral_5m_input_tokens": 100, "ephemeral_1h_input_tokens": 200 },
            "output_tokens_details": { "thinking_tokens": 40 },
            "service_tier": "standard", "inference_geo": "us", "iterations": null,
        } });
        let uses = of_message(&plain);
        assert_eq!(uses.len(), 1);
        assert_eq!(uses[0].prompt(), 1400);
        assert_eq!((uses[0].cache_write, uses[0].cache_write_long), (100, 200));
        assert_eq!((uses[0].reasoning, uses[0].rate), (40, Rate::UsOnly));

        let fallback = |category: &str, wrote: u64| {
            json!({ "model": "claude-opus-4-8", "stop_reason": "end_turn",
                "content": [{ "type": "fallback", "trigger": { "category": category } },
                            { "type": "text", "text": "{}" }],
                "usage": { "input_tokens": 412, "output_tokens": 264, "iterations": [
                    { "type": "message", "model": "claude-fable-5", "input_tokens": 535, "output_tokens": wrote },
                    { "type": "fallback_message", "model": "claude-opus-4-8", "input_tokens": 412, "output_tokens": 264 },
                ] } })
        };
        let models = |message: &Value| -> Vec<String> {
            of_message(message).into_iter().map(|u| u.model).collect()
        };
        assert_eq!(models(&fallback("cyber", 0)), ["claude-opus-4-8"]);
        assert_eq!(
            models(&fallback("cyber", 9)),
            ["claude-fable-5", "claude-opus-4-8"]
        );
        assert_eq!(
            models(&fallback("bio", 0)),
            ["claude-fable-5", "claude-opus-4-8"]
        );
    }

    #[test]
    fn a_refusal_is_a_use_only_when_it_is_billed() {
        let refusal = |category: Value, output: u64| {
            json!({ "model": "claude-opus-5-5", "stop_reason": "refusal",
                "stop_details": { "category": category },
                "usage": { "input_tokens": 412, "output_tokens": output } })
        };
        assert!(of_message(&refusal(json!("cyber"), 0)).is_empty());
        assert!(of_message(&refusal(Value::Null, 0)).is_empty());
        assert_eq!(of_message(&refusal(json!("bio"), 0)).len(), 1);
        assert_eq!(of_message(&refusal(json!("cyber"), 3)).len(), 1);
    }
}
