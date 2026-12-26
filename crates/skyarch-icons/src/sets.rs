//! The sets there are, and changing them.
//!
//! ```text
//! <data>/skyarch/icons/<set>/set.json          {"name": "Mine", "off": ["firefox"]}
//!                           /light/<key>.svg   an app's picture, or .png
//!                           /dark/<key>.svg    another one for the dark theme, if there is
//! ```
//!
//! Which icons are in a set is what is in its folders: one that comes with skyarch is its pictures and a line with its
//! name, in `/usr/share/skyarch/icon-sets`, by an ID that begins with `skyarch`. Nothing is written there. What the person
//! switches off in it or changes is in a folder of the same name among their own, which lies over it: the rest of the set
//! still comes with skyarch, and with its updates.
//!
//! A change is a file put into place whole, and `set.json` after it, which tells whoever follows the folder.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::key::Key;
use crate::picture::{Kind, Picture};

/// The set that is chosen where nobody chose one (the shell's settings schema).
pub const GLASS: &str = "skyarch-glass";
/// What the IDs of the sets that come with skyarch begin with, and of no other.
const SHIPPED: &str = "skyarch";
const ABOUT: &str = "set.json";
/// How the set is drawn, for what draws more for it. Nothing here reads it.
const STYLE: &str = "style.json";
const LONGEST_NAME: usize = 60;

fn theme(dark: bool) -> &'static str {
    if dark { "dark" } else { "light" }
}

/// Where sets are.
#[derive(Debug, Clone)]
pub struct Sets {
    own: PathBuf,
    /// The first that has a set counts.
    shipped: Vec<PathBuf>,
}

/// A set, as it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Set {
    /// Its folder's name, and what the setting says.
    pub id: String,
    pub name: String,
    /// It comes with skyarch: its name and its own pictures stay.
    pub shipped: bool,
    pub icons: BTreeMap<Key, Icon>,
    /// What the person has of it: all, or what they changed.
    pub folder: PathBuf,
    /// Its `style.json`, if it has one: the person's before the shipped.
    pub style: Option<PathBuf>,
}

/// An app's icon in a set. One of the two pictures is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Icon {
    /// Off, the app keeps its own.
    pub on: bool,
    pub light: Option<Shot>,
    /// None: the light theme's, there too.
    pub dark: Option<Shot>,
}

/// A picture's file, as it was when it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shot {
    pub path: PathBuf,
    pub kind: Kind,
    /// The person put it there: it isn't one that comes with skyarch.
    pub own: bool,
    changed: Option<SystemTime>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct About {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    name: String,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    off: BTreeSet<String>,
}

impl Icon {
    fn empty() -> Icon {
        Icon {
            on: true,
            light: None,
            dark: None,
        }
    }

    /// The picture that shows in this theme. None where the app keeps its own there: one for the dark theme alone isn't
    /// one for the light one.
    pub fn picture(&self, dark: bool) -> Option<&Shot> {
        let own = self.dark.as_ref().filter(|_| dark);
        own.or(self.light.as_ref())
    }

    /// Whether the person has a picture in it, which can be taken out.
    pub fn is_own(&self) -> bool {
        let shots = [&self.light, &self.dark].into_iter().flatten();
        shots.into_iter().any(|shot| shot.own)
    }
}

impl Set {
    /// The icons that are on.
    pub fn used(&self) -> impl Iterator<Item = (&Key, &Icon)> {
        self.icons.iter().filter(|(_, icon)| icon.on)
    }

    /// The folders that change with it, those that aren't there yet too.
    pub fn folders(&self) -> [PathBuf; 3] {
        let [light, dark] = [false, true].map(|dark| self.folder.join(theme(dark)));
        [self.folder.clone(), light, dark]
    }
}

fn file(key: &Key, kind: Kind) -> String {
    format!("{key}.{}", kind.ending())
}

