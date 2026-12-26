//! A person's own build of skyarch, beside the official one (docs/own-builds.md).
//!
//! The packages stay as they are. Each of their programs that runs as the person asks first of all, in
//! [`hand_over`], whether an own build is chosen, and becomes that one's program of the same name if so. So the
//! official program decides every time, at every start, and there is nothing to take away again: without the link
//! `on`, which is all that choosing makes, everything is official.
//!
//! An own build runs only
//!
//! - for the official version it was made from: after an update the official one runs until the changes are on that;
//! - in a session whose Hyprland was told of it as it started, since only then may it see the screen.
//!
//! [`source`] is where the changes are made, [`build`] makes a build of them, and [`features`] is which of them are on.

pub mod build;
pub mod features;
pub mod source;
mod wish;

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub use wish::Wish;

/// The event of Hyprland's by which the shell hears that another version was chosen, the own one or the official. What
/// is so it reads itself ([`Places::runs`]).
pub const CHOSEN: &str = "skyarch-own chosen";

/// Where the packages have their programs.
const INSTALLED: &str = "/usr/bin";
/// Which source the installed packages were built from, as the package says.
const OFFICIAL: &str = "/usr/share/skyarch/source";
/// The programs that become an own build's, all run by the person. Not `skyarch-idle`, which locks the screen, nor
/// anything that runs as root.
pub const PROGRAMS: [&str; 5] = [
    "skyarchd",
    "skyarch-shell",
    "skyarch-settings",
    "skyarch-open-link",
    "skyarch",
];
/// Those of them that systemd runs, by their units.
pub const SERVICES: [&str; 2] = ["skyarchd.service", "skyarch-shell.service"];

/// So many failures within [`LATELY`] are a build that doesn't work. systemd gives a unit up at five in ten seconds.
const FAILURES: usize = 3;
const LATELY: Duration = Duration::from_secs(120);

/// Why something didn't work, in words for the person.
pub type Result<T = ()> = std::result::Result<T, String>;

/// Where everything is.
#[derive(Debug, Clone)]
pub struct Places {
    /// `~/.local/share/skyarch/own`: the source, the builds, and which of them is chosen.
    pub own: PathBuf,
    /// `~/.cache/skyarch`: what a build is made in. May be deleted.
    cache: PathBuf,
    /// What the installed packages say of their source.
    official: PathBuf,
    /// What this session's Hyprland was told as it started: `yes` or `no` (config/hypr/skyarch.lua).
    session: Option<PathBuf>,
}

/// The source that the installed packages were built from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Official {
    /// Where Git gets it.
    pub repository: String,
    /// The commit, in full.
    pub commit: String,
    /// The packages' version.
    pub version: String,
}

/// A build, as `build.json` in its folder says.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Build {
    /// Its folder's name: the start of the last change's commit.
    pub id: String,
    /// The commit of the official version that it was made from.
    pub base: String,
    /// That version.
    pub version: String,
    /// What is different, oldest first.
    pub changes: Vec<Change>,
}

/// One change of the person's: a commit in the source.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub name: String,
    /// The feature it is a part of, if it says so (`Feature: …` at the end of the commit's message).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature: Option<String>,
    /// What it is for.
    pub why: String,
    /// What it touches that keeps the person safe, in words; mostly nothing.
    #[serde(default)]
    pub guards: Vec<String>,
}

/// What went back to the official version by itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WentBack {
    /// The build that didn't work.
    pub id: String,
    pub why: String,
}

/// What of the person's own isn't in use since an update, until it is carried over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftBehind {
    /// The version that is installed now.
    pub version: String,
    /// The names of the person's changes.
    pub changes: Vec<String>,
    /// Whether the agent has offered to have them carried over to this version.
    pub offered: bool,
}

/// Which version programs that start now are of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Runs {
    Official,
    /// This one.
    Own(Build),
    /// The official one until the person logs in again, then this one.
    AfterLogin(Build),
    /// The official one, as this one was made for another.
    Outdated(Build),
}

