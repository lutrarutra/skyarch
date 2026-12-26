//! The skills as people see them in a list: in the settings, and under the field where they ask.

use std::path::PathBuf;

use crate::edit::{self, Changed};
use crate::links;
use crate::{Origin, SKILL_FILE, SkillKind, State, Status, find};

/// The skills that skyarch comes with, among those of the packages.
const SHIPPED: [&str; 1] = ["morning-routine"];

/// A skill in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub id: String,
    /// What people call it; its ID for one that can't be read.
    pub name: String,
    pub description: String,
    pub triggers: Vec<String>,
    /// Who uses it.
    pub kind: SkillKind,
    pub origin: Origin,
    pub dir: PathBuf,
    pub status: Status,
    /// What each of its tools may do, in words.
    pub tools: Vec<String>,
    /// The programs in a developer skill's folder, which the developer agent runs by itself.
    pub programs: Vec<PathBuf>,
    /// When it runs by itself, in systemd's words.
    pub schedule: Option<String>,
    /// It is on, but isn't where Codex, Pi and OpenCode look: why, as a sentence.
    pub unlinked: Option<String>,
    /// It is the person's version of a package's, which this is how it stands to.
    pub changed: Option<Changed>,
    /// Why it can't be used.
    pub problem: Option<String>,
}

impl Listed {
    pub fn is_on(&self) -> bool {
        self.status == Status::On
    }

    /// Who made it, in words.
    pub fn from(&self) -> &'static str {
        match self.origin {
            Origin::User => "Yours",
            Origin::System if SHIPPED.contains(&self.id.as_str()) => "From skyarch",
            Origin::System => "From a package",
        }
    }

    pub fn file(&self) -> PathBuf {
        self.dir.join(SKILL_FILE)
    }
}

/// Every skill there is, by its name, as it is on the disk now.
pub fn list() -> Vec<Listed> {
    let state = State::load();
    let found = find();
    let packages = edit::of_packages();
    let read = found.skills.iter().map(|skill| {
        // Only what was turned on once is read whole: the others are off whatever is in them.
        let known = state.skills.contains_key(&skill.id);
        let hash = known.then(|| skill.hash().ok()).flatten();
        let status = hash.map_or(Status::Off, |hash| state.status(skill, &hash));
        Listed {
            id: skill.id.clone(),
            name: skill.header.name.clone(),
            description: skill.header.description.clone(),
            triggers: skill.header.triggers.clone(),
            kind: skill.kind,
            origin: skill.origin,
            dir: skill.dir.clone(),
            status,
            tools: skill.header.tools.iter().map(|t| t.about()).collect(),
            programs: skill.programs(),
            schedule: skill.header.schedule.clone(),
            problem: skill.problems().into_iter().next(),
            unlinked: (skill.kind == SkillKind::Developer && status == Status::On)
                .then(|| links::missing(skill))
                .flatten(),
            changed: edit::changed(skill, &packages),
        }
    });
    let broken = found.broken.iter().map(|broken| Listed {
        id: broken.id.clone(),
        name: broken.id.clone(),
        description: String::new(),
        triggers: Vec::new(),
        kind: broken.root.kind,
        origin: broken.root.origin,
        dir: broken.root.path.join(&broken.id),
        status: Status::Off,
        tools: Vec::new(),
        programs: Vec::new(),
        schedule: None,
        problem: Some(broken.why.to_string()),
        unlinked: None,
        changed: None,
    });
    let mut all: Vec<Listed> = read.chain(broken).collect();
    all.sort_by_cached_key(|skill| (skill.name.to_lowercase(), skill.id.clone()));
    all
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::{Root, Skill, find_in};

    #[test]
    fn those_of_skyarch_are_known() {
        let config = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../config"));
        let roots = SkillKind::ALL.map(|kind| Root {
            kind,
            origin: Origin::System,
            path: config.join(kind.folder()),
        });
        let found = find_in(&roots);
        assert!(found.broken.is_empty());
        let ids: Vec<&str> = found.skills.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, SHIPPED);
        // The person alone decides what the agents that program for them are told.
        let developers = |s: &Skill| s.kind == SkillKind::Developer;
        assert!(!found.skills.iter().any(developers));
    }
}