impl Sets {
    /// As this session has them; None without a home folder.
    pub fn here() -> Option<Sets> {
        let own = data()?;
        let dirs = std::env::var_os("XDG_DATA_DIRS").filter(|dirs| !dirs.is_empty());
        let dirs = dirs.unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        // A build from the source puts them beside the person's.
        let all = [own.clone()]
            .into_iter()
            .chain(std::env::split_paths(&dirs));
        let all = all.filter(|dir| dir.is_absolute());
        Some(Sets {
            own: own.join("skyarch/icons"),
            shipped: all.map(|dir| dir.join("skyarch/icon-sets")).collect(),
        })
    }

    /// Elsewhere, for tests.
    pub fn at(own: PathBuf, shipped: PathBuf) -> Sets {
        Sets {
            own,
            shipped: vec![shipped],
        }
    }

    /// Where the person's are, and what they changed in the others.
    pub fn folder(&self) -> &Path {
        &self.own
    }

    /// All of them: those that come with skyarch, then the person's, each by name.
    pub fn all(&self) -> Vec<Set> {
        let mut ids: Vec<String> = Vec::new();
        for folder in self.shipped.iter().chain([&self.own]) {
            let entries = fs::read_dir(folder).into_iter().flatten().flatten();
            ids.extend(entries.filter_map(|entry| entry.file_name().into_string().ok()));
        }
        ids.sort();
        ids.dedup();
        let mut sets: Vec<Set> = ids.iter().filter_map(|id| self.find(id)).collect();
        sets.sort_by_key(|set| (!set.shipped, set.name.to_lowercase(), set.id.clone()));
        sets
    }

    /// The set of this ID, if it is there.
    pub fn find(&self, id: &str) -> Option<Set> {
        // It comes from a setting, which anybody may have written.
        Key::new(id)?;
        let read = |folder: &Path| -> Option<About> {
            serde_json::from_slice(&fs::read(folder.join(ABOUT)).ok()?).ok()
        };
        let folder = self.own.join(id);
        let shipped = id.starts_with(SHIPPED);
        let mut style = vec![folder.join(STYLE)];
        let (mut icons, name, off) = if shipped {
            let mut below = self.shipped.iter().map(|all| all.join(id));
            let (below, about) = below.find_map(|below| {
                let about = read(&below)?;
                Some((below, about))
            })?;
            style.push(below.join(STYLE));
            let mut icons = pictures(&below, false);
            for (key, mine) in pictures(&folder, true) {
                let icon = icons.entry(key).or_insert_with(Icon::empty);
                // Another picture is one for both themes: the shipped one doesn't show beside it.
                if mine.light.is_some() {
                    *icon = mine;
                } else {
                    icon.dark = mine.dark;
                }
            }
            (icons, about.name, read(&folder).unwrap_or_default().off)
        } else {
            let about = read(&folder)?;
            (pictures(&folder, true), about.name, about.off)
        };
        for (key, icon) in &mut icons {
            icon.on = !off.contains(key.as_str());
        }
        Some(Set {
            id: id.to_owned(),
            name: tidy(&name).unwrap_or_else(|| id.to_owned()),
            shipped,
            icons,
            folder,
            style: style.into_iter().find(|style| style.is_file()),
        })
    }

    /// A new one with nothing in it.
    pub fn create(&self, name: &str) -> io::Result<Set> {
        self.locked(|| self.make(name, |_| Ok(About::default())))
    }

    /// Another one like it, which is all the person's.
    pub fn copy(&self, set: &Set) -> io::Result<Set> {
        self.locked(|| {
            self.make(&format!("{} (copy)", set.name), |to| {
                for (key, icon) in &set.icons {
                    for (dark, shot) in [(false, &icon.light), (true, &icon.dark)] {
                        let Some(shot) = shot else { continue };
                        let to = to.join(theme(dark)).join(file(key, shot.kind));
                        // Written, not copied: what is in a package may be read only.
                        write(&to, &fs::read(&shot.path)?)?;
                    }
                }
                if let Some(style) = &set.style {
                    write(&to.join(STYLE), &fs::read(style)?)?;
                }
                Ok(About {
                    name: String::new(),
                    off: off(set),
                })
            })
        })
    }