impl Runs {
    /// The build that is chosen, whether it runs or not.
    pub fn chosen(&self) -> Option<&Build> {
        match self {
            Runs::Official => None,
            Runs::Own(build) | Runs::AfterLogin(build) | Runs::Outdated(build) => Some(build),
        }
    }
}

impl Change {
    /// The name of the feature that it is a part of: one that names none is a feature of its own.
    pub fn feature(&self) -> &str {
        self.feature.as_deref().unwrap_or(&self.name)
    }
}

impl Build {
    /// What of the person's safety it changes, each once.
    pub fn guards(&self) -> Vec<&str> {
        let mut all: Vec<&str> = Vec::new();
        for guard in self.changes.iter().flat_map(|change| &change.guards) {
            if !all.contains(&guard.as_str()) {
                all.push(guard);
            }
        }
        all
    }

    /// `2 changes of yours`.
    pub fn count(&self) -> String {
        match self.changes.len() {
            1 => "1 change of yours".into(),
            n => format!("{n} changes of yours"),
        }
    }
}

impl Places {
    /// The person's; `None` without a home folder.
    pub fn user() -> Option<Places> {
        let absolute = |name| {
            let path = PathBuf::from(env::var_os(name)?);
            path.is_absolute().then_some(path)
        };
        let data =
            absolute("XDG_DATA_HOME").or_else(|| Some(absolute("HOME")?.join(".local/share")))?;
        let cache =
            absolute("XDG_CACHE_HOME").or_else(|| Some(absolute("HOME")?.join(".cache")))?;
        let session = absolute("XDG_RUNTIME_DIR")
            .zip(env::var_os("HYPRLAND_INSTANCE_SIGNATURE"))
            .map(|(runtime, signature)| runtime.join("hypr").join(signature).join("skyarch-own"));
        Some(Places {
            own: data.join("skyarch/own"),
            cache: cache.join("skyarch"),
            official: OFFICIAL.into(),
            session,
        })
    }

    /// Places of a test's own, all in `folder`.
    #[doc(hidden)]
    pub fn made_up(folder: &Path) -> Places {
        Places {
            own: folder.join("own"),
            cache: folder.join("cache"),
            official: folder.join("official"),
            session: Some(folder.join("session")),
        }
    }

    pub fn source(&self) -> PathBuf {
        self.own.join("source")
    }

