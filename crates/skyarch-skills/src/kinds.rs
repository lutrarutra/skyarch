//! Who uses a skill, and that it can become another's.
//!
//! The kind is the folder a skill lies in, and nothing in its file. So one from elsewhere is added as it is, a move
//! changes none of its bytes, and with that neither its hash nor the consent to it ([`crate::State`]).

use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Error, Header, Origin, SKILL_FILE, Skill, config_dir, find, find_in, roots};

/// Who uses a skill. It goes by what the agent does, not by which program it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SkillKind {
    /// The system agent, by itself when a request fits: whichever program answers in the overlay and uses the desktop.
    System,
    /// The developer agents that skyarch starts for the person, whichever programs those are.
    Developer,
    /// The person, who starts it with `/name`, or a time they set; no agent by itself.
    Workflow,
}

impl SkillKind {
    pub const ALL: [SkillKind; 3] = [SkillKind::System, SkillKind::Developer, SkillKind::Workflow];

    /// The folder these lie in, below skyarch's of the packages and of the user.
    pub fn folder(self) -> &'static str {
        match self {
            SkillKind::System => "skills",
            SkillKind::Developer => "developer-skills",
            SkillKind::Workflow => "workflows",
        }
    }

    /// One of them, in words.
    pub fn title(self) -> &'static str {
        match self {
            SkillKind::System => "System skill",
            SkillKind::Developer => "Developer skill",
            SkillKind::Workflow => "Workflow",
        }
    }

    /// The tab of these in Settings, Skills.
    pub fn tab(self) -> &'static str {
        match self {
            SkillKind::System => "System",
            SkillKind::Developer => "Developer",
            SkillKind::Workflow => "Workflows",
        }
    }

    /// All of them, in words.
    pub fn named(self) -> &'static str {
        match self {
            SkillKind::System => "system skills",
            SkillKind::Developer => "developer skills",
            SkillKind::Workflow => "workflows",
        }
    }

    /// What one with the header `h` is where nobody said it: a workflow if it runs at a time, or if nothing says when the
    /// agent is to follow it, so only its name calls it. Else a system skill, which is followed at its words.
    pub fn fitting(h: &Header) -> SkillKind {
        match h.schedule.is_some() || (h.triggers.is_empty() && h.apps.is_empty()) {
            true => SkillKind::Workflow,
            false => SkillKind::System,
        }
    }

    /// Who uses one, for the card that asks whether it is turned on.
    pub(crate) fn used(self) -> &'static str {
        match self {
            SkillKind::System => "A system skill: the system agent follows it when a request fits.",
            SkillKind::Developer => {
                "A developer skill: your developer agents get it, some also in a terminal of your own."
            }
            SkillKind::Workflow => {
                "A workflow: it runs when you start it by its name, never by an agent's choice."
            }
        }
    }
}

impl fmt::Display for SkillKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            SkillKind::System => "system",
            SkillKind::Developer => "developer",
            SkillKind::Workflow => "workflow",
        })
    }
}

/// What a developer agent may do with the `programs` of a developer skill, in words.
pub fn runs(programs: &[PathBuf]) -> String {
    let names: Vec<String> = programs.iter().map(|p| p.display().to_string()).collect();
    format!(
        "Programs of its own, which the developer agent runs under its own rules: {}",
        names.join(", ")
    )
}

/// Whether the file `at` has the right to be run.
pub(crate) fn may_run(at: &Path) -> bool {
    fs::metadata(at).is_ok_and(|about| about.is_file() && about.permissions().mode() & 0o111 != 0)
}

/// Whether the file `at` is a program: it may be run, or says what runs it.
pub(crate) fn is_program(at: &Path) -> bool {
    let says = || {
        let mut begin = [0; 2];
        let read = fs::File::open(at).and_then(|mut file| file.read_exact(&mut begin));
        read.is_ok() && begin == *b"#!"
    };
    may_run(at) || says()
}

/// Makes the user's skill `id` one of the kind `to`. It has to be right as such a one; nothing is replaced.
///
/// Between system skills and workflows it stays on. Whoever takes one to or from the developer skills turns it off
/// first: its programs run under other rules there.
pub fn become_kind(id: &str, to: SkillKind) -> Result<(), Error> {
    let found = find();
    let skill = found
        .get(id)
        .ok_or_else(|| Error(format!("there is no skill {id}")))?;
    if skill.origin != Origin::User {
        return Err(Error(format!("{id} belongs to a package")));
    }
    let root = crate::user_dir(to).ok_or_else(|| Error("there is no home folder".into()))?;
    goes_to(skill, to, &root)?;
    crate::links::keep();
    Ok(())
}

