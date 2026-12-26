//! What the shell and `skyarch agent` share of the person's developer agents: the folders these worked in, and a task
//! that the person typed in the conversation's card, on its way to the agent's program ([`Handed`]); and which models an
//! agent can be started with ([`Models`]), and the one the person chose for it.

use std::collections::BTreeMap;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use serde::{Deserialize, Serialize};
use skyarch_skills::SkillKind;

/// The most folders that are kept, and shown.
const KEPT: usize = 9;

/// A folder of the person's from the environment, or its usual place below their home.
fn place(variable: &str, usual: &str) -> Option<PathBuf> {
    let absolute = |name: &str| {
        let path = std::env::var_os(name).map(PathBuf::from);
        path.filter(|path| path.is_absolute())
    };
    absolute(variable).or_else(|| Some(absolute("HOME")?.join(usual)))
}

/// `$XDG_STATE_HOME/skyarch/coding-folders`: a folder a line, the last one first.
fn folders_file() -> Option<PathBuf> {
    Some(place("XDG_STATE_HOME", ".local/state")?.join("skyarch/coding-folders"))
}

/// The folders that developer agents were started in and that are still there, the last one first.
pub fn folders() -> Vec<PathBuf> {
    folders_file().map(|file| read(&file)).unwrap_or_default()
}

fn read(file: &Path) -> Vec<PathBuf> {
    let text = fs::read_to_string(file).unwrap_or_default();
    let all = text.lines().map(PathBuf::from);
    all.filter(|folder| folder.is_absolute() && folder.is_dir())
        .take(KEPT)
        .collect()
}

/// `$XDG_STATE_HOME/skyarch/coding-desktop`: the folders whose agents the person last let use the desktop, a line each.
///
/// It only sets the switch in the card, which shows it before each start: the daemon gives nothing by it.
fn desktop_file() -> Option<PathBuf> {
    Some(place("XDG_STATE_HOME", ".local/state")?.join("skyarch/coding-desktop"))
}

/// Whether an agent in `folder` was last started so that it may use the desktop.
pub fn uses_desktop(folder: &Path) -> bool {
    desktop_file().is_some_and(|file| listed(&file).iter().any(|there| there == folder))
}

/// Keeps for `folder` whether an agent there may use the desktop.
pub fn keep_desktop(folder: &Path, may: bool) -> io::Result<()> {
    match desktop_file() {
        Some(file) => keep(&file, folder, may),
        None => Ok(()),
    }
}

fn listed(file: &Path) -> Vec<PathBuf> {
    let text = fs::read_to_string(file).unwrap_or_default();
    text.lines().map(PathBuf::from).collect()
}

fn keep(file: &Path, folder: &Path, may: bool) -> io::Result<()> {
    let mut all = listed(file);
    if all.iter().any(|there| there == folder) == may {
        return Ok(());
    }
    all.retain(|there| there != folder && there.is_dir());
    if may {
        all.push(folder.to_owned());
    }
    put(file, all.iter().map(PathBuf::as_path))
}

/// Puts `folder` first among them.
pub fn remember(folder: &Path) -> io::Result<()> {
    match folders_file() {
        Some(file) => write(&file, folder),
        None => Ok(()),
    }
}

fn write(file: &Path, folder: &Path) -> io::Result<()> {
    let before = read(file);
    let others = before.iter().map(PathBuf::as_path);
    let all = std::iter::once(folder)
        .chain(others.filter(|other| *other != folder))
        .take(KEPT);
    put(file, all)
}

/// Writes `folders` in `file`, a line each.
fn put<'a>(file: &Path, folders: impl Iterator<Item = &'a Path>) -> io::Result<()> {
    let lines: Vec<String> = folders
        .filter_map(|folder| folder.to_str().filter(|text| !text.contains('\n')))
        .map(|folder| format!("{folder}\n"))
        .collect();
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let new = file.with_extension("new");
    fs::write(&new, lines.concat())?;
    fs::rename(new, file)
}

/// A model that a developer agent can be started with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    /// As the agent's option takes it: `opus`, `openai/gpt-4.1`.
    pub id: String,
    /// For people.
    pub name: String,
    /// What it is for, or who offers it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
}

/// Which models a developer agent has: what `skyarch agent models` says, as JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Models {
    /// It can be told one as it is started.
    pub takes: bool,
    pub models: Vec<Model>,
    /// Why there are none, for people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

impl Models {
    pub fn of(models: Vec<Model>) -> Models {
        Models {
            takes: true,
            models,
            why: None,
        }
    }

    /// It takes one, but which there are isn't known.
    pub fn unknown(why: &str) -> Models {
        Models {
            why: Some(why.into()),
            ..Models::of(Vec::new())
        }
    }

    /// It takes none as it is started.
    pub fn untaken(why: &str) -> Models {
        Models {
            takes: false,
            ..Models::unknown(why)
        }
    }
}