    /// Gives one of the person's another name.
    pub fn rename(&self, id: &str, name: &str) -> io::Result<()> {
        let name = tidy(name).ok_or_else(|| io::Error::other("a set needs a name"))?;
        self.change(id, |set, about| {
            if set.shipped {
                let why = "a set that comes with skyarch keeps its name";
                return Err(io::Error::other(why));
            }
            about.name = name;
            Ok(())
        })
    }

    /// Puts `picture` in for `key`, on; for the dark theme alone if `dark`.
    pub fn put(&self, id: &str, key: &Key, dark: bool, picture: &Picture) -> io::Result<()> {
        self.change(id, |set, about| {
            let folder = set.folder.join(theme(dark));
            let kind = picture.kind();
            write(&folder.join(file(key, kind)), picture.bytes())?;
            for other in Kind::ALL.into_iter().filter(|other| *other != kind) {
                gone(&folder.join(file(key, other)))?;
            }
            about.off.remove(key.as_str());
            Ok(())
        })
    }

    /// Takes the person's picture out, or that for the dark theme alone if `dark`. One that comes with skyarch shows
    /// again where there is one; it can only be switched off.
    pub fn take_out(&self, id: &str, key: &Key, dark: bool) -> io::Result<()> {
        self.change(id, |set, about| {
            let themes: &[bool] = if dark { &[true] } else { &[true, false] };
            for dark in themes {
                for kind in Kind::ALL {
                    gone(&set.folder.join(theme(*dark)).join(file(key, kind)))?;
                }
            }
            if !dark {
                about.off.remove(key.as_str());
            }
            Ok(())
        })
    }

    pub fn switch(&self, id: &str, key: &Key, on: bool) -> io::Result<()> {
        self.change(id, |_, about| {
            match on {
                true => about.off.remove(key.as_str()),
                false => about.off.insert(key.as_str().to_owned()),
            };
            Ok(())
        })
    }

    fn change(
        &self,
        id: &str,
        change: impl FnOnce(&Set, &mut About) -> io::Result<()>,
    ) -> io::Result<()> {
        self.locked(|| {
            let gone = || io::Error::new(ErrorKind::NotFound, "this set isn't there any more");
            let set = self.find(id).ok_or_else(gone)?;
            // The name of one that comes with skyarch stays there.
            let name = match set.shipped {
                true => String::new(),
                false => set.name.clone(),
            };
            let off = off(&set);
            let mut about = About { name, off };
            change(&set, &mut about)?;
            write(&set.folder.join(ABOUT), &serde_json::to_vec_pretty(&about)?)
        })
    }

    /// Makes a set beside the others and puts it into place whole.
    fn make(&self, name: &str, fill: impl FnOnce(&Path) -> io::Result<About>) -> io::Result<Set> {
        let name = self.free_name(&tidy(name).unwrap_or_else(|| "Icons".to_owned()));
        // Nobody else makes one meanwhile. One that was cut short goes.
        let new = self.own.join(".new");
        if let Err(e) = fs::remove_dir_all(&new)
            && e.kind() != ErrorKind::NotFound
        {
            return Err(e);
        }
        for dark in [false, true] {
            fs::create_dir_all(new.join(theme(dark)))?;
        }
        let about = About {
            name: name.clone(),
            ..fill(&new)?
        };
        write(&new.join(ABOUT), &serde_json::to_vec_pretty(&about)?)?;
        let id = self.free_id(&name);
        fs::rename(&new, self.own.join(&id))?;
        self.find(&id)
            .ok_or_else(|| io::Error::other("the new set can't be read"))
    }

    /// `name`, or with a number if a set has it.
    fn free_name(&self, name: &str) -> String {
        let taken: Vec<String> = self.all().into_iter().map(|set| set.name).collect();
        numbered(name, " ", |name| !taken.iter().any(|taken| taken == name))
    }

