//! What a coding agent needs that the person started from the card for something else than a project of theirs
//! ([`Aim`]): a skill for skyarch's agent, skyarch itself, icons for the apps, or a temporary project. It is made ready in the agent's
//! terminal, just before it becomes the agent. One for a project, also a temporary one, is told nothing of skyarch.

use std::fs;
use std::io::{self, IsTerminal, Write};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use rustix::fs::{FlockOperation, Mode, OFlags};
use skyarch_apps::coding::{Aim, Handed, put_guide};
use skyarch_apps::temporary;
use skyarch_draw::guide;
use skyarch_own::source::Source;
use skyarch_own::{Places, Wish, build};

const GUIDE_NAME: &str = "write-skyarch-skill";
const GUIDE: &str = include_str!("../../../config/coding/write-skyarch-skill/SKILL.md");
/// Said where the agent may use the desktop: its commands are then an agent's.
const NOT_BY_COMMAND: &str = "You may use the desktop, with the tools of the MCP server skyarch. Your commands can't ask \
                              skyarch for anything";

/// Where the agent starts, and with which words.
#[derive(Debug)]
pub struct Ready {
    pub folder: PathBuf,
    pub task: String,
    /// Held for as long as the agent runs, which this process becomes: nothing tidies the folder away.
    _lock: Option<OwnedFd>,
}

/// Has ready what `handed` needs; the error says plainly why it can't be. `desktop`: it may use that.
pub fn ready(handed: &Handed, desktop: bool) -> Result<Ready, String> {
    let ready = |folder: PathBuf, task: String| Ready {
        folder,
        task,
        _lock: None,
    };
    Ok(match handed.aim {
        None => ready(handed.folder.clone(), handed.task.clone()),
        Some(Aim::Temporary) => {
            let name = handed.folder.file_name().and_then(|name| name.to_str());
            let folder = temporary::make(name.unwrap_or("project"))
                .map_err(|e| format!("A folder for it couldn't be made: {e}."))?;
            let lock = hold(&folder)
                .map_err(|e| format!("Its folder couldn't be kept from being tidied away: {e}."))?;
            Ready {
                _lock: Some(lock),
                ..ready(folder, handed.task.clone())
            }
        }
        Some(Aim::Skill) => {
            let folder = skyarch_skills::user_dir().ok_or("Your home folder isn't known.")?;
            put_guide(&folder, GUIDE_NAME, GUIDE)
                .map_err(|e| format!("The guide for writing skills couldn't be put there: {e}."))?;
            let first = for_a_skill(desktop);
            ready(folder, with_wish(&first, &handed.task))
        }
        Some(Aim::Icons) => {
            let folder = guide::folder().ok_or("Your home folder isn't known.")?;
            put_guide(&folder, guide::NAME, guide::GUIDE)
                .map_err(|e| format!("The guide for drawing icons couldn't be put there: {e}."))?;
            ready(folder, with_wish(&for_icons(desktop), &handed.task))
        }
        Some(Aim::Skyarch) => {
            let places = Places::user().ok_or("Your home folder isn't known.")?;
            let official = places
                .official()
                .map_err(|e| format!("skyarch can't be changed from here: {e}."))?;
            let objects = places.source().join(".git/objects");
            let wish = with_progress("Getting the source of your skyarch", &objects, move || {
                let got = Source::ready(&places, &official);
                got.map(|_| Wish::of(&places, &official))
            });
            let wish = wish.map_err(|e| {
                format!(
                    "The source of your skyarch couldn't be made ready: {e}.\n\nNothing has changed. If it had to be \
                     downloaded, that needs the internet: try again later."
                )
            })?;
            let first = for_skyarch(&wish, &build::to_install(), desktop);
            ready(wish.folder, with_wish(&first, &handed.task))
        }
    })
}

fn for_a_skill(desktop: bool) -> String {
    let may = match desktop {
        true => format!(
            " {NOT_BY_COMMAND}, so `skyarch ask` is refused; `skyarch skills check` and `run` work."
        ),
        false => String::new(),
    };
    format!(
        "Use the skill {GUIDE_NAME} (.agents/skills/{GUIDE_NAME}/SKILL.md): it says how this is done, step by step. This \
         person wishes to have a skill for the agent of skyarch, their desktop, or to change one of theirs, which are \
         the folders here.{may}"
    )
}

fn for_icons(desktop: bool) -> String {
    match desktop {
        true => format!("{} {NOT_BY_COMMAND} but `skyarch icons`.", guide::words()),
        false => guide::words(),
    }
}

fn for_skyarch(wish: &Wish, missing: &[&str], desktop: bool) -> String {
    let mut first = wish.words();
    if !missing.is_empty() {
        first += &format!(
            " This computer lacks what a build needs ({}): step 6 of customize-skyarch says how they get it. Have that \
             done before anything is compiled.",
            missing.join(", ")
        );
    }
    if desktop {
        first += &format!(" {NOT_BY_COMMAND} but the card of `skyarch own on`.");
    }
    first
}

/// `first`, and what the person wrote.
fn with_wish(first: &str, task: &str) -> String {
    match task {
        "" => format!("{first} They haven't said yet what they wish for: ask them."),
        task => format!("{first} They wrote:\n\n{task}"),
    }
}

/// Locks `folder`, for which systemd-tmpfiles leaves it and all in it alone (tmpfiles.d(5), "Age"). The lock is also that of
/// the program that this process becomes.
fn hold(folder: &Path) -> io::Result<OwnedFd> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW;
    let folder = rustix::fs::open(folder, flags, Mode::empty())?;
    rustix::fs::flock(&folder, FlockOperation::NonBlockingLockShared)?;
    Ok(folder)
}

