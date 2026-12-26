//! What an agent has drawn and nobody has taken yet.
//!
//! ```text
//! <data>/skyarch/icon-drafts/<draft>/draft.json         the style and each icon's own shapes
//!                                   /light/<key>.svg    how it looks, for the settings
//!                                   /dark/<key>.svg
//! ```
//!
//! No set and no icon theme is made of it before the person takes it. The style and the shapes then go with the set, as
//! its `style.json`, for the icons that are drawn for it later.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use skyarch_icons::{Key, Picture, Set, Sets};

use crate::style::{Drawing, Style, Themes, compose};

const DRAFT: &str = "draft.json";
/// Beside a set's own file.
const STYLE: &str = "style.json";
/// What agents need while they draw. It begins with a dot, so it is no draft.
const WORK: &str = ".work";
/// How many drafts are kept: past that the one that was drawn at longest ago goes.
const MOST: usize = 20;
/// Of icons in one: more than anybody has apps.
const MOST_ICONS: usize = 500;
const LONGEST_NAME: usize = 60;

/// Where drafts are.
#[derive(Debug, Clone)]
pub struct Drafts {
    folder: PathBuf,
}

/// An icon of a draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Drawn {
    /// The app's name.
    pub name: String,
    pub drawing: Drawing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    /// Its folder's name.
    #[serde(skip)]
    pub id: String,
    pub name: String,
    /// The set that it is drawn for, by its ID; None: a new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set: Option<String>,
    #[serde(default)]
    pub themes: Themes,
    pub style: Style,
    /// By the icons' keys.
    #[serde(default)]
    pub icons: BTreeMap<String, Drawn>,
}

/// How the icons of a set were drawn.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manner {
    pub style: Style,
    #[serde(default)]
    pub icons: BTreeMap<String, Drawing>,
}

impl Manner {
    /// That of `set`, if it was drawn here.
    pub fn of(set: &Set) -> Option<Manner> {
        read(set.style.as_deref()?)
    }
}

/// A name on one line, if anything is left of it.
fn tidy(name: &str) -> Option<String> {
    let words = name.split(|c: char| c.is_whitespace() || c.is_control());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    let name: String = words.join(" ").chars().take(LONGEST_NAME).collect();
    (!name.is_empty()).then_some(name)
}

impl Draft {
    /// Another one with nothing drawn.
    pub fn new(
        name: &str,
        set: Option<&Set>,
        themes: Themes,
        style: Style,
    ) -> Result<Draft, String> {
        style.check()?;
        Ok(Draft {
            id: String::new(),
            name: tidy(name).unwrap_or_else(|| "Icons".to_owned()),
            set: set.map(|set| set.id.clone()),
            themes,
            style,
            icons: BTreeMap::new(),
        })
    }

    /// Puts in what was drawn for `key`, in place of what was there. The error says what to change.
    pub fn put(&mut self, key: &Key, name: &str, drawing: Drawing) -> Result<(), String> {
        for dark in self.themes.each() {
            compose(&self.style, &drawing, *dark)?;
        }
        if self.icons.len() >= MOST_ICONS && !self.icons.contains_key(key.as_str()) {
            return Err(format!("a draft holds at most {MOST_ICONS} icons"));
        }
        let name = tidy(name).unwrap_or_else(|| key.to_string());
        self.icons.insert(key.to_string(), Drawn { name, drawing });
        Ok(())
    }

    /// Gives all of it another style. The icons that don't go with it are gone from the draft: their names, and why.
    pub fn restyle(&mut self, style: Style) -> Result<Vec<(String, String)>, String> {
        style.check()?;
        self.style = style;
        let mut gone = Vec::new();
        self.icons.retain(|_, drawn| {
            let themes = self.themes.each().iter();
            let why = themes.filter_map(|dark| compose(&self.style, &drawn.drawing, *dark).err());
            let why = why.into_iter().next();
            gone.extend(why.clone().map(|why| (drawn.name.clone(), why)));
            why.is_none()
        });
        Ok(gone)
    }