fn goes_to(skill: &Skill, to: SkillKind, root: &Path) -> Result<(), Error> {
    if skill.kind == to {
        return Ok(());
    }
    let as_such = Skill::read(&skill.dir, to, skill.origin)?;
    if let Some(problem) = as_such.problems().into_iter().next() {
        return Err(Error(problem));
    }
    let io = |e: io::Error| Error(format!("{}: {e}", root.display()));
    fs::create_dir_all(root).map_err(io)?;
    let at = root.join(&skill.id);
    if at.symlink_metadata().is_ok() {
        return Err(Error(format!("{} is there already", at.display())));
    }
    fs::rename(&skill.dir, at).map_err(io)
}

/// Gives the user's skills from before there were kinds theirs, once: then every skill was both followed by the
/// agent and called with `/name`, and all lay in the folder of the system skills. What changes its folder is on as
/// before. The IDs of those that became workflows.
pub fn sort_old() -> io::Result<Vec<String>> {
    match config_dir() {
        Some(dir) => {
            let packages: Vec<_> = roots()
                .into_iter()
                .filter(|root| root.origin == Origin::System)
                .collect();
            sort_in(&dir, &find_in(&packages).skills)
        }
        None => Ok(Vec::new()),
    }
}

/// [`sort_old`] in the user's folder `dir`; `packages` are the skills of packages.
fn sort_in(dir: &Path, packages: &[Skill]) -> io::Result<Vec<String>> {
    // That there is this folder says that it was done. It gets its name last, so a start that breaks off goes on.
    let done = dir.join(SkillKind::Workflow.folder());
    let old = dir.join(SkillKind::System.folder());
    if done.exists() || !old.is_dir() {
        return Ok(Vec::new());
    }
    let begun = dir.join(".workflows.new");
    fs::create_dir_all(&begun)?;
    for entry in fs::read_dir(&old)? {
        let entry = entry?;
        let hidden = entry.file_name().to_string_lossy().starts_with('.');
        if hidden || !entry.path().join(SKILL_FILE).is_file() {
            continue;
        }
        // One that can't be read stays where the person looks for it.
        let Ok(skill) = Skill::read(&entry.path(), SkillKind::System, Origin::User) else {
            continue;
        };
        if kind_of_old(&skill, packages) == SkillKind::Workflow {
            fs::rename(entry.path(), begun.join(entry.file_name()))?;
        }
    }
    let mut sorted: Vec<String> = fs::read_dir(&begun)?
        .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
        .collect::<io::Result<_>>()?;
    sorted.sort();
    fs::rename(begun, done)?;
    Ok(sorted)
}