/// Does `work`, and shows in the terminal that it goes on and how much came into `folder`, if it takes a moment.
fn with_progress<T: Send + 'static>(
    what: &str,
    folder: &Path,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tell, told) = mpsc::channel();
    thread::spawn(move || tell.send(work()));
    let mut out = io::stdout();
    let shows = out.is_terminal();
    let mut shown = false;
    loop {
        match told.recv_timeout(Duration::from_millis(400)) {
            Ok(done) => {
                if shown {
                    let _ = writeln!(out);
                }
                return done;
            }
            Err(RecvTimeoutError::Disconnected) => return Err("it broke off".into()),
            Err(RecvTimeoutError::Timeout) if shows => {
                shown = true;
                let megabytes = size(folder) / 1_000_000;
                let _ = write!(out, "\r{what}, about 20 MB… {megabytes} MB so far");
                let _ = out.flush();
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

fn size(folder: &Path) -> u64 {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let sizes = entries.filter_map(|entry| {
        let about = entry.metadata().ok()?;
        Some(match about.is_dir() {
            true => size(&entry.path()),
            false => about.len(),
        })
    });
    sizes.sum()
}

#[cfg(test)]
mod tests {
    use skyarch_skills::{Origin, Skill};

    use super::*;

    fn handed(aim: Option<Aim>) -> Handed {
        Handed {
            agent: "claude-code".into(),
            own: true,
            folder: "/somewhere/dec-25".into(),
            aim,
            model: None,
            task: "fix it".into(),
            desktop: None,
        }
    }

    #[test]
    fn a_project_is_told_nothing_of_skyarch() {
        let plain = ready(&handed(None), false).unwrap();
        assert_eq!(plain.task, "fix it");
        assert_eq!(plain.folder, Path::new("/somewhere/dec-25"));

        let temporary = ready(&handed(Some(Aim::Temporary)), false).unwrap();
        assert_eq!(temporary.task, "fix it");
        assert_eq!(fs::read_dir(&temporary.folder).unwrap().count(), 0);
        let folder = temporary.folder.to_str().unwrap().to_owned();
        assert!(folder.contains("/dec-25") && !folder.contains("skyarch"));
        // It is held, and no longer than that.
        let other = fs::File::open(&folder).unwrap();
        let alone = || rustix::fs::flock(&other, FlockOperation::NonBlockingLockExclusive);
        assert!(alone().is_err());
        drop(temporary);
        assert!(alone().is_ok());
        fs::remove_dir(&folder).unwrap();
        // Unless there are others.
        let _ = fs::remove_dir(temporary::folder().unwrap());
    }

    #[test]
    fn the_guide_is_there_for_all_agents_and_is_no_skill_of_skyarchs() {
        let skills = tempfile::tempdir().unwrap();
        put_guide(skills.path(), GUIDE_NAME, GUIDE).unwrap();
        put_guide(skills.path(), GUIDE_NAME, GUIDE).unwrap();
        for folder in [".agents/skills", ".claude/skills"] {
            let guide = skills.path().join(folder).join(GUIDE_NAME).join("SKILL.md");
            assert_eq!(fs::read_to_string(guide).unwrap(), GUIDE);
        }
        let found = skyarch_skills::find_in(&[(Origin::User, skills.path().to_owned())]);
        assert!(found.skills.is_empty() && found.broken.is_empty());
        assert!(GUIDE.starts_with(&format!("---\nname: {GUIDE_NAME}\n")));
    }

    #[test]
    fn the_guide_for_icons_names_the_commands_there_are() {
        assert!(guide::GUIDE.starts_with(&format!("---\nname: {}\n", guide::NAME)));
        assert!(guide::words().contains(guide::NAME));
        for command in ["list", "draft", "show"] {
            assert!(guide::GUIDE.contains(&format!("skyarch icons {command}")));
        }
    }

    #[test]
    fn the_guides_examples_are_right() {
        let skill = |text: &str| Skill::parse("x", Origin::User, Path::new("/nowhere"), text);
        let blocks: Vec<&str> = GUIDE.split("````").skip(1).step_by(2).collect();
        assert_eq!(blocks.len(), 2);
        let texts: Vec<&str> = blocks
            .iter()
            .map(|block| block.split_once('\n').unwrap().1)
            .collect();
        let ours = include_str!("../../../config/skills/morning-routine/SKILL.md");
        assert_eq!(texts[0], ours);
        // Its folder isn't there, which is all there is to say.
        let problems = skill(texts[1]).unwrap().problems();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].starts_with("the directory"));
    }

    #[test]
    fn the_first_words_name_the_skill_and_what_to_expect() {
        let wish = Wish {
            folder: "/x".into(),
            fetch: false,
            skill: "customize-skyarch",
        };
        let plain = for_skyarch(&wish, &[], false);
        assert!(plain.contains("skill customize-skyarch") && !plain.contains("lacks"));
        let lacks = for_skyarch(&wish, &["rust", "cmake"], true);
        assert!(lacks.contains("(rust, cmake)") && lacks.contains("skyarch own on"));
        assert!(for_a_skill(true).contains("`skyarch ask` is refused"));
        assert!(!for_a_skill(false).contains("MCP"));
        assert!(for_icons(true).contains("but `skyarch icons`"));
        assert!(!for_icons(false).contains("MCP"));
        assert!(with_wish("Do.", "a fox").ends_with("wrote:\n\na fox"));
        assert!(with_wish("Do.", "").ends_with("ask them."));
    }
}