/// Whether `name` can be a model's. It is one argument of a program's, which must not take it for an option.
pub fn is_model(name: &str) -> bool {
    (1..=200).contains(&name.len())
        && !name.starts_with('-')
        && name.chars().all(|c| c.is_ascii_graphic())
}

/// `$XDG_STATE_HOME/skyarch/coding-models`: the model the person chose for each agent, by the agent's ID.
fn models_file() -> Option<PathBuf> {
    Some(place("XDG_STATE_HOME", ".local/state")?.join("skyarch/coding-models"))
}

/// The model that the person chose for `agent`. None: the agent's own setting.
pub fn model(agent: &str) -> Option<Model> {
    chosen(&models_file()?).remove(agent)
}

/// Keeps `model` for `agent`; none has it start by its own setting again.
pub fn keep_model(agent: &str, model: Option<&Model>) -> io::Result<()> {
    match models_file() {
        Some(file) => choose(&file, agent, model),
        None => Err(io::Error::other("HOME isn't set")),
    }
}

fn chosen(file: &Path) -> BTreeMap<String, Model> {
    let read = fs::read(file).unwrap_or_default();
    let mut all: BTreeMap<String, Model> = serde_json::from_slice(&read).unwrap_or_default();
    all.retain(|_, model| is_model(&model.id));
    all
}

fn choose(file: &Path, agent: &str, model: Option<&Model>) -> io::Result<()> {
    let mut all = chosen(file);
    let before = match model {
        Some(model) => all.insert(agent.to_owned(), model.clone()),
        None => all.remove(agent),
    };
    if before.as_ref() == model {
        return Ok(());
    }
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let new = file.with_extension("new");
    fs::write(&new, serde_json::to_vec(&all)?)?;
    fs::rename(new, file)
}

/// `folder` as people read it: `~/projects/site`.
pub fn short(folder: &Path, home: &Path) -> String {
    match folder.strip_prefix(home) {
        Ok(rest) if rest == Path::new("") => "~".to_owned(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => folder.display().to_string(),
    }
}

/// Puts the guide `text`, called `name`, where developer agents look for theirs, in `folder`. The two folders it makes there
/// are hidden, so whoever lists `folder` takes neither for something of the person's.
pub fn put_guide(folder: &Path, name: &str, text: &str) -> io::Result<()> {
    let at = Path::new(".agents/skills").join(name);
    let guide = folder.join(&at);
    fs::create_dir_all(&guide)?;
    let file = guide.join("SKILL.md");
    if fs::read_to_string(&file).ok().as_deref() != Some(text) {
        fs::write(file, text)?;
    }
    let link = folder.join(".claude/skills").join(name);
    if link.symlink_metadata().is_err() {
        fs::create_dir_all(folder.join(".claude/skills"))?;
        symlink(Path::new("../..").join(at), link)?;
    }
    Ok(())
}

/// What the person has their developer agent make, where that isn't a project in a folder they chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Aim {
    /// A skill of this kind, beside their others.
    Skill(SkillKind),
    /// skyarch itself, in the source of the installed version (docs/own-builds.md).
    Skyarch,
    /// Icons for the apps, as a draft (docs/architecture.md, "Icons drawn by an agent").
    Icons,
    /// A project in a new folder that goes by itself ([`crate::temporary`]).
    Temporary,
}

/// A developer agent to start with what the person typed. It goes from the shell to `skyarch agent begin` in a file
/// that only they can read, and which is gone once it is read: the command line that opens the terminal is a
/// shell's, and the task is for none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handed {
    /// The agent's ID, and whether it is the person's own installation and not skyarch's copy.
    pub agent: String,
    pub own: bool,
    /// Where it works. For a temporary project the folder to be made, or one with a name like it.
    pub folder: PathBuf,
    /// What it makes. None: whatever they say, in `folder`, and it is told nothing beside that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aim: Option<Aim>,
    /// The ID of the skill it changes, of the kind that `aim` says. None: a new one, or no skill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<String>,
    /// The model it is told to use. None: its own setting, and it is told nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Empty: it is only opened there.
    pub task: String,
    /// What it may use the desktop with, if the person lets it: the daemon gave this for the one start, and takes it
    /// once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop: Option<String>,
}