/// What a skill from before is: what its header says, and one that replaces a package's what that is.
fn kind_of_old(skill: &Skill, packages: &[Skill]) -> SkillKind {
    if let Some(theirs) = packages.iter().find(|p| p.id == skill.id) {
        return theirs.kind;
    }
    SkillKind::fitting(&skill.header)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Root, State, Status};

    fn write(at: &Path, header: &str) {
        fs::create_dir_all(at).unwrap();
        fs::write(at.join(SKILL_FILE), format!("---\n{header}\n---\nDo it.\n")).unwrap();
    }

    fn users(dir: &Path) -> Vec<Root> {
        SkillKind::ALL
            .map(|kind| Root {
                kind,
                origin: Origin::User,
                path: dir.join(kind.folder()),
            })
            .into()
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("skyarch-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn old_skills_are_sorted_once_and_stay_on() {
        let dir = folder("sort");
        let old = dir.join("skills");
        write(
            &old.join("focus"),
            "name: F\ndescription: d\ntriggers: [focus mode]",
        );
        write(
            &old.join("slides"),
            "name: S\ndescription: d\napps: [org.x]",
        );
        write(
            &old.join("news"),
            "name: N\ndescription: d\ntriggers: [news]\nschedule: daily",
        );
        write(&old.join("tidy"), "name: T\ndescription: d");
        // The person's own version of a package's workflow.
        write(
            &old.join("morning-routine"),
            "name: M\ndescription: d\ntriggers: [good morning]",
        );
        write(&old.join("broken"), "name: B");
        write(&old.join(".draft"), "name: D\ndescription: d");
        let of_package = Skill::parse(
            "morning-routine",
            SkillKind::Workflow,
            Origin::System,
            Path::new("/usr/x"),
            "---\nname: M\ndescription: d\n---\n",
        )
        .unwrap();
        let mut state = State::default();
        for skill in find_in(&users(&dir)).skills {
            state.turn_on(&skill.id, skill.hash().unwrap());
        }

        // An earlier start broke off after the first.
        fs::create_dir_all(dir.join(".workflows.new")).unwrap();
        fs::rename(old.join("tidy"), dir.join(".workflows.new/tidy")).unwrap();
        let sorted = sort_in(&dir, std::slice::from_ref(&of_package)).unwrap();
        assert_eq!(sorted, ["morning-routine", "news", "tidy"]);

        let found = find_in(&users(&dir));
        let kinds = found.skills.iter().map(|s| (s.id.as_str(), s.kind));
        assert_eq!(
            kinds.collect::<Vec<_>>(),
            [
                ("focus", SkillKind::System),
                ("morning-routine", SkillKind::Workflow),
                ("news", SkillKind::Workflow),
                ("slides", SkillKind::System),
                ("tidy", SkillKind::Workflow),
            ]
        );
        assert!(found.skills.iter().all(|skill| state.is_on(skill)));
        assert_eq!(found.broken.len(), 1, "it is still told of");
        assert!(old.join(".draft").is_dir());

        // What the person makes later stays where they put it.
        write(&old.join("later"), "name: L\ndescription: d");
        assert!(sort_in(&dir, &[]).unwrap().is_empty());
        assert!(old.join("later").is_dir());
        fs::remove_dir_all(&dir).unwrap();
        assert!(sort_in(&dir, &[]).unwrap().is_empty());
        assert!(!dir.exists(), "nothing is made where there is none");
    }

    #[test]
    fn a_skill_becomes_another_kind_only_if_it_is_right_there() {
        let dir = folder("become");
        write(
            &dir.join("skills/focus"),
            "name: Focus mode\ndescription: d\ntriggers: [focus]",
        );
        write(&dir.join("skills/review"), "name: review\ndescription: d");
        let get = |id: &str| find_in(&users(&dir)).get(id).cloned().unwrap();
        let goes = |id: &str, to: SkillKind| goes_to(&get(id), to, &dir.join(to.folder()));

        let mut state = State::default();
        state.turn_on("focus", get("focus").hash().unwrap());
        goes("focus", SkillKind::Workflow).unwrap();
        assert_eq!(get("focus").kind, SkillKind::Workflow);
        let hash = get("focus").hash().unwrap();
        assert_eq!(state.status(&get("focus"), &hash), Status::On);

        let why = goes("focus", SkillKind::Developer).unwrap_err().0;
        assert!(why.contains("name: that of its folder"), "{why}");
        assert_eq!(get("focus").kind, SkillKind::Workflow);
        goes("review", SkillKind::Developer).unwrap();
        let review = get("review");
        assert_eq!(review.kind, SkillKind::Developer);
        // Never over another.
        write(&dir.join("skills/review"), "name: other\ndescription: d");
        assert!(goes_to(&review, SkillKind::System, &dir.join("skills")).is_err());

        // One ID in two kinds: one counts, and the other is told of.
        let found = find_in(&users(&dir));
        assert_eq!(found.get("review").unwrap().kind, SkillKind::System);
        assert_eq!(found.broken[0].root.kind, SkillKind::Developer);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_developer_skill_has_the_common_form_and_says_its_programs() {
        let dir = folder("developer");
        let at = dir.join("review");
        write(
            &at,
            "name: review\ndescription: d\nlicense: MIT\nallowed-tools: Read\nargument-hint: x",
        );
        fs::create_dir(at.join("scripts")).unwrap();
        fs::write(at.join("scripts/check.sh"), "#!/bin/sh\n").unwrap();
        fs::write(at.join("notes.md"), "words").unwrap();
        let read = |kind| Skill::read(&at, kind, Origin::User);
        let skill = read(SkillKind::Developer).unwrap();
        assert!(skill.problems().is_empty(), "{:?}", skill.problems());
        assert_eq!(skill.programs(), [PathBuf::from("scripts/check.sh")]);
        assert!(skill.consent().contains("own rules: scripts/check.sh"));
        // For the others a word of its own is a slip, but not one of the common form.
        let why = read(SkillKind::System).unwrap_err().0;
        assert!(why.contains("argument-hint"), "{why}");
        write(
            &at,
            "name: Review it\ndescription: d\nlicense: MIT\nmetadata: { a: b }\ncompatibility: x",
        );
        assert!(read(SkillKind::Workflow).unwrap().problems().is_empty());
        assert_eq!(read(SkillKind::Developer).unwrap().problems().len(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }
}