    /// How the icon of `key` looks in a theme. None where it isn't drawn for that one.
    pub fn picture(&self, key: &str, dark: bool) -> Option<String> {
        let drawn = self.icons.get(key)?;
        let themes = self.themes.each();
        themes
            .contains(&dark)
            .then(|| compose(&self.style, &drawn.drawing, dark).ok())?
    }

    /// Puts its icons into the set that it was drawn for, or makes a new one where there was none or it is gone. For the
    /// person alone: their click, or a request of theirs that names it. Nothing that a developer agent calls comes here.
    pub fn take(&self, sets: &Sets) -> io::Result<Set> {
        let there = self.set.as_deref().and_then(|id| sets.find(id));
        let set = match there {
            Some(set) => set,
            None => sets.create(&self.name)?,
        };
        let mut manner = Manner::of(&set).unwrap_or_default();
        manner.style = self.style.clone();
        for (key, drawn) in &self.icons {
            let Some(key) = Key::new(key) else { continue };
            for dark in self.themes.each() {
                if let Some(text) = self.picture(key.as_str(), *dark) {
                    sets.put(&set.id, &key, *dark, &Picture::Svg(text))?;
                }
            }
            manner.icons.insert(key.to_string(), drawn.drawing.clone());
        }
        write(
            &set.folder.join(STYLE),
            &serde_json::to_vec_pretty(&manner)?,
        )?;
        let gone = || io::Error::new(ErrorKind::NotFound, "the set isn't there any more");
        sets.find(&set.id).ok_or_else(gone)
    }
}

impl Drafts {
    /// As this session has them; None without a home folder.
    pub fn here() -> Option<Drafts> {
        let folder = |variable: &str| {
            let folder = std::env::var_os(variable).map(PathBuf::from);
            folder.filter(|folder| folder.is_absolute())
        };
        let data =
            folder("XDG_DATA_HOME").or_else(|| Some(folder("HOME")?.join(".local/share")))?;
        Some(Drafts::at(data.join("skyarch/icon-drafts")))
    }

