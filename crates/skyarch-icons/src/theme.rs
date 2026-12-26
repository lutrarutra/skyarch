//! Icon themes made of sets, which is how every program gets to see one.
//!
//! A theme is a folder in the person's `icons`. It has the pictures of a set for the dark or the light desktop, and
//! inherits the theme they would have without: what isn't in the set comes from there. Programs keep what they read of a
//! theme for as long as it has the same name, so each change makes a new one: the name says what is in it. The same set
//! as before is the same theme, which is there already.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::picture::{Picture, SIDES, sides};
use crate::sets::{Set, data};

const NAME: &str = "skyarch-icons-";
/// In the names: something of how they are made changed.
const MADE: &str = "1";
/// What a desktop has where nothing is chosen.
pub const PLAIN: &str = "Adwaita";
const SCALABLE: &str = "scalable/apps";

/// OpenCode's logo comes for either background, by names that no desktop entry has.
const OPENCODE: &str = "agent-opencode";
const OPENCODES: [&str; 2] = ["agent-opencode-light", "agent-opencode-dark"];

/// Where the person's icon themes are.
#[derive(Debug, Clone)]
pub struct Themes {
    folder: PathBuf,
}

/// Whether an icon theme is one that is made here.
pub fn is_ours(theme: &str) -> bool {
    theme.starts_with(NAME)
}

impl Themes {
    /// As this session has them; None without a home folder.
    pub fn here() -> Option<Themes> {
        Some(Themes::at(data()?.join("icons")))
    }

    /// Elsewhere, for tests.
    pub fn at(folder: PathBuf) -> Themes {
        Themes { folder }
    }

    pub fn has(&self, theme: &str) -> bool {
        self.folder.join(theme).join("index.theme").is_file()
    }

