//! What a developer agent is told that draws icons, and where it works. The person starts it for that from the card, or
//! the system agent hands their wish over: in both cases it is told this, and no other agent is.

use std::path::PathBuf;

use crate::Drafts;

/// Its guide, which is put where developer agents look for theirs.
pub const NAME: &str = "draw-app-icons";
pub const GUIDE: &str = include_str!("../../../config/coding/draw-app-icons/SKILL.md");
/// In the environment of such an agent, and so of its commands: without it `skyarch icons` does nothing. It is a bound for
/// agents that were started for something else, not a wall between programs of the same person.
pub const GIVEN: &str = "SKYARCH_ICONS";

/// Where it works: beside the drafts, which an agent that may write in its folder alone has to reach.
pub fn folder() -> Option<PathBuf> {
    Some(Drafts::here()?.folder().to_owned())
}

/// The first words. The person's own come after them.
pub fn words() -> String {
    format!(
        "Use the skill {NAME} (.agents/skills/{NAME}/SKILL.md): it says how this is done, step by step. This person \
         wishes to have icons drawn for the apps on skyarch, their desktop."
    )
}