    /// A build's folder; `None` for what can't be the name of one.
    pub fn build(&self, id: &str) -> Option<PathBuf> {
        let named = !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit());
        named.then(|| self.own.join("builds").join(id))
    }

    fn on(&self) -> PathBuf {
        self.own.join("on")
    }

    fn went_back_file(&self) -> PathBuf {
        self.own.join("went-back.json")
    }

    fn failures(&self) -> PathBuf {
        self.own.join("failures")
    }

    fn offered_file(&self) -> PathBuf {
        self.own.join("offered")
    }

    /// What the installed version lacks since an update: the chosen build was made for another, and none for this one.
    pub fn left_behind(&self) -> Option<LeftBehind> {
        let Runs::Outdated(build) = self.runs() else {
            return None;
        };
        let official = self.official().ok()?;
        if self.ready().is_some() {
            return None;
        }
        let offered = fs::read_to_string(self.offered_file()).unwrap_or_default();
        Some(LeftBehind {
            version: official.version,
            changes: build.changes.into_iter().map(|c| c.name).collect(),
            offered: offered.trim() == official.commit,
        })
    }

    /// The person was offered to have that carried over to the installed version.
    pub fn note_offered(&self) -> Result {
        let commit = self.official()?.commit;
        fs::write(self.offered_file(), commit).map_err(|e| format!("can't note the offer: {e}"))
    }

    /// What the installed packages were built from. Not every build of them says it.
    pub fn official(&self) -> Result<Official> {
        let text = fs::read_to_string(&self.official).map_err(|e| {
            format!(
                "the installed skyarch doesn't say what it was built from: {}: {e}",
                self.official.display()
            )
        })?;
        let mut official = Official::default();
        for (key, value) in text.lines().filter_map(|line| line.split_once(' ')) {
            match key {
                "repository" => official.repository = value.into(),
                "commit" => official.commit = value.into(),
                "version" => official.version = value.into(),
                _ => {}
            }
        }
        let full =
            official.commit.len() >= 40 && official.commit.bytes().all(|b| b.is_ascii_hexdigit());
        if !full || official.repository.is_empty() {
            return Err(format!("{} isn't understood", self.official.display()));
        }
        Ok(official)
    }

    /// What `build.json` says of a build.
    pub fn read(&self, id: &str) -> Result<Build> {
        let folder = self
            .build(id)
            .ok_or_else(|| format!("{id:?} is no build"))?;
        let bytes = fs::read(folder.join("build.json"))
            .map_err(|e| format!("there is no build {id}: {e}"))?;
        let build: Build =
            serde_json::from_slice(&bytes).map_err(|e| format!("build {id} can't be read: {e}"))?;
        if build.id != id {
            return Err(format!("build {id} says that it is {:?}", build.id));
        }
        Ok(build)
    }

    /// The builds there are, the latest first.
    pub fn builds(&self) -> Vec<Build> {
        let entries = fs::read_dir(self.own.join("builds")).into_iter().flatten();
        let mut all: Vec<_> = entries
            .flatten()
            .filter_map(|entry| {
                let made = entry
                    .path()
                    .join("build.json")
                    .metadata()
                    .ok()?
                    .modified()
                    .ok()?;
                Some((made, self.read(entry.file_name().to_str()?).ok()?))
            })
            .collect();
        all.sort_by_key(|(made, _)| std::cmp::Reverse(*made));
        all.into_iter().map(|(_, build)| build).collect()
    }

    /// The latest build that is for the installed version.
    pub fn ready(&self) -> Option<Build> {
        let official = self.official().ok()?;
        self.builds()
            .into_iter()
            .find(|build| build.base == official.commit)
    }

    /// Which version a program that starts now is of.
    pub fn runs(&self) -> Runs {
        let chosen = fs::read_link(self.on())
            .ok()
            .and_then(|to| self.read(to.file_name()?.to_str()?).ok());
        let Some(build) = chosen else {
            return Runs::Official;
        };
        if self.official().map(|official| official.commit).as_ref() != Ok(&build.base) {
            Runs::Outdated(build)
        } else if !self.session_knows() {
            Runs::AfterLogin(build)
        } else {
            Runs::Own(build)
        }
    }

    /// Whether this session's Hyprland lets own builds see the screen.
    pub fn session_knows(&self) -> bool {
        let said = self
            .session
            .as_ref()
            .and_then(|s| fs::read_to_string(s).ok());
        said.is_some_and(|said| said.trim() == "yes")
    }

    /// Has programs that start from now on be of build `id`. Whoever calls this has asked the person.
    pub fn choose(&self, id: &str) -> Result {
        self.read(id)?;
        let _ = fs::remove_file(self.went_back_file());
        let _ = fs::remove_file(self.failures());
        let new = self.own.join("on.new");
        let _ = fs::remove_file(&new);
        symlink(Path::new("builds").join(id), &new)
            .and_then(|()| fs::rename(&new, self.on()))
            .map_err(|e| format!("can't choose build {id}: {e}"))
    }

    /// Has programs that start from now on be official; whether an own build was chosen. It only takes a link away,
    /// which works on a full disk too.
    pub fn choose_official(&self) -> Result<bool> {
        match fs::remove_file(self.on()) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(format!("can't take {} away: {e}", self.on().display())),
        }
    }

    /// As [`Places::choose_official`], because `build` doesn't work.
    pub fn go_back(&self, build: &Build, why: &str) -> Result {
        self.choose_official()?;
        let went = WentBack {
            id: build.id.clone(),
            why: why.into(),
        };
        let text = serde_json::to_vec_pretty(&went).expect("it serializes");
        fs::write(self.went_back_file(), text)
            .map_err(|e| format!("can't keep why it went back: {e}"))
    }

    /// What went back by itself, until a build is chosen again.
    pub fn went_back(&self) -> Option<WentBack> {
        let bytes = fs::read(self.went_back_file()).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// One of the services of the own build failed, `now` since the computer was started: whether that was once too
    /// often.
    pub fn failed(&self, now: Duration) -> bool {
        let file = self.failures();
        let text = fs::read_to_string(&file).unwrap_or_default();
        let mut lately: Vec<u64> = text
            .lines()
            .filter_map(|line| line.parse().ok())
            // Those of the time before a restart of the computer are later than now.
            .filter(|then| (then..=&(then + LATELY.as_secs())).contains(&&now.as_secs()))
            .collect();
        lately.push(now.as_secs());
        let lines: Vec<String> = lately.iter().map(u64::to_string).collect();
        // Where they can't be counted, one is too often.
        fs::write(&file, lines.join("\n")).is_err() || lately.len() >= FAILURES
    }
}

