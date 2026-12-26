//! Which efforts a hosted model takes: Anthropic's `effort`, OpenAI's `reasoning_effort`.
//!
//! From the providers' documentation as of 2026-12-21, model by model; a level is listed only
//! where it says the model takes it. A model that isn't here gets no choice of effort and is sent
//! none, so a new one works at its own default until it is added.
//!
//! - Anthropic: <https://platform.claude.com/docs/en/build-with-claude/effort>.
//! - OpenAI: each model's page under <https://developers.openai.com/api/docs/models>. `max` is
//!   left out: skyarch asks through Chat Completions, which can refuse it for models that take it
//!   through Responses (the API reference, `reasoning_effort`). So is `none`, which is no effort.

use skyarch_model::Effort::{self, High, Low, Max, Medium, Minimal, XHigh};

use crate::{Api, Server};

const ANTHROPIC: &[(&[&str], &[Effort])] = &[
    (
        &[
            "claude-fable-5-2",
            "claude-mythos-5-2",
            "claude-fable-5-1",
            "claude-mythos-5-1",
            "claude-fable-5",
            "claude-mythos-5",
            "claude-opus-5-6",
            "claude-opus-5-5",
            "claude-opus-5",
            "claude-sonnet-5-6",
            "claude-sonnet-5-5",
            "claude-sonnet-5",
            "claude-haiku-5-5",
            "claude-opus-4-8",
            "claude-opus-4-7",
        ],
        &[Low, Medium, High, XHigh, Max],
    ),
    (
        &[
            "claude-mythos-preview",
            "claude-opus-4-6",
            "claude-sonnet-4-6",
        ],
        &[Low, Medium, High, Max],
    ),
    (&["claude-opus-4-5"], &[Low, Medium, High]),
];

const OPENAI: &[(&[&str], &[Effort])] = &[
    (
        &[
            "gpt-6.3-astra",
            "gpt-6.1-sol",
            "gpt-6.1-terra",
            "gpt-6-astra",
            "gpt-6-sol",
            "gpt-6-luna",
            "gpt-5.6-sol",
            "gpt-5.6-terra",
            "gpt-5.6-luna",
            "gpt-5.5",
            "gpt-5.4",
            "gpt-5.4-mini",
            "gpt-5.4-nano",
            "gpt-5.2",
        ],
        &[Low, Medium, High, XHigh],
    ),
    // Their guide names only these two.
    (&["gpt-6.2-astra", "gpt-6.2-sol"], &[Low, Medium]),
    (&["gpt-5.1"], &[Low, Medium, High]),
    (&["gpt-5"], &[Minimal, Low, Medium, High]),
];

/// The efforts `model` takes on `server`, least first; empty when it takes none, or it isn't
/// known to. Local models and other servers take none.
pub fn efforts(server: &Server, model: &str) -> &'static [Effort] {
    let table = match server.api {
        Api::Anthropic => ANTHROPIC,
        Api::OpenAi if server.id == crate::OPENAI => OPENAI,
        Api::OpenAi | Api::Gemini => return &[],
    };
    let model = undated(model);
    table
        .iter()
        .find(|(models, _)| models.contains(&model))
        .map_or(&[], |(_, levels)| levels)
}

/// The same as the service tells them, where it does: of Anthropic's, whose list has them. The others' words for them
/// are kept, and not used yet.
pub fn efforts_told(server: &Server, model: &str, about: &skyarch_model::About) -> Vec<Effort> {
    match &about.efforts {
        Some(told) if server.api == Api::Anthropic => told
            .iter()
            .filter_map(|level| Effort::named(level))
            .collect(),
        _ => efforts(server, model).to_vec(),
    }
}

