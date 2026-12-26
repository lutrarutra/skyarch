//! That the two agents are called by their names (docs/architecture.md, "The two agents, and what we call them"), and
//! not as they were called before.

use std::path::Path;
use std::process::Command;
use std::{fs, io};

use crate::Result;

const KINDS: [&str; 3] = ["coding", "desktop", "development"];
/// What isn't looked at: trials and the first plan stay as they were written.
const LEFT: [&str; 2] = ["spikes/", "docs/plan.md"];
/// How often a file has one all the same: what people may say when they ask for the setting.
const MAY: [(&str, usize); 2] = [
    ("crates/skyarch-tools/src/settings.rs", 2),
    ("crates/skyarchd/src/settings.rs", 1),
];

/// Fails with each place in the files Git knows that has an old name.
pub fn check(root: &Path) -> Result {
    let listed = Command::new("git")
        .args(["ls-files", "-z"])
        .current_dir(root)
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if !listed.status.success() {
        eprintln!("xtask: no Git repository: the agents' names aren't checked");
        return Ok(());
    }
    let mut wrong = Vec::new();
    for file in String::from_utf8_lossy(&listed.stdout).split_terminator('\0') {
        if LEFT.iter().any(|left| file.starts_with(left)) {
            continue;
        }
        let text = match fs::read_to_string(root.join(file)) {
            Ok(text) => text,
            // A picture, a link to a folder, or deleted since.
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) if e.kind() == io::ErrorKind::InvalidData => continue,
            Err(e) if e.kind() == io::ErrorKind::IsADirectory => continue,
            Err(e) => return Err(format!("{file}: {e}")),
        };
        let old = old_names(&text);
        let may = MAY.iter().find(|(name, _)| *name == file);
        if old.len() > may.map_or(0, |(_, times)| *times) {
            wrong.extend(old.iter().map(|line| format!("{file}:{line}")));
        }
    }
    if wrong.is_empty() {
        return Ok(());
    }
    Err(format!(
        "say system agent or developer agent (docs/architecture.md, \"The two agents\"):\n{}",
        wrong.join("\n")
    ))
}

/// The lines of `text` where one begins, also one that goes on in the next line of a comment or a string.
fn old_names(text: &str) -> Vec<usize> {
    let words = text.lines().enumerate().flat_map(|(at, line)| {
        let is_mark = |word: &&str| !word.chars().all(|c| "/!#*-\\".contains(c));
        let words = line.split_whitespace().filter(is_mark);
        words.map(move |word| (at + 1, word.to_lowercase()))
    });
    let words: Vec<(usize, String)> = words.collect();
    let is_old = |two: &&[(usize, String)]| {
        let kind = two[0].1.trim_start_matches(|c: char| !c.is_alphanumeric());
        KINDS.contains(&kind) && two[1].1.starts_with("agent")
    };
    words
        .windows(2)
        .filter(is_old)
        .map(|two| two[0].0)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_name_is_found_also_over_two_lines() {
        let old =
            |kind: &str, between: &str| old_names(&format!("a\nthe \"{kind}{between}agents, b"));
        for kind in KINDS {
            for between in [" ", "\n", "\n//! ", " \\\n      ", "\n# "] {
                assert_eq!(old(kind, between), [2], "{kind}{between:?}");
            }
        }
        assert!(old("Developer", " ").is_empty() && old("system", " ").is_empty());
        assert!(old_names("packages/coding-agent/docs and its coding. Agents").is_empty());
    }
}
