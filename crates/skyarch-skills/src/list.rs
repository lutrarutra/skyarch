//! The skills as people see them in a list: in the settings, and under the field where they ask.

use std::path::PathBuf;

use crate::{Origin, SKILL_FILE, State, Status, find};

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
    pub origin: Origin,
    pub dir: PathBuf,
    pub status: Status,
    /// What each of its tools may do, in words.
    pub tools: Vec<String>,
    /// When it runs by itself, in systemd's words.
    pub schedule: Option<String>,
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
            origin: skill.origin,
            dir: skill.dir.clone(),
            status,
            tools: skill.header.tools.iter().map(|t| t.about()).collect(),
            schedule: skill.header.schedule.clone(),
            problem: skill.problems().into_iter().next(),
        }
    });
    let broken = found.broken.iter().map(|(id, origin, why)| Listed {
        id: id.clone(),
        name: id.clone(),
        description: String::new(),
        triggers: Vec::new(),
        origin: *origin,
        dir: crate::roots()
            .into_iter()
            .find(|(of, _)| of == origin)
            .map(|(_, root)| root.join(id))
            .unwrap_or_default(),
        status: Status::Off,
        tools: Vec::new(),
        schedule: None,
        problem: Some(why.to_string()),
    });
    let mut all: Vec<Listed> = read.chain(broken).collect();
    all.sort_by_cached_key(|skill| (skill.name.to_lowercase(), skill.id.clone()));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn those_of_skyarch_are_known() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../config/skills");
        let folders = std::fs::read_dir(folder).unwrap();
        let mut ids: Vec<String> = folders
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        ids.sort();
        assert_eq!(ids, SHIPPED);
    }
}
