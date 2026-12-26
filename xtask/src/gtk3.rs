//! The look of GTK 3's programs, the file dialog first of all: the themes in `config/themes`, made from the same
//! tokens as skyarch's own windows and the rules in gtk3.css, over adw-gtk3, which is libadwaita's look for GTK 3.
//!
//! GTK 3 knows neither the colour scheme nor the accent, only a theme's name, which it follows in open windows:
//! so there is a theme for each accent on light and on dark, and the shell names the one that fits
//! (`crates/skyarch-system`, theme.rs). They have nothing for GTK 4, whose plain programs read the same name.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;

use crate::look::value;
use crate::{Result, workspace_root};

const RULES: &str = include_str!("gtk3.css");
const ACCENTS: &str = include_str!("../../crates/skyarch-ui/src/accent.rs");
/// Where the themes go, from the root of the repository.
const FOLDER: &str = "config/themes";
/// The theme below, from its package. In full: a development build's themes are in the home folder.
const BELOW: &str = "file:///usr/share/themes/adw-gtk3/gtk-3.0";

/// An accent's shades that the rules use, from accent.rs.
struct Accent {
    id: String,
    /// Tailwind's 400 to 700.
    shades: [String; 4],
    strong: bool,
}

/// Writes the themes.
pub fn write() -> Result {
    let root = workspace_root().join(FOLDER);
    for (file, text) in files()? {
        let path = root.join(&file);
        fs::create_dir_all(path.parent().expect("a folder"))
            .and_then(|()| fs::write(&path, text))
            .map_err(|e| format!("{FOLDER}/{file}: {e}"))?;
    }
    println!("{FOLDER}");
    Ok(())
}

/// Every file of the themes, by its path in the folder.
fn files() -> Result<Vec<(String, String)>> {
    let mut files = Vec::new();
    // libadwaita's look as it is, for who has skyarch's switched off.
    theme(&mut files, "skyarch-adwaita", |dark| {
        format!("@import url(\"{BELOW}/{}\");\n", sheet(dark))
    });
    let (light, dark) = (base(false)?, base(true)?);
    theme(&mut files, "skyarch", |on_dark| {
        if on_dark { &dark } else { &light }.clone()
    });
    for accent in accents()?.iter().filter(|accent| accent.id != "blue") {
        theme(&mut files, &format!("skyarch-{}", accent.id), |dark| {
            format!(
                "@import url(\"../../skyarch/gtk-3.0/{}\");\n{}",
                sheet(dark),
                accent.css(dark)
            )
        });
    }
    Ok(files)
}

/// The file GTK 3 reads for a program, or for one that wants to be dark.
fn sheet(dark: bool) -> &'static str {
    if dark { "gtk-dark.css" } else { "gtk.css" }
}

/// A theme and its dark one, which is the same file.
fn theme(files: &mut Vec<(String, String)>, name: &str, css: impl Fn(bool) -> String) {
    const MADE: &str = "/* Made by `cargo xtask look`: don't edit it. */\n";
    for dark in [false, true] {
        let css = format!("{MADE}{}", css(dark));
        files.push((format!("{name}/gtk-3.0/{}", sheet(dark)), css));
    }
    let import = format!("@import url(\"../../{name}/gtk-3.0/gtk-dark.css\");\n");
    files.push((
        format!("{name}-dark/gtk-3.0/gtk.css"),
        format!("{MADE}{import}"),
    ));
}

/// The theme with the blue accent, whole.
fn base(dark: bool) -> Result<String> {
    let mut css = format!("@import url(\"{BELOW}/{}\");\n\n", sheet(dark));
    css.push_str("/* The tokens of skyarch's windows, by their names in ui.css. */\n");
    let accents = accents()?;
    let blue = accents.iter().find(|accent| accent.id == "blue");
    css.push_str(&blue.ok_or("accent.rs has no blue")?.css(dark));
    for name in used() {
        if !["solid", "blue", "blue_fill"].contains(&name) {
            let value = value(&name.replace('_', "-"), dark)?;
            writeln!(css, "@define-color sky_{name} {value};").expect("a string");
        }
    }
    Ok(format!("{css}\n{RULES}"))
}

