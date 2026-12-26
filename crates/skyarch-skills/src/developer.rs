//! What a developer agent gets of the developer skills as it is started: a folder for that one run, with a copy of those
//! that are on and of nothing else. It is for the agents that don't find them by the links in `~/.agents/skills`
//! ([`crate::links`]).
//!
//! A copy, so that it is what the person consented to for as long as the agent runs, and so that nothing leads from it to
//! the other skills. It is in memory, below `$XDG_RUNTIME_DIR`, where no agent looks by itself, and says nothing of
//! skyarch. It is named by the process that becomes the agent or waits for it, and goes at the next start after that has
//! ended.

use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::kinds::may_run;
use crate::{Error, Root, Skill, SkillKind, State, Status, find_in, roots};

/// Below `$XDG_RUNTIME_DIR`.
const RUNS: &str = "developer-skills";

fn runs() -> Option<PathBuf> {
    let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    runtime.is_absolute().then(|| runtime.join(RUNS))
}

/// Makes the folder for the developer agent that this process becomes or starts. None: no developer skill is on, and
/// nothing is made. The skills are in `below` of it, as the agent wants them.
pub fn hand_over(below: &str) -> Result<Option<PathBuf>, Error> {
    let runs = runs().ok_or_else(|| Error("XDG_RUNTIME_DIR isn't set".into()))?;
    hand_over_in(&roots(), &State::load(), &runs, std::process::id(), below)
}

/// Deletes what those that have ended were handed, at the start of an agent that can't be handed any.
pub fn clear() {
    if let Some(runs) = runs() {
        sweep(&runs, std::process::id());
    }
}

/// [`hand_over`] of the skills in `roots`, to the process `pid`, below `runs`.
pub fn hand_over_in(
    roots: &[Root],
    state: &State,
    runs: &Path,
    pid: u32,
    below: &str,
) -> Result<Option<PathBuf>, Error> {
    sweep(runs, pid);
    let mut skills = find_in(roots).skills;
    skills.retain(|skill| {
        skill.kind == SkillKind::Developer && state.is_on(skill) && skill.problems().is_empty()
    });
    if skills.is_empty() {
        return Ok(None);
    }
    let run = runs.join(pid.to_string());
    let into = run.join(below);
    let mut handed = 0;
    for skill in &skills {
        let why = |e: io::Error| Error(format!("the skill {}: {e}", skill.id));
        let to = into.join(&skill.id);
        copy(skill, &to).map_err(why)?;
        // It may have been written to since it was looked at.
        let same = Skill::read(&to, skill.kind, skill.origin)
            .ok()
            .and_then(|copied| Some(state.status(&copied, &copied.hash().ok()?)));
        match same {
            Some(Status::On) => handed += 1,
            _ => fs::remove_dir_all(&to).map_err(why)?,
        }
    }
    if handed == 0 {
        let _ = fs::remove_dir_all(run);
        return Ok(None);
    }
    Ok(Some(run))
}

fn copy(skill: &Skill, to: &Path) -> io::Result<()> {
    let folder = |at: &Path| fs::DirBuilder::new().recursive(true).mode(0o700).create(at);
    folder(to)?;
    for file in skill.files()? {
        let (from, to) = (skill.dir.join(&file), to.join(&file));
        if let Some(parent) = to.parent() {
            folder(parent)?;
        }
        if from.symlink_metadata()?.is_symlink() {
            // As a skill's own it would lead out of the copy.
            return Err(io::Error::other(format!("{} is a link", file.display())));
        }
        fs::write(&to, fs::read(&from)?)?;
        let mode = if may_run(&from) { 0o700 } else { 0o600 };
        fs::set_permissions(&to, fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

/// The processes that have a folder in `runs`, with it.
fn all(runs: &Path) -> Vec<(u32, PathBuf)> {
    let entries = fs::read_dir(runs).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse().ok()?;
            Some((pid, entry.path()))
        })
        .collect()
}

fn runs_still(pid: u32) -> bool {
    Path::new("/proc").join(pid.to_string()).exists()
}

/// Deletes the folders of those that have ended, and one that an earlier process with the number `new` had.
fn sweep(runs: &Path, new: u32) {
    for (pid, folder) in all(runs) {
        if pid == new || !runs_still(pid) {
            let _ = fs::remove_dir_all(folder);
        }
    }
}

/// Whether a developer agent that runs now was started with the developer skill `id`: what is turned off since, it keeps.
pub fn is_in_use(id: &str) -> bool {
    let running = |(pid, folder): (u32, PathBuf)| {
        let has = |below: &str| folder.join(below).join(id).is_dir();
        runs_still(pid) && (has("skills") || has(".agents/skills"))
    };
    runs().is_some_and(|runs| all(&runs).into_iter().any(running))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Origin, SKILL_FILE};

    #[test]
    fn a_run_gets_a_copy_of_those_that_are_on_and_nothing_else() {
        let dir = std::env::temp_dir().join(format!("skyarch-hand-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let runs = dir.join("run");
        let roots = SkillKind::ALL.map(|kind| Root {
            kind,
            origin: Origin::User,
            path: dir.join(kind.folder()),
        });
        let mut state = State::default();
        let me = std::process::id();
        let hand = |state: &State| hand_over_in(&roots, state, &runs, me, "skills").unwrap();
        assert_eq!(hand(&state), None);
        for (kind, id) in [
            (SkillKind::System, "of-the-system"),
            (SkillKind::Workflow, "of-the-person"),
            (SkillKind::Developer, "review"),
            (SkillKind::Developer, "off"),
            (SkillKind::Developer, "changed"),
        ] {
            let at = dir.join(kind.folder()).join(id);
            fs::create_dir_all(at.join("scripts")).unwrap();
            let text = format!("---\nname: {id}\ndescription: d\n---\nbody\n");
            fs::write(at.join(SKILL_FILE), text).unwrap();
            let program = at.join("scripts/run");
            fs::write(&program, "#!/bin/sh\n").unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(hand(&state), None);
        assert!(!runs.exists(), "nothing is made for nothing");
        for skill in find_in(&roots).skills {
            if skill.id != "off" {
                state.turn_on(&skill.id, skill.hash().unwrap());
            }
        }
        fs::write(dir.join("developer-skills/changed/more.md"), "x").unwrap();
        // One that ended, whose number nobody has.
        fs::create_dir_all(runs.join("4294967295/skills/gone")).unwrap();

        let run = hand(&state).unwrap();
        assert_eq!(all(&runs), [(me, run.clone())]);
        let names = fs::read_dir(run.join("skills")).unwrap();
        let names: Vec<_> = names.map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(names, ["review"]);
        let copy = run.join("skills/review");
        assert!(!copy.symlink_metadata().unwrap().is_symlink());
        assert!(may_run(&copy.join("scripts/run")) && !may_run(&copy.join(SKILL_FILE)));
        state.turn_off("review");
        assert_eq!(hand(&state), None);
        assert!(!run.exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