    fn free_id(&self, name: &str) -> String {
        let words = name.to_lowercase();
        let words = words.split(|c: char| !c.is_ascii_alphanumeric());
        let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
        let mut id = words.join("-");
        if id.is_empty() || id.starts_with(SHIPPED) {
            id = format!("set-{id}").trim_end_matches('-').to_owned();
        }
        numbered(&id, "-", |id| {
            fs::symlink_metadata(self.own.join(id)).is_err()
        })
    }

    /// Does `work` while no other program changes the sets.
    fn locked<T>(&self, work: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        fs::create_dir_all(&self.own)?;
        let lock = File::create(self.own.join(".lock"))?;
        lock.lock()?;
        work()
    }
}

/// `first`, or with the first number after it that is free.
fn numbered(first: &str, between: &str, free: impl Fn(&str) -> bool) -> String {
    let mut name = first.to_owned();
    let mut number = 1;
    while !free(&name) {
        number += 1;
        name = format!("{first}{between}{number}");
    }
    name
}

/// The person's folder for data.
pub(crate) fn data() -> Option<PathBuf> {
    let folder = |variable: &str| {
        let folder = std::env::var_os(variable).map(PathBuf::from);
        folder.filter(|folder| folder.is_absolute())
    };
    folder("XDG_DATA_HOME").or_else(|| Some(folder("HOME")?.join(".local/share")))
}

/// A name on one line; None if nothing is left of it.
fn tidy(name: &str) -> Option<String> {
    let words = name.split(|c: char| c.is_whitespace() || c.is_control());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    let name: String = words.join(" ").chars().take(LONGEST_NAME).collect();
    let name = name.trim_end();
    (!name.is_empty()).then(|| name.to_owned())
}

fn off(set: &Set) -> BTreeSet<String> {
    let off = set.icons.iter().filter(|(_, icon)| !icon.on);
    off.map(|(key, _)| key.as_str().to_owned()).collect()
}

/// The pictures in the two folders of `set`, as far as their names say.
fn pictures(set: &Path, own: bool) -> BTreeMap<Key, Icon> {
    let mut icons: BTreeMap<Key, Icon> = BTreeMap::new();
    for dark in [false, true] {
        let entries = fs::read_dir(set.join(theme(dark))).into_iter().flatten();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let named = name.to_str().and_then(|name| {
                Kind::ALL.into_iter().find_map(|kind| {
                    let key = name.strip_suffix(kind.ending())?.strip_suffix('.')?;
                    Some((Key::new(key)?, kind))
                })
            });
            let Some((key, kind)) = named else { continue };
            // Not of what a link leads to, which could be anything.
            let Some(there) = entry.metadata().ok().filter(fs::Metadata::is_file) else {
                continue;
            };
            let shot = Shot {
                path: entry.path(),
                kind,
                own,
                changed: there.modified().ok(),
            };
            let icon = icons.entry(key).or_insert_with(Icon::empty);
            let place = if dark {
                &mut icon.dark
            } else {
                &mut icon.light
            };
            // Of two for the same, as when a change was cut short: always the same one.
            if place.as_ref().is_none_or(|before| kind < before.kind) {
                *place = Some(shot);
            }
        }
    }
    icons
}

/// Writes the file whole, through another renamed into its place.
fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    // Hidden, so it is no icon if this is cut short; there is only one writer.
    let part = path.with_file_name(".part");
    let mut file = File::create(&part)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&part, path)
}

