//! The person's features: what their developer agent built into their own version of skyarch, and which of it is on.
//!
//! All of it stays in the source, also what is off. A build leaves that out ([`Source::without`]), so switching never
//! touches the source, and what is off goes along through updates and can come back. Which are off is kept by their
//! names (`features.json`), as each update makes other commits of them.

use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustix::fs::{FlockOperation, flock};
use serde::{Deserialize, Serialize};

use crate::source::Source;
use crate::{Build, Change, Places, Result, Runs, build};

/// Something the person had made for them: one change or several.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Feature {
    pub name: String,
    /// What it does, in a sentence.
    pub what: String,
    /// What it touches that keeps the person safe, in words; mostly nothing.
    pub guards: Vec<String>,
    /// It is to be in their version.
    pub on: bool,
    /// It is in the version that programs starting now are of.
    pub runs: bool,
    /// A version with it is being built.
    pub building: bool,
    /// Something of it was set aside, as it doesn't fit the installed skyarch.
    pub set_aside: bool,
    /// Nothing of it is in the source but what was set aside or lost, so it can't be switched.
    pub fixed: bool,
}

/// How the version with exactly the features that are on stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stands {
    /// It is in use. Where nothing is on that is the official one.
    InUse,
    /// It will be when the person logs in again.
    AfterLogin,
    /// It is built.
    Ready,
    /// It has to be built.
    ToBuild,
    /// Nothing is on, and another one than the official is in use.
    Official,
    /// There can't be such a version.
    Clash(Clash),
    /// skyarch was updated, and the features aren't on the new version.
    Updated,
    /// The source is gone.
    NoSource,
}

/// A feature that is on and doesn't go without some that are off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clash {
    pub feature: String,
    pub needs: Vec<String>,
}

impl Clash {
    pub fn words(&self) -> String {
        let (needs, it) = (quoted(&self.needs), self.needs.len() == 1);
        format!(
            "“{}” builds on {needs}, so it can't be used without {}",
            self.feature,
            if it { "it" } else { "them" }
        )
    }
}

/// `“A”, “B” and “C”`.
pub fn quoted(names: &[String]) -> String {
    let names: Vec<String> = names.iter().map(|name| format!("“{name}”")).collect();
    match names.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, before)) => format!("{} and {last}", before.join(", ")),
        None => String::new(),
    }
}

/// All there is to say of the person's features.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Look {
    pub features: Vec<Feature>,
    pub stands: Stands,
    /// A version is being built since then.
    pub building: Option<SystemTime>,
    /// Why the last try to switch came to nothing.
    pub failed: Option<String>,
    /// Why the version with these features was left, if it didn't work.
    pub went_back: Option<String>,
    /// A change is being worked on, and isn't in any version yet.
    pub unfinished: bool,
}

/// Which features are off.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    off: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Failed {
    why: String,
}

/// Whether two names are of the same feature: a developer agent may write one with a capital once and once without.
fn same(one: &str, other: &str) -> bool {
    one.to_lowercase() == other.to_lowercase()
}

pub(crate) fn has(names: &[String], name: &str) -> bool {
    names.iter().any(|one| same(one, name))
}

pub(crate) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The first sentence of `why`.
fn sentence(why: &str) -> String {
    let first = one_line(why.split("\n\n").next().unwrap_or_default());
    match first.find(". ") {
        Some(end) => first[..=end].to_owned(),
        None => first,
    }
}

/// The features that `changes` make, in their order.
fn of(changes: Vec<Change>) -> Vec<Feature> {
    let mut all: Vec<Feature> = Vec::new();
    for change in changes {
        let name = change.feature();
        let at = all.iter().position(|feature| same(&feature.name, name));
        let at = at.unwrap_or_else(|| {
            all.push(Feature {
                name: name.to_owned(),
                what: sentence(&change.why),
                ..Feature::default()
            });
            all.len() - 1
        });
        let feature = &mut all[at];
        for guard in change.guards {
            if !feature.guards.contains(&guard) {
                feature.guards.push(guard);
            }
        }
    }
    all
}

/// `off` after `switches`, each a feature's name and whether it is to be on.
fn switched(mut off: Vec<String>, switches: &[(String, bool)]) -> Vec<String> {
    for (name, on) in switches {
        off.retain(|one| !same(one, name));
        if !on {
            off.push(name.clone());
        }
    }
    off
}