/// Time since the computer was started, asleep or not.
pub fn uptime() -> Duration {
    let text = fs::read_to_string("/proc/uptime").unwrap_or_default();
    let seconds = text.split('.').next().and_then(|s| s.parse().ok());
    Duration::from_secs(seconds.unwrap_or_default())
}

/// The first thing that `program` does: where it is the installed one and an own build runs, it becomes that one's.
/// Returns where it goes on as it is.
pub fn hand_over(program: &str) {
    let installed = Path::new(INSTALLED).join(program);
    if env::current_exe().ok() != Some(installed) {
        return;
    }
    let Some((places, build)) = Places::user().and_then(|places| match places.runs() {
        Runs::Own(build) => Some((places, build)),
        _ => None,
    }) else {
        return;
    };
    let Some(folder) = places.build(&build.id) else {
        return;
    };
    let mut command = Command::new(folder.join("bin").join(program));
    command.args(env::args_os().skip(1));
    // Settings that a change adds. GLib ends a program that asks for one it doesn't know.
    let schemas = folder.join("schemas");
    if schemas.join("gschemas.compiled").is_file() {
        command.env(
            "GSETTINGS_SCHEMA_DIR",
            with_first(&schemas, env::var_os("GSETTINGS_SCHEMA_DIR").as_deref()),
        );
    }
    let error = command.exec();
    eprintln!(
        "{program}: the own build {} doesn't start, so this is the official one: {error}",
        build.id
    );
}