fn gone(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn square(colour: &str) -> Picture {
        let text = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 128"><rect x="8" y="8" width="112" height="112" rx="24" fill="{colour}"/></svg>"#
        );
        Picture::read(text.as_bytes()).unwrap()
    }

    pub(crate) fn sets(root: &Path) -> Sets {
        Sets::at(root.join("data/skyarch/icons"), root.join("shipped"))
    }

    pub(crate) fn key(name: &str) -> Key {
        Key::new(name).unwrap()
    }

    /// One that comes with skyarch: its pictures and a name.
    pub(crate) fn ship(root: &Path) {
        let folder = root.join("shipped").join(GLASS);
        for (theme, colour) in [("light", "white"), ("dark", "navy")] {
            fs::create_dir_all(folder.join(theme)).unwrap();
            for app in ["firefox", "kitty"] {
                let file = folder.join(theme).join(format!("{app}.svg"));
                fs::write(file, square(colour).bytes()).unwrap();
            }
        }
        fs::write(folder.join(ABOUT), "{\"name\": \"Glass\"}").unwrap();
    }

    fn shown(set: &Set, name: &str, dark: bool) -> String {
        let shot = set.icons[&key(name)].picture(dark).unwrap();
        fs::read_to_string(&shot.path).unwrap()
    }

    #[test]
    fn a_set_is_made_filled_and_emptied() {
        let root = tempfile::tempdir().unwrap();
        let sets = sets(root.path());
        assert!(sets.all().is_empty());
        let mine = sets.create("  My \n icons ").unwrap();
        let named = (mine.id.as_str(), mine.name.as_str());
        assert_eq!(named, ("my-icons", "My icons"));
        let firefox = key("firefox");
        sets.put(&mine.id, &firefox, false, &square("red")).unwrap();
        let now = || sets.find("my-icons").unwrap();
        for dark in [false, true] {
            assert!(shown(&now(), "firefox", dark).contains("red"));
        }
        sets.put(&mine.id, &firefox, true, &square("blue")).unwrap();
        assert!(shown(&now(), "firefox", true).contains("blue"));
        // Another kind of file takes the place of the first.
        let png = Picture::read(&crate::picture::tests::a_png(64, 64)).unwrap();
        sets.put(&mine.id, &firefox, false, &png).unwrap();
        let light = now().icons[&firefox].light.clone();
        assert_eq!(light.unwrap().kind, Kind::Png);
        assert!(!now().folder.join("light/firefox.svg").exists());
        sets.switch(&mine.id, &firefox, false).unwrap();
        assert!(!now().icons[&firefox].on && now().used().next().is_none());
        // A new picture is one to be seen.
        sets.put(&mine.id, &firefox, false, &square("red")).unwrap();
        assert!(now().icons[&firefox].on);
        sets.take_out(&mine.id, &firefox, true).unwrap();
        assert_eq!(now().icons[&firefox].dark, None);
        sets.take_out(&mine.id, &firefox, false).unwrap();
        assert!(now().icons.is_empty());
        sets.rename(&mine.id, "Others").unwrap();
        assert_eq!(now().name, "Others");
        assert!(sets.rename(&mine.id, " ").is_err());
        assert!(sets.rename("gone", "x").is_err());
    }

    #[test]
    fn names_and_folders_are_free_ones() {
        let root = tempfile::tempdir().unwrap();
        let sets = sets(root.path());
        let made = ["Blue", "Blue", "blue!", "Skyarch", "日本", ""].map(|name| {
            let set = sets.create(name).unwrap();
            format!("{}: {}", set.id, set.name)
        });
        assert_eq!(
            made,
            [
                "blue: Blue",
                "blue-2: Blue 2",
                "blue-3: blue!",
                "set-skyarch: Skyarch",
                "set: 日本",
                "icons: Icons"
            ]
        );
        for id in ["../x", "", "/etc", ".new", ".lock"] {
            assert_eq!(sets.find(id), None, "{id:?}");
        }
    }

    #[test]
    fn what_the_person_changes_lies_over_a_shipped_set() {
        let root = tempfile::tempdir().unwrap();
        ship(root.path());
        let sets = sets(root.path());
        let now = || sets.find(GLASS).unwrap();
        let first = now();
        assert!(first.shipped && first.icons.len() == 2);
        sets.switch(GLASS, &key("firefox"), false).unwrap();
        assert!(!now().icons[&key("firefox")].on && now().icons[&key("kitty")].on);
        sets.put(GLASS, &key("mine"), false, &square("red"))
            .unwrap();
        sets.put(GLASS, &key("kitty"), true, &square("green"))
            .unwrap();
        assert!(shown(&now(), "kitty", true).contains("green"));
        assert!(shown(&now(), "kitty", false).contains("white"));
        // Another picture is one for both themes.
        sets.take_out(GLASS, &key("kitty"), true).unwrap();
        sets.put(GLASS, &key("kitty"), false, &square("red"))
            .unwrap();
        assert!(shown(&now(), "kitty", true).contains("red"));
        let own = |name| now().icons[&key(name)].is_own();
        assert!(own("kitty") && !own("firefox"));
        // The rest still comes with skyarch.
        let shipped = root.path().join("shipped").join(GLASS);
        fs::write(shipped.join("light/files.svg"), square("gray").bytes()).unwrap();
        assert!(now().icons.contains_key(&key("files")));
        fs::write(shipped.join(STYLE), "{}").unwrap();
        fs::write(shipped.join("STYLE.md"), "words").unwrap();
        assert!(sets.rename(GLASS, "x").is_err());
        assert_eq!(now().name, "Glass");
        let copy = sets.copy(&now()).unwrap();
        let named = (copy.id.as_str(), copy.name.as_str());
        assert_eq!(named, ("glass-copy", "Glass (copy)"));
        assert_eq!(copy.icons.len(), 4);
        assert_eq!(copy.style, Some(copy.folder.join(STYLE)));
        assert!(!copy.shipped && !copy.icons[&key("firefox")].on);
        // Taken out, the shipped one is back, as it was.
        sets.take_out(GLASS, &key("kitty"), false).unwrap();
        assert_eq!(now().icons[&key("kitty")], first.icons[&key("kitty")]);
        let ids: Vec<String> = sets.all().into_iter().map(|set| set.id).collect();
        assert_eq!(ids, [GLASS, "glass-copy"]);
        // Without the package nothing is left of it but what was changed.
        fs::remove_dir_all(&shipped).unwrap();
        assert_eq!(sets.find(GLASS), None);
    }

    #[test]
    fn what_isnt_a_picture_of_a_set_isnt_seen() {
        let root = tempfile::tempdir().unwrap();
        let sets = sets(root.path());
        let mine = sets.create("a").unwrap();
        let light = mine.folder.join("light");
        for name in [
            "x.txt",
            ".part",
            ".hidden.svg",
            "a b.svg",
            "svg",
            "x.svg.bak",
        ] {
            fs::write(light.join(name), "x").unwrap();
        }
        fs::create_dir(light.join("folder.svg")).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", light.join("link.svg")).unwrap();
        assert!(sets.find("a").unwrap().icons.is_empty());
        // Nor is a folder that says nothing of itself a set.
        fs::create_dir_all(sets.folder().join("empty")).unwrap();
        fs::create_dir_all(sets.folder().join("broken")).unwrap();
        fs::write(sets.folder().join("broken/set.json"), "{").unwrap();
        assert_eq!(sets.all().len(), 1);
    }

    /// Those in the repository, which the package has as they are.
    #[test]
    fn each_shipped_picture_passes_the_check() {
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/icon-sets");
        let sets = Sets::at("/nowhere".into(), shipped.clone());
        let all = sets.all();
        let folders = fs::read_dir(&shipped).unwrap().flatten();
        let folders = folders.filter(|entry| entry.path().is_dir()).count();
        assert_eq!(
            folders,
            all.len(),
            "one can't be read, or its ID doesn't fit"
        );
        assert!(all.iter().any(|set| set.id == GLASS));
        for set in all {
            assert!(set.shipped, "{}", set.id);
            for theme in ["light", "dark"] {
                let files = fs::read_dir(shipped.join(&set.id).join(theme)).unwrap();
                assert_eq!(files.count(), set.icons.len(), "{}: {theme}", set.id);
            }
            for (key, icon) in &set.icons {
                for shot in [&icon.light, &icon.dark] {
                    let shot = shot
                        .as_ref()
                        .unwrap_or_else(|| panic!("{key} is in one alone"));
                    if let Err(why) = Picture::from_file(&shot.path) {
                        panic!("{}: {why}", shot.path.display());
                    }
                }
            }
        }
    }
}