    /// Makes the theme of `set` for the dark or the light desktop, over `below`, and gives its name. None if nothing of
    /// the set would show. What can't be read, or doesn't pass the check, is left out.
    pub fn make(&self, set: &Set, dark: bool, below: &str) -> io::Result<Option<String>> {
        let mut pictures: Vec<(&str, Picture)> = Vec::new();
        for (key, icon) in set.used() {
            let Some(shot) = icon.picture(dark) else {
                continue;
            };
            // Again: the folder is the person's, and anything may have been put there.
            match Picture::from_file(&shot.path) {
                Ok(picture) => pictures.push((key.as_str(), picture)),
                Err(why) => eprintln!("skyarch-icons: {}: {why}", shot.path.display()),
            }
        }
        if pictures.is_empty() {
            return Ok(None);
        }
        let below = below.trim();
        let mut hash = Sha256::new();
        let mut note = |bytes: &[u8]| {
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        };
        for part in [MADE, &set.name, below] {
            note(part.as_bytes());
        }
        for (name, picture) in &pictures {
            note(name.as_bytes());
            note(picture.bytes());
        }
        let hash = hash.finalize();
        let hash: String = hash.iter().take(8).map(|b| format!("{b:02x}")).collect();
        let name = format!("{NAME}{hash}");
        if self.has(&name) {
            return Ok(Some(name));
        }
        // Beside it, where no program looks, and into place whole.
        let new = self.folder.join(format!(".{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&new);
        let made = self.fill(&new, &index(&set.name, below), &pictures);
        let made = made.and_then(|()| fs::rename(&new, self.folder.join(&name)));
        if made.is_err() {
            let _ = fs::remove_dir_all(&new);
        }
        // Another program made the same meanwhile.
        if self.has(&name) {
            return Ok(Some(name));
        }
        made.map(|()| Some(name))
    }

    fn fill(&self, new: &Path, index: &str, pictures: &[(&str, Picture)]) -> io::Result<()> {
        fs::create_dir_all(new.join(SCALABLE))?;
        for side in SIDES {
            fs::create_dir_all(new.join(sized(side)))?;
        }
        for (name, picture) in pictures {
            let files = match picture {
                Picture::Svg(text) => vec![(SCALABLE.to_owned(), text.clone().into_bytes())],
                Picture::Png(bytes) => match sides(bytes) {
                    Ok(sides) => (sides.into_iter())
                        .map(|(side, bytes)| (sized(side), bytes))
                        .collect(),
                    Err(e) => return Err(io::Error::other(e)),
                },
            };
            let also = OPENCODES.iter().filter(|_| *name == OPENCODE);
            for name in [name].into_iter().chain(also) {
                for (folder, bytes) in &files {
                    let file = format!("{name}.{}", picture.kind().ending());
                    fs::write(new.join(folder).join(file), bytes)?;
                }
            }
        }
        fs::write(new.join("index.theme"), index)
    }

    /// Removes the themes made here that aren't in `keep`.
    pub fn tidy(&self, keep: &[&str]) {
        for entry in fs::read_dir(&self.folder).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            // One that was cut short too.
            let ours = is_ours(name.strip_prefix('.').unwrap_or(name));
            // Not through a link.
            let folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
            if ours
                && folder
                && !keep.contains(&name)
                && let Err(e) = fs::remove_dir_all(entry.path())
            {
                eprintln!("skyarch-icons: an old theme stays: {e}");
            }
        }
    }
}

fn sized(side: u32) -> String {
    format!("{side}x{side}/apps")
}

/// What the theme says of itself. No list of themes offers it: it is chosen as a set.
fn index(set: &str, below: &str) -> String {
    // It comes from a setting: it may not begin another line here.
    let good = |c: char| !c.is_control() && !matches!(c, ',' | ';');
    let below: String = below.chars().filter(|c| good(*c)).collect();
    let mut inherits = vec![below.as_str()];
    inherits.extend([PLAIN, "hicolor"].into_iter().filter(|t| *t != below));
    inherits.retain(|theme| !theme.is_empty());
    let mut folders = vec![SCALABLE.to_owned()];
    folders.extend(SIDES.map(sized));
    let mut text = format!(
        "[Icon Theme]\nName=skyarch: {set}\nComment=Made by skyarch of a set of icons. Changes here are lost.\n\
         Hidden=true\nInherits={}\nDirectories={}\n\n\
         [{SCALABLE}]\nContext=Applications\nSize=128\nMinSize=8\nMaxSize=1024\nType=Scalable\n",
        inherits.join(","),
        folders.join(",")
    );
    for side in SIDES {
        text.push_str(&format!(
            "\n[{}]\nContext=Applications\nSize={side}\nType=Threshold\n",
            sized(side)
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sets::GLASS;
    use crate::sets::tests::{key, sets, ship, square};

    fn read(themes: &Themes, theme: &str, file: &str) -> Option<String> {
        fs::read_to_string(themes.folder.join(theme).join(file)).ok()
    }

    #[test]
    fn a_theme_has_what_is_on_for_dark_and_for_light() {
        let root = tempfile::tempdir().unwrap();
        ship(root.path());
        let sets = sets(root.path());
        let themes = Themes::at(root.path().join("data/icons"));
        let glass = || sets.find(GLASS).unwrap();
        let light = themes.make(&glass(), false, "Papirus").unwrap().unwrap();
        let dark = themes.make(&glass(), true, "Papirus").unwrap().unwrap();
        assert!(is_ours(&light) && is_ours(&dark) && light != dark);
        let firefox = "scalable/apps/firefox.svg";
        assert!(read(&themes, &light, firefox).unwrap().contains("white"));
        assert!(read(&themes, &dark, firefox).unwrap().contains("navy"));
        let index = read(&themes, &light, "index.theme").unwrap();
        assert!(index.contains("\nInherits=Papirus,Adwaita,hicolor\n"));
        // The same again is the same.
        let again = themes.make(&glass(), false, "Papirus").unwrap();
        assert_eq!(again.as_ref(), Some(&light));
        // Each change has a new name.
        sets.switch(GLASS, &key("firefox"), false).unwrap();
        let less = themes.make(&glass(), false, "Papirus").unwrap().unwrap();
        assert_ne!(less, light);
        assert_eq!(read(&themes, &less, firefox), None);
        assert!(read(&themes, &less, "scalable/apps/kitty.svg").is_some());
        assert_ne!(themes.make(&glass(), false, "").unwrap().unwrap(), less);
        sets.switch(GLASS, &key("kitty"), false).unwrap();
        assert_eq!(themes.make(&glass(), false, "Papirus").unwrap(), None);
    }

    #[test]
    fn a_png_is_there_in_its_sizes_and_opencode_by_all_its_names() {
        let root = tempfile::tempdir().unwrap();
        let sets = sets(root.path());
        let themes = Themes::at(root.path().join("data/icons"));
        let mine = sets.create("Mine").unwrap();
        let png = Picture::read(&crate::picture::tests::a_png(64, 64)).unwrap();
        sets.put(&mine.id, &key("a"), false, &png).unwrap();
        sets.put(&mine.id, &key(OPENCODE), false, &square("red"))
            .unwrap();
        let set = sets.find(&mine.id).unwrap();
        let theme = themes.make(&set, true, "").unwrap().unwrap();
        let there = |file: &str| themes.folder.join(&theme).join(file).exists();
        assert!(there("32x32/apps/a.png") && there("64x64/apps/a.png"));
        assert!(!there("128x128/apps/a.png"));
        for name in OPENCODES {
            assert!(there(&format!("{SCALABLE}/{name}.svg")));
        }
    }

    #[test]
    fn what_was_put_into_a_set_by_hand_is_checked_too() {
        let root = tempfile::tempdir().unwrap();
        let sets = sets(root.path());
        let themes = Themes::at(root.path().join("data/icons"));
        let mine = sets.create("Mine").unwrap();
        let bad = "<svg xmlns=\"http://www.w3.org/2000/svg\"><script/></svg>";
        fs::write(mine.folder.join("light/bad.svg"), bad).unwrap();
        fs::write(mine.folder.join("light/worse.png"), "no picture").unwrap();
        let set = || sets.find(&mine.id).unwrap();
        assert_eq!(set().icons.len(), 2);
        assert_eq!(themes.make(&set(), false, "").unwrap(), None);
        sets.put(&mine.id, &key("good"), false, &square("red"))
            .unwrap();
        let theme = themes
            .make(&set(), false, "a\nInherits=b,c")
            .unwrap()
            .unwrap();
        assert_eq!(read(&themes, &theme, "scalable/apps/bad.svg"), None);
        assert!(read(&themes, &theme, "scalable/apps/good.svg").is_some());
        let index = read(&themes, &theme, "index.theme").unwrap();
        assert!(
            index.contains("\nInherits=aInherits=bc,Adwaita,hicolor\n"),
            "{index}"
        );
    }

    #[test]
    fn only_old_themes_of_ours_go() {
        let root = tempfile::tempdir().unwrap();
        ship(root.path());
        let sets = sets(root.path());
        let themes = Themes::at(root.path().join("data/icons"));
        let glass = sets.find(GLASS).unwrap();
        let light = themes.make(&glass, false, "").unwrap().unwrap();
        let dark = themes.make(&glass, true, "").unwrap().unwrap();
        for other in ["Papirus", "hicolor", ".skyarch-icons-1-2"] {
            fs::create_dir_all(themes.folder.join(other)).unwrap();
        }
        themes.tidy(&[&light]);
        assert!(themes.has(&light) && !themes.has(&dark));
        let left = fs::read_dir(&themes.folder).unwrap().count();
        assert_eq!(left, 3);
        assert!(!themes.folder.join(".skyarch-icons-1-2").exists());
    }
}
