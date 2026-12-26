//! The developer skills that are on, as links in `~/.agents/skills`: there Codex, Pi and OpenCode look for skills by
//! themselves, however they are started, and follow links to folders (Codex: learn.chatgpt.com/docs/build-skills; Pi: its
//! docs/skills.md; OpenCode: opencode.ai/docs/skills).
//!
//! The folder is the person's. A link there is ours only if it leads to a developer skill of its own name in skyarch's
//! folders; nothing else is replaced, followed or deleted. `$XDG_CONFIG_HOME/skyarch/agents-folders` says which of the two
//! folders were made here, and is held while they are changed.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use crate::{Root, Skill, SkillKind, State, config_dir, find_in, roots};

/// Below the home folder.
const AGENTS: &str = ".agents";
const SKILLS: &str = "skills";

/// Has the links be those of the developer skills that are on now. Called after whatever changes which these are, or where
/// they lie. What fails is said in the log, and in the skill's row ([`missing`]).
pub fn keep() {
    let (Some(home), Some(config)) = (skyarch_files::home(), config_dir()) else {
        return;
    };
    let on = || Wanted::of(&roots(), &State::load());
    if let Err(e) = keep_in(&home.join(AGENTS), &config.join("agents-folders"), on) {
        eprintln!("skyarch: the developer skills' links in ~/.agents/skills: {e}");
    }
}

struct Wanted {
    /// Where the developer skills lie.
    roots: Vec<PathBuf>,
    on: BTreeMap<OsString, PathBuf>,
}

impl Wanted {
    fn of(roots: &[Root], state: &State) -> Wanted {
        let is_wanted = |skill: &&Skill| {
            skill.kind == SkillKind::Developer && state.is_on(skill) && skill.problems().is_empty()
        };
        let found = find_in(roots);
        let on = found.skills.iter().filter(is_wanted);
        Wanted {
            on: on.map(|s| (s.id.clone().into(), s.dir.clone())).collect(),
            roots: roots
                .iter()
                .filter(|root| root.kind == SkillKind::Developer)
                .map(|root| root.path.clone())
                .collect(),
        }
    }

    /// Whether what is at `at` was made here.
    fn is_ours(&self, at: &Path) -> bool {
        fs::read_link(at).is_ok_and(|to| {
            to.file_name() == at.file_name()
                && to
                    .parent()
                    .is_some_and(|dir| self.roots.iter().any(|r| r == dir))
        })
    }
}

fn is_link(at: &Path) -> bool {
    at.symlink_metadata().is_ok_and(|about| about.is_symlink())
}

/// [`keep`] in the folder `agents`; `record` says what of it was made here. `wanted` is asked once nobody else changes them.
fn keep_in(agents: &Path, record: &Path, wanted: impl Fn() -> Wanted) -> io::Result<()> {
    // Nothing was ever linked, and nothing is to be.
    if !record.exists() && wanted().on.is_empty() {
        return Ok(());
    }
    if let Some(dir) = record.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut record = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(record)?;
    record.lock()?;
    let wanted = wanted();
    let mut made = String::new();
    record.read_to_string(&mut made)?;
    let mut note = |made: &str| {
        record.set_len(0)?;
        record.rewind()?;
        record.write_all(made.as_bytes())
    };

    let skills = agents.join(SKILLS);
    let there = match fs::read_dir(&skills) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        there => there?.collect::<io::Result<Vec<_>>>()?,
    };
    for at in there.iter().map(fs::DirEntry::path) {
        let to = wanted.on.get(at.file_name().unwrap_or(OsStr::new("")));
        if wanted.is_ours(&at) && fs::read_link(&at).ok().as_ref() != to {
            fs::remove_file(&at)?;
        }
    }
    if wanted.on.is_empty() {
        for (name, folder) in [(SKILLS, skills.as_path()), (AGENTS, agents)] {
            if made.lines().any(|line| line == name) {
                // Only an empty one goes.
                let _ = fs::remove_dir(folder);
            }
        }
        return note("");
    }
    // Where one of the folders is a link, what is behind it may be shared with other programs or computers.
    if is_link(agents) || is_link(&skills) {
        return Ok(());
    }
    for (name, folder) in [(AGENTS, agents), (SKILLS, skills.as_path())] {
        if !folder.exists() {
            fs::create_dir(folder)?;
            made += &format!("{name}\n");
            note(&made)?;
        }
    }
    for (id, to) in &wanted.on {
        match symlink(to, skills.join(id)) {
            // It is there already, or is something of the person's.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            done => done?,
        }
    }
    Ok(())
}