impl Handed {
    /// Writes it down, for as long as the person is logged in at most.
    pub fn write(&self) -> io::Result<PathBuf> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let runtime = runtime
            .filter(|path| path.is_absolute())
            .ok_or_else(|| io::Error::other("XDG_RUNTIME_DIR isn't set"))?;
        self.write_in(&runtime.join("skyarch"))
    }

    fn write_in(&self, folder: &Path) -> io::Result<PathBuf> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let at = folder.join(format!("handed-{}-{number}.json", std::process::id()));
        // One of a shell that had the same process number, and whose terminal never came.
        let _ = fs::remove_file(&at);
        let mut new = OpenOptions::new();
        let mut file = new.write(true).create_new(true).mode(0o600).open(&at)?;
        file.write_all(&serde_json::to_vec(self)?)?;
        Ok(at)
    }

    /// Reads it and takes it away: it is started once.
    pub fn take(file: &Path) -> io::Result<Handed> {
        let read = fs::read(file)?;
        fs::remove_file(file)?;
        Ok(serde_json::from_slice(&read)?)
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn folder(name: &str) -> PathBuf {
        let at = std::env::temp_dir().join(format!("skyarch-coding-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&at);
        fs::create_dir_all(&at).unwrap();
        at
    }

    #[test]
    fn the_last_folder_comes_first_once() {
        let root = folder("folders");
        let file = root.join("state/skyarch/coding-folders");
        let (one, two) = (root.join("one"), root.join("two"));
        fs::create_dir_all(&one).unwrap();
        fs::create_dir_all(&two).unwrap();
        write(&file, &one).unwrap();
        write(&file, &two).unwrap();
        assert_eq!(read(&file), [two.clone(), one.clone()]);
        write(&file, &one).unwrap();
        assert_eq!(read(&file), [one.clone(), two.clone()]);
        fs::remove_dir(&one).unwrap();
        assert_eq!(read(&file), [two]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_desktop_is_let_for_each_folder_by_itself() {
        let root = folder("desktop");
        let file = root.join("state/skyarch/coding-desktop");
        let (one, two) = (root.join("one"), root.join("two"));
        fs::create_dir_all(&one).unwrap();
        fs::create_dir_all(&two).unwrap();
        keep(&file, &one, false).unwrap();
        assert!(!file.exists(), "off is how it is anyway");
        keep(&file, &one, true).unwrap();
        keep(&file, &two, true).unwrap();
        keep(&file, &two, true).unwrap();
        assert_eq!(listed(&file), [one.clone(), two.clone()]);
        keep(&file, &one, false).unwrap();
        assert_eq!(listed(&file), [two]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_model_is_kept_for_each_agent_by_itself() {
        let root = folder("models");
        let file = root.join("state/skyarch/coding-models");
        let model = |id: &str| Model {
            id: id.into(),
            name: id.to_uppercase(),
            about: String::new(),
        };
        choose(&file, "pi", None).unwrap();
        assert!(!file.exists(), "its own setting is how it is anyway");
        choose(&file, "pi", Some(&model("a/b"))).unwrap();
        choose(&file, "claude-code", Some(&model("opus"))).unwrap();
        assert_eq!(chosen(&file)["pi"], model("a/b"));
        choose(&file, "pi", None).unwrap();
        let left = BTreeMap::from([("claude-code".to_owned(), model("opus"))]);
        assert_eq!(chosen(&file), left);
        // Whoever wrote that, it goes nowhere.
        choose(&file, "pi", Some(&model("--yolo"))).unwrap();
        assert_eq!(chosen(&file), left);
        fs::write(&file, "nonsense").unwrap();
        assert!(chosen(&file).is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_models_name_is_one_harmless_word() {
        for name in [
            "opus",
            "opus[1m]",
            "openrouter/qwen/qwen3:free",
            "~a/b@c#high",
        ] {
            assert!(is_model(name), "{name:?}");
        }
        let long = "a".repeat(201);
        for name in [
            "",
            "-m",
            "--yolo",
            "a b",
            " a",
            "a\n",
            "a\0",
            "\u{202e}a",
            &long,
        ] {
            assert!(!is_model(name), "{name:?}");
        }
    }

    #[test]
    fn a_task_is_handed_over_once_and_word_for_word() {
        let root = folder("handed");
        let handed = Handed {
            agent: "claude-code".into(),
            own: true,
            folder: root.join("a folder"),
            aim: None,
            skill: None,
            model: None,
            task: "--say \"$(id)\" `id` 'x'; \n\tÄ 日本".into(),
            desktop: None,
        };
        let at = handed.write_in(&root).unwrap();
        let written = fs::read_to_string(&at).unwrap();
        let tells = ["desktop", "aim", "model"].map(|word| written.contains(word));
        assert!(!tells.contains(&true), "nothing tells of it");
        let mode = fs::metadata(&at).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let other = handed.write_in(&root).unwrap();
        assert_ne!(at, other);
        assert_eq!(Handed::take(&at).unwrap(), handed);
        assert!(Handed::take(&at).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_folder_is_named_from_the_home() {
        let home = Path::new("/home/a");
        assert_eq!(short(home, home), "~");
        assert_eq!(short(Path::new("/home/a/b/c"), home), "~/b/c");
        assert_eq!(short(Path::new("/home/ab"), home), "/home/ab");
    }
}