    /// Elsewhere, for tests.
    pub fn at(folder: PathBuf) -> Drafts {
        Drafts { folder }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Where the picture of `key` in `draft` is.
    pub fn file(&self, draft: &Draft, key: &str, dark: bool) -> PathBuf {
        let theme = if dark { "dark" } else { "light" };
        self.folder
            .join(&draft.id)
            .join(theme)
            .join(format!("{key}.svg"))
    }

    /// All of them, the one drawn at last first.
    pub fn all(&self) -> Vec<Draft> {
        let entries = fs::read_dir(&self.folder).into_iter().flatten().flatten();
        let mut all: Vec<(SystemTime, Draft)> = entries
            .filter_map(|entry| {
                let changed = entry.path().join(DRAFT).metadata().ok()?.modified().ok()?;
                Some((changed, self.find(entry.file_name().to_str()?)?))
            })
            .collect();
        all.sort_by(|(a, one), (b, other)| b.cmp(a).then_with(|| one.id.cmp(&other.id)));
        all.into_iter().map(|(_, draft)| draft).collect()
    }

    pub fn find(&self, id: &str) -> Option<Draft> {
        // An agent wrote it: no other folder.
        Key::new(id)?;
        let mut draft: Draft = read(&self.folder.join(id).join(DRAFT))?;
        draft.id = id.to_owned();
        draft.icons.retain(|key, _| Key::new(key).is_some());
        Some(draft)
    }

    /// Writes `draft`, under a new ID if it has none.
    pub fn save(&self, draft: &mut Draft) -> io::Result<()> {
        fs::create_dir_all(&self.folder)?;
        if draft.id.is_empty() {
            for old in self.all().iter().skip(MOST - 1) {
                self.remove(&old.id)?;
            }
            draft.id = self.free_id(&draft.name);
        }
        self.draw(draft)?;
        // Last: whoever follows the folder finds the pictures.
        let at = self.folder.join(&draft.id).join(DRAFT);
        write(&at, &serde_json::to_vec_pretty(draft)?)
    }

    /// Writes the pictures of `draft` as its shapes give them, where they aren't so: what is looked at before it is taken
    /// is what will be taken.
    pub fn draw(&self, draft: &Draft) -> io::Result<()> {
        let folder = self.folder.join(&draft.id);
        for dark in [false, true] {
            let theme = folder.join(if dark { "dark" } else { "light" });
            fs::create_dir_all(&theme)?;
            for entry in fs::read_dir(&theme)?.flatten() {
                let name = entry.file_name();
                let key = name.to_str().and_then(|name| name.strip_suffix(".svg"));
                if key.is_none_or(|key| !draft.icons.contains_key(key)) {
                    fs::remove_file(entry.path())?;
                }
            }
            for key in draft.icons.keys() {
                if let Some(text) = draft.picture(key, dark) {
                    write(&self.file(draft, key, dark), text.as_bytes())?;
                }
            }
        }
        Ok(())
    }

    /// Keeps what an agent is to look at beside the drafts, in place of what the last command like this one (`name`) gave.
    pub fn keep_pictures(&self, name: &str, pictures: &[Vec<u8>]) -> io::Result<Vec<PathBuf>> {
        let folder = self.folder.join(WORK);
        fs::create_dir_all(&folder)?;
        let keep = |(at, png): (usize, &Vec<u8>)| {
            let file = folder.join(format!("{name}-{}.png", at + 1));
            write(&file, png).map(|()| file)
        };
        pictures.iter().enumerate().map(keep).collect()
    }

    pub fn remove(&self, id: &str) -> io::Result<()> {
        let Some(id) = Key::new(id) else {
            return Ok(());
        };
        match fs::remove_dir_all(self.folder.join(id.as_str())) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    fn free_id(&self, name: &str) -> String {
        let words = name.to_lowercase();
        let words = words.split(|c: char| !c.is_ascii_alphanumeric());
        let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
        let first = match words.join("-") {
            words if words.is_empty() => "icons".to_owned(),
            words => words,
        };
        let taken = |id: &str| fs::symlink_metadata(self.folder.join(id)).is_ok();
        let numbered = (2..).map(|number| format!("{first}-{number}"));
        let mut ids = [first.clone()].into_iter().chain(numbered);
        ids.find(|id| !taken(id)).unwrap_or(first)
    }
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// Puts a file into place whole.
fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if fs::read(path).is_ok_and(|before| before == bytes) {
        return Ok(());
    }
    let mut new = path.as_os_str().to_owned();
    new.push(".new");
    fs::write(&new, bytes)?;
    fs::rename(&new, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::tests::{color, drawing, style};

    fn key(name: &str) -> Key {
        Key::new(name).unwrap()
    }

    fn draft(themes: Themes) -> Draft {
        let mut draft = Draft::new("Mine", None, themes, style()).unwrap();
        draft.put(&key("firefox"), "Firefox", drawing()).unwrap();
        draft
    }

    #[test]
    fn a_draft_is_there_again_and_changes_no_set() {
        let home = tempfile::tempdir().unwrap();
        let drafts = Drafts::at(home.path().join("drafts"));
        let sets = Sets::at(home.path().join("sets"), home.path().join("shipped"));
        let mut one = draft(Themes::Both);
        drafts.save(&mut one).unwrap();
        let mut two = draft(Themes::Both);
        drafts.save(&mut two).unwrap();
        assert_eq!((one.id.as_str(), two.id.as_str()), ("mine", "mine-2"));
        assert_eq!(drafts.find("mine").unwrap(), one);
        assert!(drafts.find("../drafts/mine").is_none());
        assert_eq!(drafts.all().len(), 2);
        assert!(drafts.file(&one, "firefox", true).is_file());
        assert!(sets.all().is_empty());
        // Whatever somebody wrote there, what is shown is what will be taken.
        let shown = drafts.file(&one, "firefox", true);
        fs::write(&shown, "<svg/>").unwrap();
        drafts.draw(&one).unwrap();
        assert_eq!(fs::read_to_string(shown).ok(), one.picture("firefox", true));
        // Gone from the draft, gone from the folder.
        one.icons.clear();
        drafts.save(&mut one).unwrap();
        assert!(!drafts.file(&one, "firefox", true).exists());
        drafts.remove("mine").unwrap();
        assert!(drafts.find("mine").is_none() && drafts.find("mine-2").is_some());
    }

    #[test]
    fn only_so_many_are_kept() {
        let home = tempfile::tempdir().unwrap();
        let drafts = Drafts::at(home.path().to_owned());
        for _ in 0..MOST + 2 {
            drafts.save(&mut draft(Themes::Light)).unwrap();
        }
        assert_eq!(drafts.all().len(), MOST);
    }

    #[test]
    fn taking_it_makes_a_set_or_fills_the_one_it_is_for() {
        let home = tempfile::tempdir().unwrap();
        let sets = Sets::at(home.path().join("sets"), home.path().join("shipped"));
        let set = draft(Themes::Both).take(&sets).unwrap();
        assert_eq!((set.name.as_str(), set.icons.len()), ("Mine", 1));
        assert!(set.icons[&key("firefox")].dark.is_some());
        let manner = Manner::of(&set).unwrap();
        assert_eq!(
            (manner.style.clone(), &manner.icons["firefox"]),
            (style(), &drawing())
        );
        // One more for the same, in its style.
        let mut more = Draft::new("More", Some(&set), Themes::Light, manner.style).unwrap();
        more.put(&key("kitty"), "kitty", drawing()).unwrap();
        let set = more.take(&sets).unwrap();
        assert_eq!((sets.all().len(), set.icons.len()), (1, 2));
        assert!(set.icons[&key("kitty")].dark.is_none());
        assert_eq!(Manner::of(&set).unwrap().icons.len(), 2);
    }

    #[test]
    fn glass_is_drawn_as_its_style_says() {
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/icon-sets");
        let home = tempfile::tempdir().unwrap();
        let sets = Sets::at(home.path().to_owned(), shipped);
        let glass = sets.find(skyarch_icons::GLASS).unwrap();
        let manner = Manner::of(&glass).unwrap();
        manner.style.check().unwrap();
        assert_eq!(manner.icons.len(), glass.icons.len());
        for (key, icon) in &glass.icons {
            for (dark, shot) in [(false, &icon.light), (true, &icon.dark)] {
                let drawn = compose(&manner.style, &manner.icons[key.as_str()], dark).unwrap();
                if !crate::render::can() {
                    continue;
                }
                let kept = fs::read_to_string(&shot.as_ref().unwrap().path).unwrap();
                let [a, b] = [&drawn, &kept].map(|svg| {
                    let png = crate::render::png(svg, Some(128)).unwrap();
                    image::load_from_memory(&png)
                        .unwrap()
                        .into_rgba8()
                        .into_raw()
                });
                let most = a.iter().zip(&b).map(|(a, b)| a.abs_diff(*b)).max();
                assert!(most <= Some(3), "{key}, dark {dark}: {most:?}");
            }
        }
    }

    #[test]
    fn a_new_style_keeps_what_goes_with_it() {
        let mut draft = draft(Themes::Both);
        let mut own = drawing();
        own.colors.push(color("ground", "#aa0000", ""));
        own.detail = own.detail.replace("ink", "ground");
        draft.put(&key("kitty"), "kitty", own).unwrap();
        let mut other = style();
        // Firefox needs it from the style.
        other.colors.remove(0);
        let gone = draft.restyle(other).unwrap();
        assert_eq!(gone.len(), 1);
        assert_eq!(gone[0].0, "Firefox");
        assert!(gone[0].1.contains("{ground}"), "{}", gone[0].1);
        assert!(draft.picture("kitty", true).is_some());
        let before = draft.clone();
        assert!(draft.restyle(Style::default()).is_err());
        assert_eq!(draft, before);
    }

    #[test]
    fn what_cant_be_drawn_isnt_in_it() {
        let mut draft = draft(Themes::Dark);
        let bad = Drawing {
            icon: "<use href='#x'/>".into(),
            ..Drawing::default()
        };
        assert!(draft.put(&key("firefox"), "Firefox", bad).is_err());
        assert_eq!(draft.icons["firefox"].drawing, drawing());
        assert!(draft.picture("firefox", false).is_none());
    }
}
