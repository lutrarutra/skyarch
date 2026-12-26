//! A wish of the person's about skyarch itself, for a developer agent: where it works, and its first words.

use std::path::PathBuf;

use crate::source::Source;
use crate::{Official, Places};

/// How a change to skyarch is begun now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wish {
    /// Where the source is or will be.
    pub folder: PathBuf,
    /// It has to be fetched.
    pub fetch: bool,
    /// The skill for it, among the source's.
    pub skill: &'static str,
}

const CUSTOMIZE: &str = "customize-skyarch";
const UPDATE: &str = "update-skyarch";

impl Wish {
    pub fn of(places: &Places, official: &Official) -> Wish {
        let source = Source::open(places).ok();
        // The source is of the version before, with changes of the person's or without.
        let old = source
            .as_ref()
            .is_some_and(|s| s.base().is_ok_and(|base| base != official.commit));
        Wish {
            folder: places.source(),
            fetch: source.is_none(),
            skill: match old || places.left_behind().is_some() {
                true => UPDATE,
                false => CUSTOMIZE,
            },
        }
    }

    /// The first words for the developer agent: the skill that says how it is done, and why.
    pub fn words(&self) -> String {
        let skill = self.skill;
        let then = match skill {
            UPDATE => {
                "skyarch was updated, so first bring what this person has made their own to the installed version. If \
                 they wish for more than that below, go on with the skill customize-skyarch."
            }
            _ => "This person wishes to have something different in the skyarch they use.",
        };
        format!(
            "Use the skill {skill} (.agents/skills/{skill}/SKILL.md): it says how this is done, step by step. {then}"
        )
    }
}