impl Places {
    /// The features that are off, by their names.
    pub fn off(&self) -> Result<Vec<String>> {
        let file = self.own.join("features.json");
        let bytes = match fs::read(&file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(format!("{}: {e}", file.display())),
        };
        let kept: Kept = serde_json::from_slice(&bytes)
            .map_err(|e| format!("{} isn't understood: {e}", file.display()))?;
        Ok(kept.off)
    }

    /// Keeps which are off, and forgets why it failed before.
    pub fn keep_off(&self, off: Vec<String>) -> Result {
        let (file, new) = ["features.json", "features.new"]
            .map(|name| self.own.join(name))
            .into();
        let text = serde_json::to_vec_pretty(&Kept { off }).expect("it serializes");
        fs::write(&new, text)
            .and_then(|()| fs::rename(&new, &file))
            .map_err(|e| format!("can't keep which features are off: {e}"))?;
        let _ = fs::remove_file(self.not_built_file());
        Ok(())
    }

    fn not_built_file(&self) -> std::path::PathBuf {
        self.own.join("not-built.json")
    }

    /// Keeps why a version couldn't be built, for the person to see.
    pub fn note_not_built(&self, why: &str) {
        let text = serde_json::to_vec_pretty(&Failed { why: why.into() }).expect("it serializes");
        if let Err(e) = fs::write(self.not_built_file(), text) {
            eprintln!("skyarch: can't keep why it wasn't built: {e}");
        }
    }

    fn not_built(&self) -> Option<String> {
        let bytes = fs::read(self.not_built_file()).ok()?;
        Some(serde_json::from_slice::<Failed>(&bytes).ok()?.why)
    }
}

/// Which features are off once `switches` are done, and the commit of that version. Each has to be one there is.
pub fn choose(
    places: &Places,
    source: &Source,
    switches: &[(String, bool)],
) -> Result<(Vec<String>, String)> {
    let there: Vec<String> = of(source.changes()?).into_iter().map(|f| f.name).collect();
    if let Some((name, _)) = switches.iter().find(|(name, _)| !has(&there, name)) {
        return Err(format!(
            "there is no feature “{name}”. There are: {}",
            quoted(&there)
        ));
    }
    let mut off = switched(places.off()?, switches);
    // As the features write themselves.
    for name in &mut off {
        if let Some(one) = there.iter().find(|one| same(one, name)) {
            one.clone_into(name);
        }
    }
    let waiting = source.waiting();
    // One that is gone for good isn't to turn off another of that name, some day.
    off.retain(|name| has(&there, name) || waiting.iter().any(|(_, c)| same(c.feature(), name)));
    let commit = source.without(&off)?.map_err(|clash| clash.words())?;
    Ok((off, commit))
}

/// How things stand, as if the person had done `switches` already.
pub fn look(places: &Places, switches: &[(String, bool)]) -> Result<Look> {
    let runs = places.runs();
    let building = Making::now(places);
    let mut look = Look {
        features: Vec::new(),
        stands: Stands::InUse,
        building: building
            .as_ref()
            .map(|made| UNIX_EPOCH + Duration::from_secs(made.since)),
        failed: places.not_built().filter(|_| building.is_none()),
        went_back: None,
        unfinished: false,
    };
    let Ok(source) = Source::open(places) else {
        if let Some(build) = runs.chosen() {
            look.stands = Stands::NoSource;
            look.features = of(build.changes.clone());
            for feature in &mut look.features {
                (feature.on, feature.fixed) = (true, true);
                feature.runs = matches!(runs, Runs::Own(_));
            }
        }
        return Ok(look);
    };
    let official = places.official()?;
    let off = switched(places.off()?, switches);
    look.unfinished = source.unfinished();
    look.features = of(source.changes()?);
    let any = !look.features.is_empty();
    for (_, change) in source.waiting() {
        let name = change.feature().to_owned();
        match look.features.iter_mut().find(|f| same(&f.name, &name)) {
            Some(feature) => feature.set_aside = true,
            None => {
                let mut feature = of(vec![change]).remove(0);
                (feature.set_aside, feature.fixed) = (true, true);
                look.features.push(feature);
            }
        }
    }
    let running: Vec<String> = match &runs {
        Runs::Own(build) => names(build),
        _ => Vec::new(),
    };
    for feature in &mut look.features {
        feature.on = !feature.fixed && !has(&off, &feature.name);
        feature.runs = has(&running, &feature.name);
        feature.building = building
            .as_ref()
            .is_some_and(|made| has(&made.features, &feature.name));
    }
    if source.base()? != official.commit {
        // Without a change the source follows by itself (Source::ready).
        if any {
            look.stands = Stands::Updated;
        }
        return Ok(look);
    }
    let commit = match source.without(&off)? {
        Ok(commit) => commit,
        Err(clash) => {
            look.stands = Stands::Clash(clash);
            return Ok(look);
        }
    };
    let id = build::id(&commit);
    let went = places.went_back().filter(|went| went.id == id);
    look.went_back = went.map(|went| went.why);
    look.stands = match runs {
        Runs::Official | Runs::Outdated(_) if commit == official.commit => Stands::InUse,
        _ if commit == official.commit => Stands::Official,
        Runs::Own(build) if build.id == id => Stands::InUse,
        Runs::AfterLogin(build) if build.id == id => Stands::AfterLogin,
        _ if places.read(&id).is_ok() => Stands::Ready,
        _ => Stands::ToBuild,
    };
    Ok(look)
}

