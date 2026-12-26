//! Everything on the settings' pages is either in what the agent can change when it is asked
//! (`skyarch_tools::settings::SETTINGS`), or left to the person, with the reason (`THEIRS`), or it is here, as no
//! setting at all. A new row or button is in none of them, and this fails until somebody decides which it is.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use skyarch_tools::settings::{SETTINGS, THEIRS};

/// What makes a row or a button, and how many arguments come before its name.
const MAKES: [(&str, usize); 11] = [
    ("Row::new(", 0),
    ("DownloadRow::new(", 0),
    ("RadioCards::new(", 0),
    ("row(", 0),
    ("switch(", 1),
    ("ui::button(", 0),
    ("ui::button_with_icon(", 1),
    ("ui::icon_button(", 1),
    ("confirm_button(", 1),
    ("add_action(", 0),
    ("checkbox(", 0),
];

/// Files that are no page of the settings: the bar's panel, the window around the pages, and a list of what apps used.
const OTHERS: [&str; 7] = ["panel", "window", "lib", "main", "logo", "usage", "press"];

/// What only shows something, goes elsewhere, or belongs to a dialog that is open already.
const NOTHING_TO_SET: &[&str] = &[
    // Shows something, or goes to another place.
    "about: <&change.name>",
    "power: Charge",
    "power: Health",
    "power: <&other.name>",
    "updates: <&one.title>",
    "icons: All sets",
    "icon_drafts: All sets",
    "agents: <&format!>",
    "network: <&format!>",
    "network: <name>",
    "shortcuts: <&other.description>",
    // Tries or looks for something while the page is open.
    "sound: Test the microphone",
    "sound: Test",
    "voice: Stop",
    "network: Look for networks",
    "network: Cancel",
    "editor: Cancel",
    "pieces: Try again",
    "api: Try again",
    // Makes rows whose names are above, or a part of one.
    "api: <model>",
    "bluetooth: <device>",
    "display: <name>",
    "downloads: <model>",
    "features: <feature>",
    "icons: <name>",
    "keyboard: <name>",
    "shortcuts: <line>",
    "skills: <skill>",
];

#[test]
fn every_setting_is_reachable_by_the_agent_or_says_why_not() {
    let on_pages = on_pages();
    let known: BTreeSet<&str> = (SETTINGS.iter().flat_map(|s| s.rows))
        .chain(THEIRS.iter().flat_map(|t| t.rows))
        .chain(NOTHING_TO_SET)
        .copied()
        .collect();
    let on_pages: BTreeSet<&str> = on_pages.iter().map(String::as_str).collect();
    let new: Vec<&&str> = on_pages.difference(&known).collect();
    assert!(
        new.is_empty(),
        "these are on a page of the settings, and the agent can neither change them nor say why it can't. Add them \
         to a setting's `rows` in skyarch-tools/src/settings.rs, to THEIRS there, or to the list here: {new:#?}"
    );
    let gone: Vec<&&str> = known.difference(&on_pages).collect();
    assert!(gone.is_empty(), "these are on no page any more: {gone:#?}");
}

/// Every row and button of the pages, as `page: name`; a name that is worked out as `page: <how>`.
fn on_pages() -> BTreeSet<String> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    collect(&src, &mut files);
    let mut found = BTreeSet::new();
    for file in files {
        let page = file.strip_prefix(&src).unwrap().iter().next().unwrap();
        let page = page.to_str().unwrap().trim_end_matches(".rs");
        if OTHERS.contains(&page) {
            continue;
        }
        let text = fs::read_to_string(&file).unwrap();
        let text = text.split("#[cfg(test)]").next().unwrap();
        for (makes, before) in MAKES {
            for (at, _) in text.match_indices(makes) {
                let begins = text[..at].chars().next_back();
                // Another function's name, or where it is made.
                if begins.is_some_and(|c| c.is_alphanumeric() || c == '_')
                    || text[..at].ends_with("fn ")
                    || makes == "switch(" && !text[at + makes.len()..].trim_start().starts_with('&')
                {
                    continue;
                }
                if let Some(name) = argument(&text[at + makes.len()..], before) {
                    found.insert(format!("{page}: {name}"));
                }
            }
        }
    }
    found
}

fn collect(folder: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        match path.is_dir() {
            true => collect(&path, files),
            false if path.extension().is_some_and(|e| e == "rs") => files.push(path),
            false => {}
        }
    }
}

/// The argument after `before` others: what a string says, or `<…>` for anything else.
fn argument(text: &str, before: usize) -> Option<String> {
    let mut text = text;
    for _ in 0..before {
        text = text.split_once(',')?.1;
    }
    let text = text.trim_start();
    if let Some(string) = text.strip_prefix('"') {
        return Some(string.split('"').next()?.to_owned());
    }
    let end = text.find([',', '(', ')'])?;
    Some(format!("<{}>", text[..end].trim()))
}