/// The names of the tokens the rules use, as GTK 3 has them.
fn used() -> BTreeSet<&'static str> {
    let names = RULES.split("@sky_").skip(1);
    names
        .filter_map(|rest| rest.split([';', ' ']).next())
        .collect()
}

/// The accents of accent.rs, which can't be asked here: its crate needs GTK 4.
fn accents() -> Result<Vec<Accent>> {
    let parse = |text: &str| {
        let mut lines = text.lines().map(|line| line.trim().trim_end_matches(','));
        let id = lines.next()?.trim_matches('"').to_owned();
        let shades = lines.nth(1)?.strip_prefix('[')?.strip_suffix(']')?;
        let shades: Vec<_> = shades
            .split(", ")
            .map(|s| s.replacen("0x", "#", 1))
            .collect();
        let strong = lines.next()?.parse().ok()?;
        let shades = shades.first_chunk::<4>()?.clone();
        Some(Accent { id, shades, strong })
    };
    let accents: Option<Vec<_>> = ACCENTS
        .split("        accent(\n")
        .skip(1)
        .map(parse)
        .collect();
    accents
        .filter(|accents| !accents.is_empty())
        .ok_or_else(|| "accent.rs has its accents in another way".into())
}

impl Accent {
    /// Its tokens, as accent.rs makes them.
    fn css(&self, dark: bool) -> String {
        let [s400, s500, s600, s700] = &self.shades;
        let solid = if self.strong { s700 } else { s600 };
        let (text, tint, alpha) = if dark {
            (s400, s500, "0.18")
        } else {
            (s700, s600, "0.10")
        };
        format!(
            "@define-color sky_solid {solid};\n@define-color sky_blue {text};\n\
             @define-color sky_blue_fill alpha({tint}, {alpha});\n"
        )
    }
}

#[cfg(test)]
mod tests {
    use skyarch_system::theme::Themes;

    use super::*;
    use crate::look::{KIT, token};

    #[test]
    fn the_files_are_what_the_tokens_make_of_them() {
        let root = workspace_root().join(FOLDER);
        let files = files().unwrap();
        for (file, text) in &files {
            assert!(
                fs::read_to_string(root.join(file)).is_ok_and(|there| there == *text),
                "{FOLDER}/{file} isn't of now's tokens and gtk3.css: run `cargo xtask look`"
            );
        }
        // None that is no longer made.
        let there = fs::read_dir(&root).unwrap().count();
        let made: BTreeSet<_> = files
            .iter()
            .filter_map(|(f, _)| f.split('/').next())
            .collect();
        assert_eq!(there, made.len());
    }

    #[test]
    fn blue_is_the_stylesheets_own() {
        let accents = accents().unwrap();
        let blue = accents.iter().find(|accent| accent.id == "blue").unwrap();
        for dark in [false, true] {
            let css = blue.css(dark);
            for name in ["solid", "blue"] {
                let kit = token(KIT, name, dark).unwrap();
                assert!(css.contains(&format!("sky_{name} {kit};")), "{css}");
            }
        }
    }

    /// The shell names a theme by the scheme and the accent: each has to be here.
    #[test]
    fn the_shell_finds_each_of_them() {
        let files = files().unwrap();
        for accent in accents().unwrap() {
            for scheme in ["prefer-dark", "prefer-light", "default"] {
                for look in [true, false] {
                    let name = Themes::name(scheme, &accent.id, look);
                    let file = format!("{name}/gtk-3.0/gtk.css");
                    assert!(files.iter().any(|(there, _)| *there == file), "{file}");
                }
            }
        }
    }

    /// Plain GTK 4 programs, skyarch's own windows among them, take the theme of this name too if it has one for them.
    #[test]
    fn there_is_nothing_for_gtk_4() {
        assert!(
            files()
                .unwrap()
                .iter()
                .all(|(f, _)| f.contains("/gtk-3.0/"))
        );
    }
}
