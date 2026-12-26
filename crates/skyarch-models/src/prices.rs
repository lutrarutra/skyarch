//! What a request to a cloud model costs, for the providers that report tokens but no amount.
//!
//! The prices are data (`prices.json`), copied from each provider's own pricing page, which it
//! names with the date it was read. What is computed from them is an estimate: a discount agreed
//! with the provider, or a price changed since, isn't in it. A model that isn't in the table has
//! no known price, which is not the same as costing nothing.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;
use skyarch_model::{Rate, Use};

/// US dollars per million tokens. A cache rate the provider gives none for is the input rate.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rates {
    input: f64,
    cache_read: Option<f64>,
    cache_write: Option<f64>,
    cache_write_long: Option<f64>,
    output: f64,
    /// The rates of requests with a long prompt, where they differ.
    long: Option<Box<Rates>>,
    /// In `long`: the most tokens a prompt may have at the usual rates.
    over: Option<u64>,
}

/// One provider's prices.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Provider {
    /// The page they come from, and the day it was read.
    source: String,
    checked: String,
    /// What requests kept to the United States cost, times the usual.
    us_only: Option<f64>,
    models: BTreeMap<String, Rates>,
}

#[derive(Debug, Deserialize)]
struct Table {
    providers: BTreeMap<String, Provider>,
}

static TABLE: LazyLock<Table> = LazyLock::new(|| {
    serde_json::from_str(include_str!("prices.json")).expect("prices.json is checked by a test")
});

/// Where a provider's prices come from and the day they were read; None: there are none.
pub fn source(provider: &str) -> Option<(&'static str, &'static str)> {
    let provider = TABLE.providers.get(provider)?;
    Some((&provider.source, &provider.checked))
}

/// What `used` cost at `provider` in US dollars, by its list prices. None: the price isn't known.
pub fn estimate(provider: &str, used: &Use) -> Option<f64> {
    let provider = TABLE.providers.get(provider)?;
    let rates = provider.models.get(undated(&used.model))?;
    let rates = match &rates.long {
        Some(long) if used.prompt() > long.over.unwrap_or(u64::MAX) => long,
        _ => rates,
    };
    let times = match used.rate {
        Rate::Standard => 1.0,
        Rate::UsOnly => provider.us_only?,
        Rate::Other => return None,
    };
    let cost = |tokens: u64, rate: Option<f64>| tokens as f64 * rate.unwrap_or(rates.input) / 1e6;
    Some(
        times
            * (cost(used.input, None)
                + cost(used.cache_read, rates.cache_read)
                + cost(used.cache_write, rates.cache_write)
                + cost(used.cache_write_long, rates.cache_write_long)
                + cost(used.output, Some(rates.output))),
    )
}

/// A model's name without the date of its snapshot: `claude-haiku-4-5-20251001` and
/// `gpt-5.4-2026-03-05` are `claude-haiku-4-5` and `gpt-5.4`.
fn undated(model: &str) -> &str {
    let digits = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
    let mut parts = model.rsplitn(4, '-');
    let (last, month, year) = (parts.next(), parts.next(), parts.next());
    let cut = match (year, month, last) {
        (_, Some(_), Some(day)) if digits(day, 8) => 9,
        (Some(year), Some(month), Some(day))
            if digits(year, 4) && digits(month, 2) && digits(day, 2) =>
        {
            11
        }
        _ => 0,
    };
    &model[..model.len() - cut]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn used(model: &str, input: u64, cache_read: u64, output: u64) -> Use {
        Use {
            model: model.into(),
            input,
            cache_read,
            output,
            ..Use::default()
        }
    }

    fn close(cost: Option<f64>, wanted: f64) {
        let cost = cost.expect("the price is known");
        assert!((cost - wanted).abs() < 1e-9, "{cost} isn't {wanted}");
    }

    #[test]
    fn the_table_names_its_sources() {
        for (name, provider) in &TABLE.providers {
            assert!(provider.source.starts_with("https://"), "{name}");
            assert_eq!(provider.checked.len(), 10, "{name}");
            for (model, rates) in &provider.models {
                assert_eq!(undated(model), model);
                assert!(rates.input > 0.0 && rates.output >= rates.input, "{model}");
                assert!(rates.cache_read.unwrap_or(0.0) < rates.input, "{model}");
                if let Some(long) = &rates.long {
                    assert!(long.over.is_some() && long.input > rates.input, "{model}");
                }
            }
        }
        assert!(source("anthropic").is_some() && source("local").is_none());
    }

    #[test]
    fn each_kind_of_token_has_its_rate() {
        // Opus 5.5: 4 in, 0.20 read, 5 and 8 written, 20 out.
        let opus = Use {
            cache_write: 1_000_000,
            cache_write_long: 1_000_000,
            ..used("claude-opus-5-5", 1_000_000, 1_000_000, 1_000_000)
        };
        close(estimate("anthropic", &opus), 4.0 + 0.2 + 5.0 + 8.0 + 20.0);
        let us = Use {
            rate: Rate::UsOnly,
            ..used("claude-opus-5-5", 1_000_000, 0, 0)
        };
        close(estimate("anthropic", &us), 4.4);
        // No cached rate: the input rate.
        close(
            estimate("openai", &used("gpt-5.2-pro", 0, 1_000_000, 0)),
            21.0,
        );
    }

    #[test]
    fn a_long_prompt_has_its_own_rates() {
        // The whole prompt counts, cached or not, and the whole request pays.
        close(
            estimate("anthropic", &used("claude-haiku-5-5", 50_000, 50_000, 0)),
            0.05 * 0.1 + 0.05 * 0.01,
        );
        close(
            estimate(
                "anthropic",
                &used("claude-haiku-5-5", 50_001, 50_000, 1_000_000),
            ),
            0.050_001 * 0.5 + 0.05 * 0.05 + 2.5,
        );
        close(
            estimate("openai", &used("gpt-6.2-sol", 300_000, 0, 100_000)),
            0.3 * 4.0 + 0.1 * 15.0,
        );
    }

    #[test]
    fn a_dated_name_is_its_model() {
        assert_eq!(undated("claude-haiku-4-5-20251001"), "claude-haiku-4-5");
        assert_eq!(undated("gpt-5.4-2026-03-05"), "gpt-5.4");
        assert_eq!(undated("claude-opus-5-5"), "claude-opus-5-5");
        assert_eq!(undated("gpt"), "gpt");
        assert!(estimate("anthropic", &used("claude-haiku-4-5-20251001", 1, 0, 0)).is_some());
    }

    #[test]
    fn a_price_that_isnt_known_is_none() {
        assert_eq!(estimate("openai", &used("gpt-99", 1000, 0, 10)), None);
        assert_eq!(estimate("my-server", &used("gpt-5.4", 1000, 0, 10)), None);
        let fast = Use {
            rate: Rate::Other,
            ..used("gpt-5.4", 1000, 0, 10)
        };
        assert_eq!(estimate("openai", &fast), None);
    }
}