/// Why `skill`, a developer skill that is on, isn't linked, as a sentence for the person; None if it is.
pub(crate) fn missing(skill: &Skill) -> Option<String> {
    missing_in(&skyarch_files::home()?.join(AGENTS), skill)
}

fn missing_in(agents: &Path, skill: &Skill) -> Option<String> {
    let skills = agents.join(SKILLS);
    let at = skills.join(&skill.id);
    if fs::read_link(&at).is_ok_and(|to| to == skill.dir) {
        return None;
    }
    let why = if at.symlink_metadata().is_ok() {
        format!(
            "~/.agents/skills has something else named {}, which stays",
            skill.id
        )
    } else if is_link(agents) || is_link(&skills) {
        "your ~/.agents/skills is a link to another folder, where skyarch puts nothing".into()
    } else {
        "it couldn't be linked in ~/.agents/skills".into()
    };
    Some(format!("Codex, Pi and OpenCode don't get it: {why}."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Origin, SKILL_FILE};

    struct Home {
        dir: PathBuf,
        state: State,
    }

    impl Home {
        fn new(name: &str) -> Home {
            let dir =
                std::env::temp_dir().join(format!("skyarch-links-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Home {
                dir,
                state: State::default(),
            }
        }

        /// The package's before the person's, which count, as [`roots`] has them.
        fn roots(&self) -> Vec<Root> {
            let of = |origin, folder: &str| {
                SkillKind::ALL.map(|kind| Root {
                    kind,
                    origin,
                    path: self.dir.join(folder).join(kind.folder()),
                })
            };
            [of(Origin::System, "usr"), of(Origin::User, "config")].concat()
        }

        fn write(&self, folder: &str, kind: SkillKind, id: &str) -> PathBuf {
            let at = self.dir.join(folder).join(kind.folder()).join(id);
            fs::create_dir_all(&at).unwrap();
            let text = format!("---\nname: {id}\ndescription: d\n---\nbody\n");
            fs::write(at.join(SKILL_FILE), text).unwrap();
            at
        }

        fn turn(&mut self, id: &str, on: bool) {
            if on {
                let found = find_in(&self.roots());
                let hash = found.get(id).unwrap().hash().unwrap();
                self.state.turn_on(id, hash);
            } else {
                self.state.turn_off(id);
            }
            self.keep();
        }

        fn keep(&self) {
            let wanted = || Wanted::of(&self.roots(), &self.state);
            keep_in(
                &self.dir.join(AGENTS),
                &self.dir.join("config/record"),
                wanted,
            )
            .unwrap();
        }

        fn at(&self, id: &str) -> PathBuf {
            self.dir.join(".agents/skills").join(id)
        }

        fn names(&self) -> Vec<String> {
            let entries = fs::read_dir(self.dir.join(".agents/skills"));
            let entries = entries.into_iter().flatten().flatten();
            let mut names: Vec<String> = entries
                .map(|entry| entry.file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }

        fn missing(&self, id: &str) -> Option<String> {
            let found = find_in(&self.roots());
            missing_in(&self.dir.join(AGENTS), found.get(id).unwrap())
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn only_developer_skills_that_are_on_are_linked_and_follow_every_change() {
        let mut home = Home::new("follow");
        home.keep();
        assert!(!home.dir.join(AGENTS).exists() && !home.dir.join("config/record").exists());
        let package = home.write("usr", SkillKind::Developer, "review");
        home.write("config", SkillKind::System, "focus");
        home.write("config", SkillKind::Workflow, "news");
        home.write("config", SkillKind::Developer, "off");
        for id in ["focus", "news"] {
            home.turn(id, true);
        }
        assert!(!home.dir.join(AGENTS).exists());
        home.turn("review", true);
        assert_eq!(home.names(), ["review"]);
        assert_eq!(fs::read_link(home.at("review")).unwrap(), package);
        assert_eq!(home.missing("review"), None);

        // The person's copy takes its place.
        let own = home.write("config", SkillKind::Developer, "review");
        home.keep();
        assert_eq!(fs::read_link(home.at("review")).unwrap(), own);
        // Changed since: off until it is turned on again.
        fs::write(own.join("more.md"), "x").unwrap();
        home.keep();
        assert!(home.names().is_empty());
        home.turn("review", true);
        assert_eq!(home.names(), ["review"]);

        // Another kind, another name, gone.
        let workflow = home.dir.join("config/workflows/review");
        fs::rename(&own, &workflow).unwrap();
        fs::remove_dir_all(&package).unwrap();
        home.keep();
        assert!(home.names().is_empty());
        fs::remove_dir_all(&workflow).unwrap();
        let named_anew = home.write("config", SkillKind::Developer, "reviews");
        home.turn("reviews", true);
        assert_eq!(home.names(), ["reviews"]);
        fs::remove_dir_all(named_anew).unwrap();
        home.keep();
        assert!(!home.dir.join(AGENTS).exists(), "both were made here");
    }

    #[test]
    fn what_is_the_persons_stays_as_it_is() {
        let mut home = Home::new("persons");
        home.write("config", SkillKind::Developer, "review");
        let system = home.write("config", SkillKind::System, "focus");
        let theirs = home.at("review");
        fs::create_dir_all(&theirs).unwrap();
        fs::write(theirs.join(SKILL_FILE), "theirs").unwrap();
        // Links of theirs, also to skyarch's, but not as they are made here.
        symlink(&system, home.at("focus")).unwrap();
        symlink(
            home.dir.join("config/developer-skills/review"),
            home.at("mine"),
        )
        .unwrap();
        symlink("/nowhere", home.at("dead")).unwrap();
        let before = home.names();
        home.turn("review", true);
        assert!(
            home.missing("review")
                .unwrap()
                .contains("something else named review")
        );
        home.turn("review", false);
        assert_eq!(home.names(), before);
        assert_eq!(
            fs::read_to_string(theirs.join(SKILL_FILE)).unwrap(),
            "theirs"
        );

        // Their folder stays, empty too.
        fs::remove_dir_all(home.at("")).unwrap();
        fs::create_dir_all(home.at("")).unwrap();
        home.turn("review", true);
        assert_eq!(home.names(), ["review"]);
        home.turn("review", false);
        assert!(home.at("").is_dir() && home.names().is_empty());
    }

    #[test]
    fn nothing_is_put_behind_a_link() {
        let mut home = Home::new("behind");
        home.write("config", SkillKind::Developer, "review");
        let dotfiles = home.dir.join("dotfiles");
        fs::create_dir_all(&dotfiles).unwrap();
        fs::create_dir_all(home.dir.join(AGENTS)).unwrap();
        symlink(&dotfiles, home.dir.join(".agents/skills")).unwrap();
        home.turn("review", true);
        assert_eq!(fs::read_dir(&dotfiles).unwrap().count(), 0);
        assert!(home.missing("review").unwrap().contains("is a link"));
        home.turn("review", false);
        assert!(is_link(&home.dir.join(".agents/skills")));
    }
}
