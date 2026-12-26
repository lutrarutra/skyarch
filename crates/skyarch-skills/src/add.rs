//! Adding a skill that somebody has as a folder or a file, such as one from the web.

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::{Error, MAX_SIZE, Origin, SKILL_FILE, Skill, SkillKind, find, kinds, valid_id};

/// The most files of a folder that is added.
const MAX_FILES: usize = 200;

/// Copies the skill at `from` into `root`, the user's of the kind `kind`, and gives it as it is there, off: a folder with a
/// `SKILL.md`, all of it, or such a file alone. Checked first; nothing that is there is replaced.
pub fn add(kind: SkillKind, root: &Path, from: &Path) -> Result<Skill, Error> {
    add_beside(kind, root, from, |id| find().get(id).is_some())
}

/// Copies a package's `skill` into `root`, the user's of its kind, under the same ID: it replaces that one from then on.
pub(crate) fn copy_over(skill: &Skill, root: &Path) -> Result<(), Error> {
    add_beside(skill.kind, root, &skill.dir, |_| false).map(|_| ())
}

fn add_beside(
    kind: SkillKind,
    root: &Path,
    from: &Path,
    is_there: impl Fn(&str) -> bool,
) -> Result<Skill, Error> {
    let io = |what: &Path, e: io::Error| Error(format!("{}: {e}", what.display()));
    let folder = from.is_dir();
    let file = match folder {
        true => from.join(SKILL_FILE),
        false => from.to_path_buf(),
    };
    if folder && !file.is_file() {
        let folder = from.display();
        return Err(Error(format!("there is no {SKILL_FILE} in {folder}")));
    }
    let size = std::fs::metadata(&file).map_err(|e| io(&file, e))?.len();
    if size > MAX_SIZE {
        return Err(Error("this is too large for a skill".into()));
    }
    let text = std::fs::read_to_string(&file).map_err(|e| io(&file, e))?;
    let read = Skill::parse("new", kind, Origin::User, from, &text)?;
    // A lone file is in any folder, whose name says nothing.
    let called = from.file_name().and_then(|name| name.to_str());
    let id = called
        .filter(|name| folder && valid_id(name))
        .map_or_else(|| id_of(&read.header.name), str::to_owned);
    if !valid_id(&id) {
        let why = format!("no ID can be made of its name, {:?}", read.header.name);
        return Err(Error(why));
    }
    let to = root.join(&id);
    if to.exists() || is_there(&id) {
        return Err(Error(format!("there is a skill {id} already")));
    }
    let files = match folder {
        true => files_in(from)?,
        false => vec![(file, PathBuf::from(SKILL_FILE))],
    };
    std::fs::create_dir_all(root).map_err(|e| io(root, e))?;
    let draft = root.join(format!(".{id}.draft"));
    let _ = std::fs::remove_dir_all(&draft);
    let copied = (|| {
        for (file, rel) in &files {
            let to = draft.join(rel);
            let into = to.parent().unwrap_or(&draft);
            std::fs::create_dir_all(into).map_err(|e| io(into, e))?;
            // Its words alone: a tool's files need no right to be run. A developer agent starts them as they are.
            let bytes = std::fs::read(file).map_err(|e| io(file, e))?;
            std::fs::write(&to, bytes).map_err(|e| io(&to, e))?;
            if kind == SkillKind::Developer && kinds::may_run(file) {
                let runs = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(&to, runs).map_err(|e| io(&to, e))?;
            }
        }
        let skill = Skill::parse(&id, kind, Origin::User, &draft, &text)?;
        match skill.problems().into_iter().next() {
            Some(problem) => Err(Error(problem)),
            None => std::fs::rename(&draft, &to).map_err(|e| io(&to, e)),
        }
    })();
    if let Err(e) = copied {
        let _ = std::fs::remove_dir_all(&draft);
        return Err(e);
    }
    Skill::read(&to, kind, Origin::User)
}

/// An ID from what people call a skill: `Morning routine` is `morning-routine`.
fn id_of(name: &str) -> String {
    let words = name.split(|c: char| !c.is_ascii_alphanumeric());
    let words: Vec<String> = words
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    words.join("-")
}

/// The files in `folder`, with where each is in it. None that leads elsewhere, and not more than a skill has.
fn files_in(folder: &Path) -> Result<Vec<(PathBuf, PathBuf)>, Error> {
    let io = |what: &Path, e: io::Error| Error(format!("{}: {e}", what.display()));
    let (mut files, mut size) = (Vec::new(), 0);
    let mut folders = vec![PathBuf::new()];
    while let Some(rel) = folders.pop() {
        let dir = folder.join(&rel);
        for entry in std::fs::read_dir(&dir).map_err(|e| io(&dir, e))? {
            let entry = entry.map_err(|e| io(&dir, e))?;
            let (path, rel) = (entry.path(), rel.join(entry.file_name()));
            let about = entry.metadata().map_err(|e| io(&path, e))?;
            if about.is_dir() {
                // What git keeps of it is no part of the skill.
                if entry.file_name() != ".git" {
                    folders.push(rel);
                }
                continue;
            }
            if !about.is_file() {
                return Err(Error(format!("{} is no ordinary file", rel.display())));
            }
            size += about.len();
            files.push((path, rel));
            if files.len() > MAX_FILES || size > MAX_SIZE {
                return Err(Error("this folder is too large for a skill".into()));
            }
        }
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOCUS: &str = "---\nname: Focus Mode!\ndescription: d\n---\nClose Slack.\n";

    #[test]
    fn a_folder_comes_whole_and_a_file_alone() {
        let base = std::env::temp_dir().join(format!("skyarch-add-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, from) = (base.join("skills"), base.join("focus"));
        let add = |from: &Path| add_beside(SkillKind::System, &root, from, |id| id == "taken");
        std::fs::create_dir_all(from.join("scripts")).unwrap();
        assert!(add(&from).unwrap_err().0.contains("no SKILL.md"));
        std::fs::write(from.join(SKILL_FILE), FOCUS).unwrap();
        std::fs::write(from.join("scripts/a.py"), "print(1)").unwrap();

        let added = add(&from).unwrap();
        assert_eq!(
            (added.id.as_str(), added.dir),
            ("focus", root.join("focus"))
        );
        assert!(root.join("focus/scripts/a.py").is_file());
        assert!(add(&from).unwrap_err().0.contains("already"));

        // By its name, and without what else is in its folder.
        let alone = add(&from.join(SKILL_FILE)).unwrap();
        assert_eq!(alone.id, "focus-mode");
        assert_eq!(alone.files().unwrap(), [PathBuf::from(SKILL_FILE)]);

        std::os::unix::fs::symlink("/etc/hostname", from.join("link")).unwrap();
        let taken = base.join("taken");
        std::fs::rename(&from, &taken).unwrap();
        assert!(add(&taken).unwrap_err().0.contains("already"));
        let other = base.join("other");
        std::fs::rename(&taken, &other).unwrap();
        assert!(add(&other).unwrap_err().0.contains("no ordinary file"));
        std::fs::remove_file(other.join("link")).unwrap();
        std::fs::write(
            other.join(SKILL_FILE),
            "---\nname: ''\ndescription: d\n---\n",
        )
        .unwrap();
        assert!(add(&other).unwrap_err().0.contains("name:"));
        let there = std::fs::read_dir(&root).unwrap().count();
        assert_eq!(there, 2, "nothing is left of what couldn't be added");
        std::fs::remove_dir_all(&base).unwrap();
    }
}
