//! Which skills are on, and what the user consented to: `$XDG_CONFIG_HOME/skyarch/skills.json`.
//!
//! Only the daemon writes it, after the user's physical consent. A skill counts as on only while
//! its hash is the one consented to: any change to its files turns it off until asked again.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::Skill;

/// The skills' state.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub skills: BTreeMap<String, Entry>,
    /// Those that were turned off again, as the user had consented to them: the same files need no new consent.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub off: BTreeMap<String, Entry>,
}

/// One skill's state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    /// The hash of the skill's files when the user turned it on.
    pub consented: String,
}

/// Whether a skill is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Off,
    On,
    /// Turned on, but its files changed since: off until consented again.
    Changed,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Off => "off",
            Status::On => "on",
            Status::Changed => "changed since turned on",
        }
    }
}

impl State {
    /// `$XDG_CONFIG_HOME/skyarch/skills.json`.
    pub fn path() -> Option<PathBuf> {
        crate::config_dir().map(|dir| dir.join("skills.json"))
    }

    /// The state; nothing is on when there is no file or it can't be read.
    pub fn load() -> State {
        State::path()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Writes the state, whole or not at all.
    pub fn save(&self) -> std::io::Result<()> {
        let path = State::path().ok_or_else(|| std::io::Error::other("no home directory"))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let partial = path.with_extension("json.partial");
        std::fs::write(&partial, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&partial, &path)
    }

    /// Whether `skill` is on, given its hash now.
    pub fn status(&self, skill: &Skill, hash: &str) -> Status {
        match self.skills.get(&skill.id) {
            None => Status::Off,
            Some(entry) if entry.consented == hash => Status::On,
            Some(_) => Status::Changed,
        }
    }

    /// Whether `skill` is on; reads its files for the hash.
    pub fn is_on(&self, skill: &Skill) -> bool {
        self.skills.contains_key(&skill.id)
            && skill
                .hash()
                .is_ok_and(|hash| self.status(skill, &hash) == Status::On)
    }

    /// Turns a skill on, as it is now (`hash`).
    pub fn turn_on(&mut self, id: &str, hash: String) {
        self.off.remove(id);
        self.skills
            .insert(id.to_string(), Entry { consented: hash });
    }

    /// Turns a skill off; whether it was on.
    pub fn turn_off(&mut self, id: &str) -> bool {
        let was = self.skills.remove(id);
        let on = was.is_some();
        if let Some(entry) = was {
            self.off.insert(id.to_string(), entry);
        }
        on
    }

    /// Whether the user has consented to `skill` as it is now (`hash`), on or off.
    pub fn knows(&self, id: &str, hash: &str) -> bool {
        let entry = self.skills.get(id).or_else(|| self.off.get(id));
        entry.is_some_and(|entry| entry.consented == hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Origin, SkillKind};
    use std::path::Path;

    #[test]
    fn a_skill_is_on_only_as_consented() {
        let skill = Skill::parse(
            "a",
            SkillKind::System,
            Origin::User,
            Path::new("/nowhere"),
            "---\nname: A\ndescription: d\n---\n",
        )
        .unwrap();
        let mut state = State::default();
        assert_eq!(state.status(&skill, "h1"), Status::Off);
        state.turn_on("a", "h1".into());
        assert_eq!(state.status(&skill, "h1"), Status::On);
        assert_eq!(state.status(&skill, "h2"), Status::Changed);
        let text = serde_json::to_string(&state).unwrap();
        assert_eq!(text, r#"{"skills":{"a":{"consented":"h1"}}}"#);
        assert!(state.turn_off("a"));
        assert!(!state.turn_off("a"));
        assert_eq!(state.status(&skill, "h1"), Status::Off);
    }
}