/// `first`, then the folders of `list` that aren't it.
fn with_first(first: &Path, list: Option<&OsStr>) -> std::ffi::OsString {
    let rest = list.map(|list| env::split_paths(list).collect::<Vec<_>>());
    let rest = rest.into_iter().flatten().filter(|path| path != first);
    env::join_paths([first.to_owned()].into_iter().chain(rest)).unwrap_or_else(|_| first.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "1111111111111111111111111111111111111111";
    const NEXT: &str = "2222222222222222222222222222222222222222";

    fn installed(folder: &Path, commit: &str) {
        let text =
            format!("repository https://example.com/skyarch.git\ncommit {commit}\nversion 1.0\n");
        fs::write(folder.join("official"), text).unwrap();
    }

    #[test]
    fn what_a_release_says_of_its_source_is_understood() {
        let folder = tempfile::tempdir().unwrap();
        let places = Places::made_up(folder.path());
        // As packaging/arch/skyarch-git writes it.
        let text = format!(
            "repository https://github.com/lutrarutra/skyarch.git\ncommit {BASE}\nversion 0.0.1.r1500.g0123abc\n"
        );
        fs::write(folder.path().join("official"), text).unwrap();
        let official = places.official().unwrap();
        assert_eq!(
            official.repository,
            "https://github.com/lutrarutra/skyarch.git"
        );
        assert_eq!(official.commit, BASE);
        assert_eq!(official.version, "0.0.1.r1500.g0123abc");
    }

    fn built(places: &Places, id: &str) -> Build {
        let build = Build {
            id: id.into(),
            base: BASE.into(),
            version: "1.0".into(),
            changes: vec![Change::default()],
        };
        let folder = places.build(id).unwrap();
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("build.json"),
            serde_json::to_vec(&build).unwrap(),
        )
        .unwrap();
        build
    }

    #[test]
    fn an_own_build_runs_only_when_chosen_for_its_version_and_known_to_the_session() {
        let folder = tempfile::tempdir().unwrap();
        let places = Places::made_up(folder.path());
        assert_eq!(places.runs(), Runs::Official);
        installed(folder.path(), BASE);
        let build = built(&places, "abc123");
        assert_eq!(places.runs(), Runs::Official, "being there isn't enough");
        assert_eq!(places.ready(), Some(build.clone()));
        places.choose("abc123").unwrap();
        assert_eq!(places.runs(), Runs::AfterLogin(build.clone()));
        fs::write(folder.path().join("session"), "no\n").unwrap();
        assert_eq!(places.runs(), Runs::AfterLogin(build.clone()));
        fs::write(folder.path().join("session"), "yes\n").unwrap();
        assert_eq!(places.runs(), Runs::Own(build.clone()));
        assert_eq!(places.left_behind(), None);
        // An update: the official one at once.
        installed(folder.path(), NEXT);
        assert_eq!(places.runs(), Runs::Outdated(build.clone()));
        assert_eq!(places.ready(), None);
        // Which is offered to be put right once for each version.
        assert!(!places.left_behind().unwrap().offered);
        places.note_offered().unwrap();
        assert!(places.left_behind().unwrap().offered);
        installed(folder.path(), &NEXT.replace('2', "3"));
        assert!(!places.left_behind().unwrap().offered);
        fs::remove_file(folder.path().join("official")).unwrap();
        assert_eq!(places.runs(), Runs::Outdated(build));
        installed(folder.path(), BASE);
        assert!(places.choose_official().unwrap());
        assert_eq!(places.runs(), Runs::Official);
        assert!(!places.choose_official().unwrap());
        // A build that was deleted, or one that can't be.
        places.choose("abc123").unwrap();
        fs::remove_dir_all(places.build("abc123").unwrap()).unwrap();
        assert_eq!(places.runs(), Runs::Official);
        for no in ["", "../x", "abc123", "on"] {
            assert!(places.choose(no).is_err(), "{no}");
        }
    }

    #[test]
    fn it_goes_back_after_three_failures_in_two_minutes() {
        let folder = tempfile::tempdir().unwrap();
        let places = Places::made_up(folder.path());
        installed(folder.path(), BASE);
        let build = built(&places, "abc123");
        places.choose("abc123").unwrap();
        let at = Duration::from_secs;
        assert!(!places.failed(at(1000)));
        assert!(!places.failed(at(1001)));
        // Long after, those don't count, nor do they after a restart of the computer.
        assert!(!places.failed(at(1200)));
        assert!(!places.failed(at(5)));
        assert!(!places.failed(at(6)));
        assert!(places.failed(at(125)));
        places.go_back(&build, "it broke").unwrap();
        assert_eq!(places.runs(), Runs::Official);
        assert_eq!(places.went_back().unwrap().why, "it broke");
        // Chosen again, it starts anew.
        places.choose("abc123").unwrap();
        assert_eq!(places.went_back(), None);
        assert!(!places.failed(at(126)));
    }

    #[test]
    fn what_it_was_built_from_has_to_be_whole() {
        let folder = tempfile::tempdir().unwrap();
        let places = Places::made_up(folder.path());
        assert!(places.official().is_err());
        installed(folder.path(), BASE);
        assert_eq!(places.official().unwrap().commit, BASE);
        installed(folder.path(), "1111111");
        assert!(places.official().is_err());
    }

    #[test]
    fn its_settings_come_first() {
        let first = Path::new("/own/schemas");
        assert_eq!(with_first(first, None), "/own/schemas");
        assert_eq!(
            with_first(first, Some("/a:/own/schemas".as_ref())),
            "/own/schemas:/a"
        );
    }
}
