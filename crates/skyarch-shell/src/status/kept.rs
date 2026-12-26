//! Which background apps the person wants in the bar all the time: the tray's IDs (program and icon), one
//! on each line of `$XDG_CONFIG_HOME/skyarch/tray`. Without GTK.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// More than anyone pins: a longer file isn't one of these.
const MOST: usize = 200;

pub fn load() -> Vec<String> {
    let text = file().and_then(|file| fs::read_to_string(file).ok());
    text.map(|text| parse(&text)).unwrap_or_default()
}

pub fn save(pins: &[String]) -> io::Result<()> {
    let file = file().ok_or_else(|| io::Error::other("no home directory"))?;
    write(&file, pins)
}

fn write(file: &Path, pins: &[String]) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut text =
        String::from("# The background apps always shown in skyarch's bar: program/icon.\n");
    for pin in pins {
        text.push_str(pin);
        text.push('\n');
    }
    // Replaced in one rename, so a reader never sees half a file.
    let partial = file.with_extension("new");
    fs::write(&partial, text)?;
    fs::rename(partial, file)
}

fn parse(text: &str) -> Vec<String> {
    let mut pins: Vec<String> = Vec::new();
    for line in text.lines().map(str::trim).take(MOST) {
        if can_be(line) && !pins.iter().any(|pin| pin == line) {
            pins.push(line.to_owned());
        }
    }
    pins
}

/// Whether an app can be known again by this ID: one that tells neither its program nor a name for its
/// icon can't.
pub fn can_be(id: &str) -> bool {
    let known = id
        .split_once('/')
        .is_some_and(|(program, _)| !program.is_empty());
    known && !id.starts_with('#')
}

/// `pins` with this one, at the end, or without it.
pub fn with(pins: &[String], id: &str, pinned: bool) -> Vec<String> {
    let mut pins: Vec<String> = pins.iter().filter(|pin| *pin != id).cloned().collect();
    if pinned && can_be(id) && pins.len() < MOST {
        pins.push(id.to_owned());
    }
    pins
}

fn file() -> Option<PathBuf> {
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(config.join("skyarch/tray"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_come_back() {
        let folder = env::temp_dir().join(format!("skyarch-kept-{}", std::process::id()));
        let file = folder.join("skyarch/tray");
        let pins = with(&[], "Discord/chrome_1", true);
        let pins = with(&pins, "org.telegram.desktop/tray", true);
        write(&file, &pins).unwrap();
        assert_eq!(parse(&fs::read_to_string(&file).unwrap()), pins);
        assert_eq!(with(&pins, "Discord/chrome_1", false), pins[1..]);
        assert_eq!(with(&pins, "Discord/chrome_1", true).len(), 2);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn what_names_no_program_is_not_kept() {
        assert_eq!(parse("# a/b\n\n a/b \na/b\n/x\nword\n"), ["a/b"]);
        assert_eq!(with(&[], "/icon", true), [""; 0]);
    }
}
