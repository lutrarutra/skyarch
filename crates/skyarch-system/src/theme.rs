//! The theme GTK 3's programs have, the file dialog among them. GTK 3 follows neither the colour scheme nor the
//! accent, only the name of a theme (`org.gnome.desktop.interface gtk-theme`), in open windows too. skyarch has a
//! theme for each (`config/themes`, made by `cargo xtask look`), and the shell keeps the name in step. A theme the
//! person chose stays.

use std::path::{Path, PathBuf};

use crate::accent::GNOME;

/// The theme that skyarch's are laid over, where its package has it: they name it in full.
const BELOW: &str = "/usr/share/themes/adw-gtk3/gtk-3.0/gtk.css";
/// Without skyarch's look: libadwaita's, as it is.
const PLAIN: &str = "skyarch-adwaita";

/// The themes that can be had.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Themes {
    folders: Vec<PathBuf>,
    below: PathBuf,
}

impl Themes {
    /// As this session has them.
    pub fn here() -> Themes {
        let folders = crate::kept::data().into_iter();
        Themes {
            folders: folders.map(|data| data.join("themes")).collect(),
            below: BELOW.into(),
        }
    }

    /// The theme for a colour scheme and an accent, by their names in the desktop's settings.
    pub fn name(scheme: &str, accent: &str, look: bool) -> String {
        let mut name = if look { "skyarch" } else { PLAIN }.to_owned();
        // Blue has no name of its own, nor has an accent that isn't known.
        if look && accent != "blue" && GNOME.iter().any(|(id, _)| *id == accent) {
            name = format!("{name}-{accent}");
        }
        if scheme == "prefer-dark" {
            name.push_str("-dark");
        }
        name
    }

    /// What the setting should become. `chosen` is what it was set to, none while nobody did. None where it is
    /// to stay: at a theme of the person's own, or as `name` isn't installed whole.
    pub fn wanted(&self, chosen: Option<&str>, name: String) -> Option<String> {
        let ours = chosen.is_none_or(is_ours);
        (ours && self.has(&name)).then_some(name)
    }

    fn has(&self, name: &str) -> bool {
        let sheet = Path::new(name).join("gtk-3.0/gtk.css");
        self.below.is_file() && self.folders.iter().any(|f| f.join(&sheet).is_file())
    }
}

/// Whether a theme is one of skyarch's.
fn is_ours(theme: &str) -> bool {
    let light = theme.strip_suffix("-dark").unwrap_or(theme);
    light == PLAIN
        || light == "skyarch"
        || light
            .strip_prefix("skyarch-")
            .is_some_and(|accent| GNOME.iter().any(|(id, _)| *id == accent))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_theme_for_scheme_and_accent() {
        for (scheme, accent, look, name) in [
            ("prefer-dark", "blue", true, "skyarch-dark"),
            ("prefer-light", "blue", true, "skyarch"),
            ("default", "teal", true, "skyarch-teal"),
            ("prefer-dark", "teal", true, "skyarch-teal-dark"),
            ("prefer-dark", "mauve", true, "skyarch-dark"),
            ("prefer-dark", "teal", false, "skyarch-adwaita-dark"),
            ("prefer-light", "blue", false, "skyarch-adwaita"),
        ] {
            assert_eq!(Themes::name(scheme, accent, look), name);
            assert!(is_ours(name), "{name}");
        }
        for theirs in [
            "Adwaita",
            "adw-gtk3-dark",
            "skyarch-mine",
            "HighContrast",
            "",
        ] {
            assert!(!is_ours(theirs), "{theirs}");
        }
    }

    #[test]
    fn only_what_is_there_and_never_over_the_persons_own() {
        let root = std::env::temp_dir().join(format!("skyarch-theme-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let themes = Themes {
            folders: vec![root.join("none"), root.join("themes")],
            below: root.join("below.css"),
        };
        let dark = || "skyarch-dark".to_owned();
        let sheet = root.join("themes/skyarch-dark/gtk-3.0/gtk.css");
        fs::create_dir_all(sheet.parent().unwrap()).unwrap();
        fs::write(&sheet, "").unwrap();
        // Without the theme below, windows would have colours and no shapes.
        assert_eq!(themes.wanted(None, dark()), None);
        fs::write(&themes.below, "").unwrap();
        assert_eq!(themes.wanted(None, dark()), Some(dark()));
        assert_eq!(themes.wanted(Some("skyarch"), dark()), Some(dark()));
        assert_eq!(themes.wanted(Some("Adwaita"), dark()), None);
        assert_eq!(themes.wanted(None, "skyarch".into()), None);
        fs::remove_dir_all(&root).unwrap();
    }
}
