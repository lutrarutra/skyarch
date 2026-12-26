//! Changing a skill by hand, also one of a package: its copy is the person's from then on, and counts in its place
//! ([`crate::find_in`]). An update of the package never touches that copy; what the original was as it was copied is kept in
//! `$XDG_CONFIG_HOME/skyarch/originals.json`, so that a later change of it can be told and shown.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{
    Error, MAX_SIZE, Origin, Root, SKILL_FILE, Skill, SkillKind, add, config_dir, find, find_in,
    links, roots,
};

/// What a package's skill was when the person made it theirs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Copied {
    hash: String,
    /// Its `SKILL.md`.
    text: String,
}

type Originals = BTreeMap<String, Copied>;

fn originals_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("originals.json"))
}

fn originals() -> Originals {
    let read = originals_path().and_then(|path| fs::read(path).ok());
    read.and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn keep(originals: &Originals) -> io::Result<()> {
    let path = originals_path().ok_or_else(|| io::Error::other("there is no home folder"))?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let partial = path.with_extension("json.partial");
    fs::write(&partial, serde_json::to_vec_pretty(originals)?)?;
    fs::rename(partial, path)
}

/// How one of the person's stands to the package's that it counts in the place of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    /// The package's text as it is now.
    pub original: String,
    /// The package's skill has changed since the person made theirs.
    pub behind: bool,
    /// What is new in its text since then, and what is gone from it, line by line.
    pub new: Vec<String>,
    pub gone: Vec<String>,
}

/// The skills of packages, also those that one of the person's counts in the place of.
pub(crate) fn of_packages() -> Vec<Skill> {
    let roots: Vec<Root> = roots()
        .into_iter()
        .filter(|root| root.origin == Origin::System)
        .collect();
    find_in(&roots).skills
}

/// How `skill` stands to the one of `packages` with its ID; None where there is none, or no difference.
pub(crate) fn changed(skill: &Skill, packages: &[Skill]) -> Option<Changed> {
    changed_from(skill, packages, &originals())
}

fn changed_from(skill: &Skill, packages: &[Skill], originals: &Originals) -> Option<Changed> {
    let original = packages.iter().find(|one| one.id == skill.id)?;
    if skill.origin != Origin::User || skill.hash().ok()? == original.hash().ok()? {
        return None;
    }
    let text = fs::read_to_string(original.dir.join(SKILL_FILE)).ok()?;
    let copied = originals.get(&skill.id);
    let (new, gone) = copied.map_or_else(Default::default, |was| between(&was.text, &text));
    Some(Changed {
        original: text,
        behind: copied.is_some_and(|was| original.hash().is_ok_and(|now| now != was.hash)),
        new,
        gone,
    })
}

/// The lines that are new in `now`, and those of `was` that are gone from it.
pub fn between(was: &str, now: &str) -> (Vec<String>, Vec<String>) {
    let lines = |text: &str| -> Vec<String> {
        let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
        lines.map(str::to_owned).collect()
    };
    let (was, now) = (lines(was), lines(now));
    let without = |all: &[String], others: &[String]| {
        let left = all.iter().filter(|line| !others.contains(line));
        left.cloned().collect()
    };
    (without(&now, &was), without(&was, &now))
}

/// Has the skill `id`, of the kind `kind`, be one of the person's, so that it can be changed: one of a package is copied to
/// theirs first.
pub fn made_theirs(kind: SkillKind, id: &str) -> Result<(), Error> {
    let found = find();
    let skill = found.get(id).filter(|skill| skill.kind == kind);
    let skill = skill.ok_or_else(|| Error(format!("there is no {kind} skill {id}")))?;
    if skill.origin == Origin::User {
        return Ok(());
    }
    let io = |e: io::Error| Error(format!("{id}: {e}"));
    let root = crate::user_dir(kind).ok_or_else(|| Error("there is no home folder".into()))?;
    let copied = Copied {
        hash: skill.hash().map_err(io)?,
        text: fs::read_to_string(skill.dir.join(SKILL_FILE)).map_err(io)?,
    };
    add::copy_over(skill, &root)?;
    let mut originals = originals();
    originals.insert(id.to_owned(), copied);
    let kept = keep(&originals).map_err(io);
    links::keep();
    kept
}

