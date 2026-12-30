//! The models whose way of giving positions was tested, so that nobody has to look for it: what holds until the person
//! chooses otherwise or has their own copy checked (`skyarch_models::positions`).
//!
//! Each was asked to click known places on 18 screens, in thousandths and in pixels, and most of them hundreds of
//! requests besides (docs/architecture.md has the numbers).

use crate::Coordinates;

/// A model that was tested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tested {
    /// How its names have it: in small letters, with `-` between the words.
    pub name: &'static str,
    /// What it gives positions in best.
    pub coordinates: Coordinates,
    /// The precision it was tested in.
    pub precision: &'static str,
}

const fn tested(name: &'static str, coordinates: Coordinates, precision: &'static str) -> Tested {
    Tested {
        name,
        coordinates,
        precision,
    }
}

/// All of them.
pub const TESTED: &[Tested] = {
    use Coordinates::{Pixels, Thousandths};
    &[
        tested("gemma-4-26b-a4b", Thousandths, "UD-Q4_K_M"),
        tested("gpt-6-luna", Pixels, "API"),
        tested("holo-3.1-9b", Thousandths, "Q4_K_M"),
        tested("holo4-35b-a3b", Thousandths, "Q4_K_M"),
        tested("inkling-2-mini", Pixels, "UD-Q4_K_M"),
        tested("muse-glimmer-1.5", Thousandths, "Q4_K"),
        tested("qwen3-vl-4b", Thousandths, "Q8_0"),
        tested("qwen3-vl-8b", Thousandths, "Q8_0"),
        tested("qwen3.5-4b", Thousandths, "Q4_K_M"),
        tested("qwen3.5-9b", Thousandths, "Q4_K_M"),
        // These two give what they are asked for. The first hits more in thousandths, the second as much in either.
        tested("qwen3.8-27b", Thousandths, "UD-Q4_K_M"),
        tested("qwen4-35b-a3b", Thousandths, "UD-Q4_K_M"),
    ]
};

/// What is known of `model`, by its name on a server or its file's: `Qwen4-35B-A3B-Q4_K_M` and `qwen/qwen4-35b-a3b` are
/// the same model, and one made from it that keeps its name most likely gives positions as it does.
pub fn of(model: &str) -> Option<&'static Tested> {
    let name: String = model
        .chars()
        .map(|c| match c {
            '_' | ' ' => '-',
            c => c.to_ascii_lowercase(),
        })
        .collect();
    TESTED.iter().find(|one| {
        name.match_indices(one.name).any(|(at, found)| {
            let before = name[..at].chars().next_back();
            let after = name[at + found.len()..].chars().next();
            // Not `qwen3.5-4bit`, nor the 1.5 of a 1.55.
            let part = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
            !part(before) && !part(after)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tested_model_is_known_by_the_names_it_goes_by() {
        let name = |model: &str| of(model).map(|one| one.name);
        for model in [
            "Qwen4-35B-A3B-Q4_K_M",
            "qwen/qwen4-35b-a3b",
            "Qwen4_35B_A3B",
            "Someones-Qwen4-35B-A3B-Tune",
        ] {
            assert_eq!(name(model), Some("qwen4-35b-a3b"), "{model}");
        }
        assert_eq!(name("Muse-Glimmer-1.5-30B-Q8_0"), Some("muse-glimmer-1.5"));
        for model in ["Qwen4-235B", "qwen3.5-4bit", "muse-glimmer-1.55", "", "ä"] {
            assert_eq!(name(model), None, "{model}");
        }
    }

    #[test]
    fn each_is_found_by_its_own_name_and_tested_once() {
        for one in TESTED {
            assert_eq!(of(one.name), Some(one));
            assert_eq!(TESTED.iter().filter(|t| t.name == one.name).count(), 1);
            assert!(!one.precision.is_empty());
        }
    }
}
