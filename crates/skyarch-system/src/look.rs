//! Whether libadwaita's apps, such as Files, look like skyarch's own windows. GTK has one place for a
//! style of the person's own, `$XDG_CONFIG_HOME/gtk-4.0/gtk.css`, which each program reads when it starts.
//! While the look is on, that is a link to the sheet skyarch installs. A file, or a link elsewhere, is the
//! person's: it is never changed.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

/// The sheet, in a data folder.
const SHEET: &str = "skyarch/gtk-4.0/skyarch.css";

/// Whose style GTK's programs read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    None,
    Skyarch,
    /// The person's own.
    Own,
}

/// The place for the style, and what skyarch puts there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Look {
    style: PathBuf,
    sheet: Option<PathBuf>,
}

impl Look {
    /// As this session has it; none without a home folder.
    pub fn here() -> Option<Look> {
        let style = crate::kept::config()?.join("gtk-4.0/gtk.css");
        let sheets = crate::kept::data().into_iter().map(|data| data.join(SHEET));
        Some(Look {
            style,
            sheet: sheets.into_iter().find(|sheet| sheet.is_file()),
        })
    }

    /// The sheet, if it is installed.
    pub fn sheet(&self) -> Option<&Path> {
        self.sheet.as_deref()
    }

    pub fn style(&self) -> io::Result<Style> {
        match fs::symlink_metadata(&self.style) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Style::None),
            Err(e) => Err(e),
            Ok(there) if there.is_symlink() => Ok(link_is_whose(&fs::read_link(&self.style)?)),
            Ok(_) => Ok(Style::Own),
        }
    }

    /// Puts the look on, or takes it off without leaving anything: for programs started from then on.
    /// What there is afterwards.
    pub fn set(&self, on: bool) -> io::Result<Style> {
        let style = self.style()?;
        match (style, &self.sheet) {
            (Style::None, Some(sheet)) if on => {
                if let Some(folder) = self.style.parent() {
                    fs::create_dir_all(folder)?;
                }
                // Fails when a file came there meanwhile.
                std::os::unix::fs::symlink(sheet, &self.style)?;
            }
            (Style::Skyarch, sheet) => {
                let right = sheet.as_ref().filter(|_| on);
                if right
                    .is_some_and(|sheet| fs::read_link(&self.style).is_ok_and(|to| to == *sheet))
                {
                    return Ok(style);
                }
                fs::remove_file(&self.style)?;
                if right.is_some() {
                    return self.set(on);
                }
                if let Some(folder) = self.style.parent() {
                    // Only an empty one goes.
                    let _ = fs::remove_dir(folder);
                }
            }
            _ => return Ok(style),
        }
        self.style()
    }
}

/// A link to a sheet of skyarch's is skyarch's, also to one that is no longer installed.
fn link_is_whose(target: &Path) -> Style {
    if target.is_absolute() && target.ends_with(SHEET) {
        Style::Skyarch
    } else {
        Style::Own
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn look(root: &Path, data: &str) -> Look {
        let sheet = root.join(data).join(SHEET);
        fs::create_dir_all(sheet.parent().unwrap()).unwrap();
        fs::write(&sheet, "").unwrap();
        fs::create_dir_all(root.join("config")).unwrap();
        Look {
            style: root.join("config/gtk-4.0/gtk.css"),
            sheet: Some(sheet),
        }
    }

    fn root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("skyarch-look-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        root
    }

    #[test]
    fn it_comes_as_a_link_and_leaves_nothing() {
        let root = root("link");
        let look = look(&root, "data");
        assert_eq!(look.set(false).unwrap(), Style::None);
        assert_eq!(look.set(true).unwrap(), Style::Skyarch);
        assert_eq!(
            fs::read_link(&look.style).unwrap(),
            look.sheet.clone().unwrap()
        );
        assert_eq!(look.set(true).unwrap(), Style::Skyarch);
        assert_eq!(look.set(false).unwrap(), Style::None);
        assert_eq!(fs::read_dir(root.join("config")).unwrap().count(), 0);
        // What else is in the folder stays.
        fs::create_dir_all(root.join("config/gtk-4.0")).unwrap();
        fs::write(root.join("config/gtk-4.0/settings.ini"), "").unwrap();
        look.set(true).unwrap();
        look.set(false).unwrap();
        assert!(root.join("config/gtk-4.0/settings.ini").exists());
        assert!(!look.style.exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_style_of_the_persons_own_is_left_alone() {
        let root = root("own");
        let look = look(&root, "data");
        let folder = look.style.parent().unwrap();
        fs::create_dir_all(folder).unwrap();
        fs::write(&look.style, "window { color: red; }").unwrap();
        for on in [true, false] {
            assert_eq!(look.set(on).unwrap(), Style::Own);
            assert_eq!(
                fs::read_to_string(&look.style).unwrap(),
                "window { color: red; }"
            );
        }
        // A link of theirs too, also one to nowhere.
        fs::remove_file(&look.style).unwrap();
        for to in ["../dotfiles/gtk.css", "/themes/skyarch.css"] {
            symlink(to, &look.style).unwrap();
            for on in [true, false] {
                assert_eq!(look.set(on).unwrap(), Style::Own);
                assert_eq!(fs::read_link(&look.style).unwrap(), Path::new(to));
            }
            fs::remove_file(&look.style).unwrap();
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_link_follows_the_sheet() {
        let root = root("moved");
        let before = look(&root, "development");
        before.set(true).unwrap();
        // The development build went, and the package's is there.
        let mut now = look(&root, "package");
        assert_eq!(now.set(true).unwrap(), Style::Skyarch);
        assert_eq!(
            fs::read_link(&now.style).unwrap(),
            now.sheet.clone().unwrap()
        );
        // No sheet any more: no link to nowhere.
        now.sheet = None;
        assert_eq!(now.set(true).unwrap(), Style::None);
        assert!(fs::symlink_metadata(&now.style).is_err());
        fs::remove_dir_all(&root).unwrap();
    }
}