/// Writes `text` as the `SKILL.md` of the skill `id`, which is the person's from then on. What isn't right is refused, and
/// everything stays as it was.
pub fn write(kind: SkillKind, id: &str, text: &str) -> Result<(), Error> {
    if text.len() as u64 > MAX_SIZE {
        return Err(Error("this is too large for a skill".into()));
    }
    let there = find();
    let there = there.get(id).filter(|skill| skill.kind == kind);
    let dir = there.map(|skill| skill.dir.clone());
    // One that can't be read as it is may be put right.
    let dir = dir.or_else(|| Some(crate::user_dir(kind)?.join(id)).filter(|dir| dir.is_dir()));
    let dir = dir.ok_or_else(|| Error(format!("there is no {kind} skill {id}")))?;
    let new = Skill::parse(id, kind, Origin::User, &dir, text)?;
    if let Some(problem) = new.problems().into_iter().next() {
        return Err(Error(problem));
    }
    if there.is_some() {
        made_theirs(kind, id)?;
    }
    let dir = crate::user_dir(kind).ok_or_else(|| Error("there is no home folder".into()))?;
    replace(&dir.join(id), text).map_err(|e| Error(format!("{id}: {e}")))?;
    links::keep();
    Ok(())
}

fn replace(dir: &Path, text: &str) -> io::Result<()> {
    // Beside the folder, as all in it counts for the hash.
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    let partial = dir.with_file_name(format!(".{name}.changed"));
    fs::write(&partial, text)?;
    fs::rename(partial, dir.join(SKILL_FILE))
}

/// Nothing is kept of what the original of `id` was: the person's copy is gone.
pub fn forget(id: &str) -> io::Result<()> {
    links::keep();
    let mut originals = originals();
    match originals.remove(id) {
        Some(_) => keep(&originals),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_of_the_original_is_told_beside_the_persons() {
        let dir = std::env::temp_dir().join(format!("skyarch-edit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let write = |of: &str, body: &str| {
            let at = dir.join(of).join("news");
            fs::create_dir_all(&at).unwrap();
            let text = format!("---\nname: N\ndescription: d\n---\n{body}\n");
            fs::write(at.join(SKILL_FILE), &text).unwrap();
            text
        };
        let read = |of: &str, origin| {
            Skill::read(&dir.join(of).join("news"), SkillKind::Workflow, origin).unwrap()
        };
        let first = write("package", "1. Read.\n2. Sum up.");
        write("user", "1. Read.\n2. Sum up.");
        let mut originals = Originals::new();
        let stands = |originals: &Originals| {
            let packages = [read("package", Origin::System)];
            changed_from(&read("user", Origin::User), &packages, originals)
        };
        assert_eq!(stands(&originals), None, "a copy as it was");

        write("user", "1. Read.\n2. Sing.");
        let changed = stands(&originals).unwrap();
        assert_eq!(changed.original, first);
        assert!(!changed.behind && changed.new.is_empty() && changed.gone.is_empty());

        let hash = read("package", Origin::System).hash().unwrap();
        originals.insert("news".into(), Copied { hash, text: first });
        assert!(!stands(&originals).unwrap().behind);
        write("package", "1. Read it all.\n2. Sum up.");
        let changed = stands(&originals).unwrap();
        assert!(changed.behind);
        assert_eq!(changed.new, ["1. Read it all."]);
        assert_eq!(changed.gone, ["1. Read."]);
        assert_eq!(
            changed_from(&read("user", Origin::User), &[], &originals),
            None
        );

        replace(&dir.join("user/news"), "x").unwrap();
        assert_eq!(fs::read_dir(dir.join("user")).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }
}