/// The features that `now` has and `before` didn't, and those that only `before` had. Without `before` all are new.
pub fn switched_between(before: Option<&Build>, now: &Build) -> (Vec<String>, Vec<String>) {
    let (before, now) = (before.map(names).unwrap_or_default(), names(now));
    let only = |some: &[String], others: &[String]| -> Vec<String> {
        let only = some.iter().filter(|name| !has(others, name));
        only.cloned().collect()
    };
    (only(&now, &before), only(&before, &now))
}

/// The names of the features that `build` has.
fn names(build: &Build) -> Vec<String> {
    let features = of(build.changes.clone()).into_iter();
    features.map(|feature| feature.name).collect()
}

/// A build that is being made: only one at a time. It is written down for as long as this is kept, in a file that is
/// locked meanwhile, so that one that broke off isn't taken for one that goes on.
#[derive(Debug)]
pub(crate) struct Making(File);

#[derive(Debug, Serialize, Deserialize)]
struct Made {
    /// Seconds since 1970.
    since: u64,
    features: Vec<String>,
}

impl Making {
    pub(crate) fn begin(places: &Places, build: &Build) -> Result<Making> {
        let failed = |e: std::io::Error| format!("can't note that it is being built: {e}");
        let mut options = File::options();
        let options = options.read(true).write(true).create(true).truncate(false);
        let mut file = options.open(Making::file(places)).map_err(failed)?;
        // Whoever looks holds it for a moment too.
        let locked = (0..20).any(|again| {
            if again > 0 {
                thread::sleep(Duration::from_millis(50));
            }
            flock(&file, FlockOperation::NonBlockingLockExclusive).is_ok()
        });
        if !locked {
            return Err(
                "another version is being built already: wait until that is done".to_owned(),
            );
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let made = Made {
            since: now.unwrap_or_default().as_secs(),
            features: names(build),
        };
        let text = serde_json::to_vec(&made).expect("it serializes");
        file.set_len(0)
            .and_then(|()| file.write_all(&text))
            .map_err(failed)?;
        let _ = fs::remove_file(places.not_built_file());
        Ok(Making(file))
    }

    fn file(places: &Places) -> std::path::PathBuf {
        places.own.join("building.json")
    }

    fn now(places: &Places) -> Option<Made> {
        let mut file = File::open(Making::file(places)).ok()?;
        if flock(&file, FlockOperation::NonBlockingLockShared).is_ok() {
            return None;
        }
        let mut text = String::new();
        file.read_to_string(&mut text).ok()?;
        // Read just before it is written.
        Some(serde_json::from_str(&text).unwrap_or(Made {
            since: UNIX_EPOCH.elapsed().unwrap_or_default().as_secs(),
            features: Vec::new(),
        }))
    }
}

impl Drop for Making {
    fn drop(&mut self) {
        let _ = self.0.set_len(0);
        // Closing alone may not free it yet: a program that another thread is just starting has the file too, until it
        // runs. It is closed right after, so those who watch it hear of both.
        let _ = flock(&self.0, FlockOperation::Unlock);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::tests::{Two, change};
    use crate::{Official, SERVICES};

    fn official(two: &Two) -> Official {
        let official = two.release();
        let text = format!(
            "repository {}\ncommit {}\nversion {}\n",
            official.repository, official.commit, official.version
        );
        fs::write(two.folder.path().join("official"), text).unwrap();
        fs::write(two.folder.path().join("session"), "yes").unwrap();
        official
    }

    /// As if it had been built.
    fn built(two: &Two, source: &Source, commit: &str) -> String {
        let build = Build {
            id: build::id(commit),
            base: source.base().unwrap(),
            version: "1".into(),
            changes: source.changes_in(commit).unwrap(),
        };
        let folder = two.places.build(&build.id).unwrap();
        fs::create_dir_all(&folder).unwrap();
        let text = serde_json::to_vec(&build).unwrap();
        fs::write(folder.join("build.json"), text).unwrap();
        build.id
    }

    fn off(name: &str) -> Vec<(String, bool)> {
        vec![(name.to_owned(), false)]
    }

    #[test]
    fn a_feature_that_is_off_is_remembered_also_after_an_update() {
        let two = Two::new();
        assert_eq!(look(&two.places, &[]).unwrap().features, []);
        let first = official(&two);
        let source = Source::get(&two.places, &first).unwrap();
        assert_eq!(look(&two.places, &[]).unwrap().stands, Stands::InUse);
        change(&two, &source, "one", "1", "The first", "Numbers");
        change(&two, &source, "nine", "9", "The ninth", "");
        change(&two, &source, "two", "2", "The second", "numbers");
        let now = |switches: &[(String, bool)]| look(&two.places, switches).unwrap();
        assert_eq!(now(&[]).stands, Stands::ToBuild);
        let all = built(&two, &source, &source.head().unwrap());
        assert_eq!(now(&[]).stands, Stands::Ready);
        two.places.choose(&all).unwrap();
        let look = now(&[]);
        assert_eq!(look.stands, Stands::InUse);
        assert_eq!(look.features.len(), 2);
        assert_eq!(look.features[0].name, "Numbers");
        assert_eq!(look.features[0].what, "So that 1 is there.");
        assert!(look.features.iter().all(|f| f.on && f.runs && !f.building));

        // Only looked at, then done.
        assert_eq!(now(&off("Numbers")).stands, Stands::ToBuild);
        assert!(two.places.off().unwrap().is_empty());
        assert!(choose(&two.places, &source, &off("Letters")).is_err());
        let (names, commit) = choose(&two.places, &source, &off("numbers")).unwrap();
        assert_eq!(names, ["Numbers"]);
        two.places.keep_off(names).unwrap();
        let fewer = built(&two, &source, &commit);
        let look = now(&[]);
        assert_eq!(look.stands, Stands::Ready);
        assert!(!look.features[0].on && look.features[0].runs);
        two.places.choose(&fewer).unwrap();
        assert_eq!(now(&[]).stands, Stands::InUse);
        assert!(!now(&[]).features[0].runs);
        // Back on, that version is there already.
        assert_eq!(now(&[("Numbers".into(), true)]).stands, Stands::Ready);
        assert_eq!(now(&off("The ninth")).stands, Stands::Official);

        two.write(&two.official, "policy", "ask twice\n");
        let second = official(&two);
        assert_eq!(now(&[]).stands, Stands::Updated);
        source.update(&second).unwrap();
        let look = now(&[]);
        assert_eq!(look.stands, Stands::ToBuild);
        assert!(!look.features[0].on && look.features[1].on);
        two.places.choose_official().unwrap();
        assert_eq!(now(&off("The ninth")).stands, Stands::InUse);

        // Without the source what runs is still said.
        two.places.choose(&fewer).unwrap();
        fs::remove_dir_all(source.folder()).unwrap();
        let look = now(&[]);
        assert_eq!(look.stands, Stands::NoSource);
        assert!(look.features.len() == 1 && look.features[0].fixed);
    }

    #[test]
    fn one_that_was_set_aside_is_still_listed() {
        let two = Two::new();
        let first = official(&two);
        let source = Source::get(&two.places, &first).unwrap();
        change(&two, &source, "one", "1", "The first", "");
        change(&two, &source, "five", "5", "The fifth", "");
        let bar = crate::source::tests::BAR.replace("five", "V");
        two.write(&two.official, "bar", &bar);
        let second = official(&two);
        assert!(source.update(&second).unwrap().stuck.is_some());
        source.set_aside(&second).unwrap();
        let look = look(&two.places, &[]).unwrap();
        let there = look
            .features
            .iter()
            .map(|f| (f.name.as_str(), f.on, f.fixed));
        let there: Vec<_> = there.collect();
        assert_eq!(
            there,
            [("The first", true, false), ("The fifth", false, true)]
        );
    }

    #[test]
    fn a_build_is_seen_for_as_long_as_it_goes_on() {
        let two = Two::new();
        let first = official(&two);
        let source = Source::get(&two.places, &first).unwrap();
        change(&two, &source, "one", "1", "The first", "");
        two.places.note_not_built("It can't.");
        let now = || look(&two.places, &[]).unwrap();
        assert_eq!(now().failed.as_deref(), Some("It can't."));
        let build = Build {
            changes: source.changes().unwrap(),
            ..Build::default()
        };
        let making = Making::begin(&two.places, &build).unwrap();
        assert!(now().features[0].building);
        assert!(now().building.unwrap().elapsed().unwrap().as_secs() < 60);
        assert_eq!(now().failed, None);
        assert!(Making::begin(&two.places, &build).is_err());
        drop(making);
        assert_eq!(now().building, None);
        assert!(!now().features[0].building);
    }

    /// With the real cargo and programs of a line each: what is built is what was chosen, and nothing that lies about.
    #[test]
    fn a_build_has_the_features_that_are_on() {
        let two = Two::new();
        let programs = [
            "skyarch-shell",
            "skyarch-settings",
            "skyarch",
            "skyarch-flatpak",
        ];
        let all = programs.iter().map(|&name| (name, name));
        let all = all.chain([("skyarchd", SERVICES[0].trim_end_matches(".service"))]);
        for (package, program) in all.chain([("skyarch-links", "skyarch-open-link")]) {
            let folder = two.official.folder().join("crates").join(package);
            fs::create_dir_all(folder.join("src")).unwrap();
            let speech = if package == "skyarchd" {
                "speech = []"
            } else {
                ""
            };
            let toml = format!(
                "[package]\nname = \"{package}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[[bin]]\nname = \
                 \"{program}\"\npath = \"src/main.rs\"\n[features]\n{speech}\n"
            );
            fs::write(folder.join("Cargo.toml"), toml).unwrap();
            let main = "fn main() { print!(\"{}\", include_str!(\"../../../bar\")); }\n";
            fs::write(folder.join("src/main.rs"), main).unwrap();
        }
        let workspace = "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\n";
        two.write(&two.official, "Cargo.toml", workspace);
        fs::create_dir_all(two.official.folder().join("config/glib-2.0")).unwrap();
        two.write(&two.official, "config/glib-2.0/none.txt", "");
        let lock = std::process::Command::new("cargo")
            .args(["generate-lockfile", "--offline", "--quiet"])
            .current_dir(two.official.folder())
            .status();
        assert!(lock.unwrap().success());
        let first = official(&two);
        let source = Source::get(&two.places, &first).unwrap();
        change(&two, &source, "one", "1", "The first", "");
        change(&two, &source, "nine", "9", "The ninth", "");
        // Not committed, so in none.
        two.write(&source, "bar", "not done\n");
        let says = |build: &Build| {
            let folder = two.places.build(&build.id).unwrap();
            let out = std::process::Command::new(folder.join("bin/skyarch")).output();
            String::from_utf8(out.unwrap().stdout).unwrap()
        };
        let made = |off: &[&str]| {
            let off: Vec<String> = off.iter().map(|&name| name.into()).collect();
            build::build(&two.places, &source, &off).unwrap()
        };
        let both = made(&[]);
        assert!(says(&both).starts_with("1\n") && says(&both).ends_with("9\n"));
        let one = made(&["The ninth"]);
        assert!(says(&one).starts_with("1\n") && says(&one).ends_with("nine\n"));
        let other = made(&["The first"]);
        assert!(says(&other).starts_with("one\n") && says(&other).ends_with("9\n"));
        // Again: the same one, which is the latest then.
        assert_eq!(made(&["The ninth"]), one);
        assert_eq!(two.places.builds()[0], one);
        let patches = two.places.build(&one.id).unwrap().join("patches");
        assert_eq!(fs::read_dir(patches).unwrap().count(), 1);
        let none = ["The first", "The ninth"].map(str::to_owned);
        assert!(build::build(&two.places, &source, &none).is_err());
    }
}
