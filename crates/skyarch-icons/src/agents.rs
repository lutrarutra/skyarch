//! The person's own pictures of the agents, which win over those that come with skyarch.
//!
//! They lie in `skyarch/agent-icons` of the person's data, each by its agent's name: `codex.svg`, or `codex.png`. Anything
//! may have been put there, so they are checked like the pictures of a set, and what programs show is a copy.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::picture::{Kind, Picture};
use crate::sets::data;

/// Where the person puts them; None without a home folder.
pub fn folder() -> Option<PathBuf> {
    Some(data()?.join("skyarch/agent-icons"))
}

/// The name of an icon that is made of the person's picture of `agent`: no theme has one like it.
fn icon_name(agent: &str) -> String {
    format!("skyarch-own-agent-{agent}")
}

/// Copies what is good of `from` to `to`, which can then be a search path of an icon theme. Tells the name of the icon of
/// each agent that has one.
pub fn copy(from: &Path, to: &Path) -> io::Result<BTreeMap<String, String>> {
    let mut pictures = BTreeMap::new();
    let entries = match fs::read_dir(from) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(e),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let known = |kind: &Kind| path.extension().is_some_and(|e| e == kind.ending());
        let Some(agent) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
        if !Kind::ALL.iter().any(known) || !agent.chars().all(plain) {
            continue;
        }
        match Picture::from_file(&path) {
            // Of two for the same agent, the drawing.
            Ok(picture) if picture.kind() == Kind::Svg => {
                pictures.insert(agent.to_owned(), picture);
            }
            Ok(picture) => {
                pictures.entry(agent.to_owned()).or_insert(picture);
            }
            Err(why) => eprintln!("skyarch-icons: {}: {why}", path.display()),
        }
    }
    if pictures.is_empty() {
        return Ok(BTreeMap::new());
    }
    fs::create_dir_all(to)?;
    let mut names = BTreeMap::new();
    for (agent, picture) in pictures {
        let name = icon_name(&agent);
        // Another program of skyarch's may be reading it.
        let new = to.join(format!(".{name}-{}", std::process::id()));
        fs::write(&new, picture.bytes())?;
        fs::rename(&new, to.join(format!("{name}.{}", picture.kind().ending())))?;
        // One of the other kind from before could be taken for it.
        for other in Kind::ALL.into_iter().filter(|k| *k != picture.kind()) {
            let _ = fs::remove_file(to.join(format!("{name}.{}", other.ending())));
        }
        names.insert(agent, name);
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture::tests::a_png;

    const DRAWN: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><path d="M0 0h9v9z"/></svg>"##;

    #[test]
    fn an_own_picture_is_copied_once_it_is_checked() {
        let root = tempfile::tempdir().unwrap();
        let (from, to) = (root.path().join("from"), root.path().join("to"));
        assert!(copy(&from, &to).unwrap().is_empty());
        fs::create_dir(&from).unwrap();
        let bad = r#"<svg xmlns="http://www.w3.org/2000/svg"><script/></svg>"#;
        for (file, text) in [
            ("codex.svg", DRAWN),
            ("pi.svg", bad),
            ("Not A Name.svg", DRAWN),
            ("notes.txt", DRAWN),
        ] {
            fs::write(from.join(file), text).unwrap();
        }
        fs::write(from.join("codex.png"), a_png(64, 64)).unwrap();
        fs::write(from.join("claude-code.png"), a_png(64, 64)).unwrap();
        let names = copy(&from, &to).unwrap();
        assert_eq!(
            names.keys().collect::<Vec<_>>(),
            ["claude-code", "codex"],
            "neither the script nor the others"
        );
        let mut there: Vec<_> = (fs::read_dir(&to).unwrap())
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        there.sort();
        assert_eq!(
            there,
            [
                "skyarch-own-agent-claude-code.png",
                "skyarch-own-agent-codex.svg"
            ]
        );
        // The drawing became a PNG.
        fs::remove_file(from.join("codex.svg")).unwrap();
        copy(&from, &to).unwrap();
        assert!(!to.join("skyarch-own-agent-codex.svg").exists());
        assert!(to.join("skyarch-own-agent-codex.png").exists());
    }
}