/// A model's name without the date of its snapshot: `claude-opus-4-5-20251101`,
/// `gpt-5.1-2025-11-13`.
fn undated(model: &str) -> &str {
    let is_date = |date: &str| {
        date.len() == 8 && date.starts_with("20") && date.bytes().all(|b| b.is_ascii_digit())
    };
    let bytes = model.as_bytes();
    if let Some((name, date)) = model.rsplit_once('-')
        && is_date(date)
    {
        return name;
    }
    // `-2025-11-13`.
    if let Some(at) = model.len().checked_sub(11)
        && bytes[at] == b'-'
        && is_date(&model[at + 1..].replace('-', ""))
    {
        return &model[..at];
    }
    model
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(id: &str) -> Server {
        crate::builtin_servers()
            .into_iter()
            .find(|s| s.id == id)
            .unwrap()
    }

    #[test]
    fn each_model_has_its_own_levels() {
        let anthropic = server("anthropic");
        assert_eq!(
            efforts(&anthropic, "claude-opus-5-6"),
            [Low, Medium, High, XHigh, Max]
        );
        assert_eq!(
            efforts(&anthropic, "claude-sonnet-4-6"),
            [Low, Medium, High, Max]
        );
        assert_eq!(
            efforts(&anthropic, "claude-opus-4-5-20251101"),
            [Low, Medium, High]
        );
        // It takes no effort: sending one is an error.
        assert!(efforts(&anthropic, "claude-haiku-4-5-20251001").is_empty());
        let openai = server("openai");
        assert_eq!(efforts(&openai, "gpt-6-luna"), [Low, Medium, High, XHigh]);
        assert_eq!(efforts(&openai, "gpt-5.1-2025-11-13"), [Low, Medium, High]);
        assert!(efforts(&openai, "gpt-4.1").is_empty());
        assert!(efforts(&openai, "gpt-5-mini").is_empty());
    }

    #[test]
    fn what_anthropic_tells_counts_more_than_the_table() {
        let told = |levels: &[&str]| skyarch_model::About {
            efforts: Some(levels.iter().map(|&level| level.to_owned()).collect()),
            ..skyarch_model::About::default()
        };
        let anthropic = server("anthropic");
        let new = efforts_told(&anthropic, "claude-of-tomorrow", &told(&["low", "max"]));
        assert_eq!(new, [Low, Max]);
        assert!(efforts_told(&anthropic, "claude-opus-5-6", &told(&[])).is_empty());
        let untold = skyarch_model::About::default();
        assert_eq!(
            efforts_told(&anthropic, "claude-opus-5-6", &untold).len(),
            5
        );
    }

    #[test]
    fn other_servers_and_local_models_take_none() {
        assert!(efforts(&server("local"), "gpt-6-luna").is_empty());
        assert!(efforts(&server("openrouter"), "openai/gpt-6-luna").is_empty());
        let lab = Server {
            id: "lab".into(),
            ..server("openai")
        };
        assert!(efforts(&lab, "gpt-6-luna").is_empty());
    }

    #[test]
    fn levels_go_from_least_and_no_model_is_twice_in_a_table() {
        for table in [ANTHROPIC, OPENAI] {
            let mut all: Vec<&str> = Vec::new();
            for (models, levels) in table {
                assert!(levels.is_sorted());
                all.extend(*models);
            }
            let count = all.len();
            all.sort_unstable();
            all.dedup();
            assert_eq!(all.len(), count);
        }
        assert!(OPENAI.iter().all(|(_, levels)| !levels.contains(&Max)));
    }

    #[test]
    fn only_a_date_is_taken_off_a_name() {
        assert_eq!(undated("claude-opus-4-5"), "claude-opus-4-5");
        assert_eq!(undated("claude-opus-4-5-20251101"), "claude-opus-4-5");
        assert_eq!(undated("gpt-5.1-2025-11-13"), "gpt-5.1");
        assert_eq!(undated("gpt-6.3-astra"), "gpt-6.3-astra");
        assert_eq!(undated("é-2025-11-13x"), "é-2025-11-13x");
        assert_eq!(undated(""), "");
    }
}
