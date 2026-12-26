//! What the card suggests as you type: settings pages, apps and files that match the first words
//! of what you write, so "change settings disp" offers the display settings before you ask. Enter
//! still asks the agent; a suggestion is only opened when chosen.
//!
//! Only a text of one or two words is a search ([`words`]): with a third it is a message, and nothing
//! is suggested any more. A verb that opens it doesn't count, nor do the little words right after
//! that, so "open the display settings" still is one.
//!
//! Each word is matched on its own, with the same matching as everywhere else in skyarch
//! (`skyarch_apps`, the app search of the daemon and the Apps menu), and each has to match: the second
//! word narrows what the first found. Little words ("change", "open", "the") match nothing and are
//! left out. A word like "settings" is a hint rather than a name: it ranks settings pages first, but
//! needn't match, and a page has to match another word to be shown. Only when no app and no page
//! matches so are they matched loosely, as the Apps menu does (`vsc` or `vs code` for "Visual Studio
//! Code"), from [`LOOSE_LEAST`] letters on; the daemon never does, since it opens what it finds.
//!
//! The sources:
//! - Settings pages: hidden desktop entries in the `Settings` category, the way settings apps
//!   offer their pages (GNOME Settings has one per page, such as `gnome-display-panel.desktop`).
//! - Apps: the entries menus show.
//! - Files: the recently used ones (`recently-used.xbel`, which GTK and most apps keep), and what
//!   is in Downloads and Documents, matched by name.
//!
//! - Skills: those there are, by their names, IDs and the phrases that load them. One that is chosen is written
//!   into the field, for the person to add to and send. After a slash they are listed alone (`skills`).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gtk::glib;
use skyarch_apps::{App, Apps};
use skyarch_skills::Listed;

use super::skills;

/// The most suggestions of one kind.
const PER_KIND: usize = 3;
/// The fewest letters that match apps loosely: more than the Apps menu needs, since the first word of
/// a message is matched too.
const LOOSE_LEAST: usize = 3;
/// How long the list of files is used before it is read again.
const FILES_FRESH: Duration = Duration::from_secs(10);
/// The most recently used files read.
const RECENT: usize = 200;
/// The most entries read from one folder.
const FOLDER_ENTRIES: usize = 500;

/// The most words of a search, without the verb it may open with.
const WORDS: usize = 2;
/// The verbs a search may open with.
const VERBS: &[&str] = &[
    "change", "go", "launch", "open", "run", "set", "show", "start", "turn",
];
/// What may stand between such a verb and what it is about ("go to", "turn off the").
const AFTER_VERB: &[&str] = &["a", "an", "me", "my", "off", "on", "the", "to", "up"];
/// Words that say what to do, not what with.
const FILLER: &[&str] = &[
    "a", "an", "and", "change", "do", "for", "go", "how", "i", "in", "is", "it", "launch", "me",
    "my", "of", "off", "on", "open", "please", "run", "set", "show", "start", "that", "the",
    "this", "to", "turn", "up", "want", "what", "whats", "with",
];
/// Words that ask for settings.
const SETTINGSY: &[&str] = &[
    "settings",
    "setting",
    "preferences",
    "prefs",
    "config",
    "configure",
    "configuration",
    "system",
];

/// What a suggestion is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Setting,
    App,
    File,
    Skill,
}

impl Kind {
    /// Its group's name, over the suggestions of the kind.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Setting => "Settings",
            Kind::App => "Apps",
            Kind::File => "Files",
            Kind::Skill => "Skills",
        }
    }
}

/// What choosing a suggestion opens, or puts in the field.
#[derive(Debug, Clone)]
pub enum Target {
    /// An app, or a settings page (an app's entry that opens the page).
    App(Box<App>),
    /// A file, or a folder, in the default app for it.
    File { path: PathBuf, folder: bool },
    /// A skill: its name goes into the field.
    Skill(Box<Listed>),
    /// A page of the settings.
    Page(&'static str),
    /// A skill that a developer agent is to write.
    Written,
}

#[derive(Debug, Clone)]
pub struct Suggestion {
    pub kind: Kind,
    pub title: String,
    /// The line under the title: what it is, or where.
    pub detail: String,
    /// The parts of `title` the words matched, as byte ranges.
    pub marks: Vec<(usize, usize)>,
    pub target: Target,
}

/// The words to search for in the lowercase `text`, without a verb it opens with; `None` when these
/// are too many, and it is a message.
fn words(text: &str) -> Option<Vec<&str>> {
    let mut words: Vec<&str> = text.split_whitespace().collect();
    if words.first().is_some_and(|word| VERBS.contains(word)) {
        let little = words[1..]
            .iter()
            .take_while(|word| AFTER_VERB.contains(word))
            .count();
        words.drain(..=little);
    }
    (words.len() <= WORDS).then_some(words)
}

/// Whether `text` may be a search: it isn't empty, and no message yet.
pub fn is_search(text: &str) -> bool {
    !text.trim().is_empty() && words(&text.to_lowercase()).is_some()
}

/// The words of what was typed that can match something.
#[derive(Debug, Default, PartialEq)]
struct Query {
    /// Those that name what is looked for: each has to match.
    names: Vec<String>,
    /// Those that ask for settings ("settings", "preferences").
    hints: Vec<String>,
}

impl Query {
    fn new(text: &str) -> Query {
        let lower = text.to_lowercase();
        let mut query = Query::default();
        for word in words(&lower).unwrap_or_default() {
            let terms = word
                .split(|c: char| !c.is_alphanumeric())
                .filter(|term| !term.is_empty() && !FILLER.contains(term));
            for term in terms {
                // After a name, "sett" is on its way to "settings".
                let hint = SETTINGSY.iter().any(|settings| {
                    *settings == term || (!query.names.is_empty() && settings.starts_with(term))
                });
                if hint {
                    query.hints.push(term.to_owned());
                } else {
                    query.names.push(term.to_owned());
                }
            }
        }
        query
    }

    fn is_empty(&self) -> bool {
        self.names.is_empty() && self.hints.is_empty()
    }

    fn terms(&self) -> impl Iterator<Item = &String> {
        self.names.iter().chain(&self.hints)
    }

    /// How well what `score` knows matches: every name has to, and a hint counts if it does. Hints
    /// alone are names too.
    fn rank(&self, score: impl Fn(&str) -> Option<i32>) -> Option<Rank> {
        let mut rank = Rank { hits: 0, score: 0 };
        for name in &self.names {
            rank.hits += 1;
            rank.score += score(name)?;
        }
        for found in self.hints.iter().filter_map(|hint| score(hint)) {
            rank.hits += 1;
            rank.score += found;
        }
        (rank.hits > 0).then_some(rank)
    }
}

/// How well something matches: how many words, then how well.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Rank {
    hits: usize,
    score: i32,
}

/// The files to search: read once, then again when older than [`FILES_FRESH`].
#[derive(Default)]
pub struct Files {
    entries: Vec<FileEntry>,
    read: Option<Instant>,
}

#[derive(Debug, Clone)]
struct FileEntry {
    path: PathBuf,
    name: String,
    /// Where it is, for people: `~/Downloads`.
    place: String,
    folder: bool,
    recent: bool,
}

impl Files {
    fn fresh(&mut self) -> &[FileEntry] {
        if self.read.is_none_or(|read| read.elapsed() > FILES_FRESH) {
            self.entries = read_files();
            self.read = Some(Instant::now());
        }
        &self.entries
    }
}

/// The suggestions for `text`, grouped by kind: the best kind first, each best first.
pub fn suggest(text: &str, apps: &Apps, files: &mut Files) -> Vec<Suggestion> {
    let query = Query::new(text);
    if query.is_empty() {
        return Vec::new();
    }
    let mut found = from_apps(&query, apps);
    found.extend(from_files(&query, files.fresh()));
    found.extend(from_skills(&query, &skills::known()));
    group(found)
}

/// Orders by kind (the kind with the best match first), and within a kind by rank, keeping
/// [`PER_KIND`] of each.
fn group(mut found: Vec<(Rank, Suggestion)>) -> Vec<Suggestion> {
    found.sort_by(|(a, x), (b, y)| b.cmp(a).then_with(|| x.title.cmp(&y.title)));
    let mut kinds: Vec<Kind> = Vec::new();
    for (_, suggestion) in &found {
        if !kinds.contains(&suggestion.kind) {
            kinds.push(suggestion.kind);
        }
    }
    kinds
        .into_iter()
        .flat_map(|kind| {
            found
                .iter()
                .filter(move |(_, s)| s.kind == kind)
                .take(PER_KIND)
                .map(|(_, s)| s.clone())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The apps and settings pages that match, or when none does, those that match loosely.
fn from_apps(query: &Query, apps: &Apps) -> Vec<(Rank, Suggestion)> {
    let found = matching(query, apps, false);
    if found.is_empty() {
        matching(query, apps, true)
    } else {
        found
    }
}

fn matching(query: &Query, apps: &Apps, loosely: bool) -> Vec<(Rank, Suggestion)> {
    // Loosely, the names are one: "vs code".
    let whole = query.names.concat();
    if loosely && whole.chars().count() < LOOSE_LEAST {
        return Vec::new();
    }
    let mut found = Vec::new();
    for app in apps.all() {
        let settings = app
            .categories
            .iter()
            .any(|c| c.eq_ignore_ascii_case("settings"));
        let page = settings && app.no_display;
        if app.no_display && !page {
            continue;
        }
        let rank = if loosely {
            app.fuzzy_score(&whole).map(|score| Rank { hits: 1, score })
        } else {
            // "settings" names no page: every page is one.
            query.rank(|term| {
                let hint = query.hints.iter().any(|hint| hint == term);
                app.score(term).filter(|_| !(page && hint))
            })
        };
        let Some(mut rank) = rank else {
            continue;
        };
        if page && !query.hints.is_empty() {
            rank.hits += 1;
        }
        let (kind, detail) = if page {
            let what = app.generic_name.clone().unwrap_or_default();
            let detail = if what.is_empty() || what == app.name {
                "Settings".to_owned()
            } else {
                format!("Settings · {what}")
            };
            (Kind::Setting, detail)
        } else {
            let what = app.generic_name.clone().unwrap_or_else(|| "App".to_owned());
            (Kind::App, what)
        };
        // A loose match marks its scattered letters.
        let marks = if loosely {
            skyarch_apps::fuzzy::locate(&app.name, &whole)
                .map(|(_, ranges)| merge(ranges))
                .unwrap_or_default()
        } else {
            marks(&app.name, query.terms())
        };
        found.push((
            rank,
            Suggestion {
                kind,
                marks,
                title: app.name.clone(),
                detail,
                target: Target::App(Box::new(app.clone())),
            },
        ));
    }
    found
}

fn from_skills(query: &Query, skills: &[Listed]) -> Vec<(Rank, Suggestion)> {
    let found = skills.iter().filter_map(|skill| {
        let known = [&skill.name, &skill.id].into_iter().chain(&skill.triggers);
        let known: Vec<String> = known.map(|words| words.to_lowercase()).collect();
        let rank = query.rank(|term| {
            known
                .iter()
                .any(|words| word_start(words, term).is_some())
                .then_some(35)
        })?;
        let suggestion = Suggestion {
            kind: Kind::Skill,
            marks: marks(&skill.name, query.terms()),
            title: skill.name.clone(),
            detail: skills::about(skill),
            target: Target::Skill(Box::new(skill.clone())),
        };
        Some((rank, suggestion))
    });
    found.collect()
}

fn from_files(query: &Query, files: &[FileEntry]) -> Vec<(Rank, Suggestion)> {
    files
        .iter()
        .filter_map(|file| {
            let lower = file.name.to_lowercase();
            let score = if file.recent { 40 } else { 30 };
            let rank = query.rank(|term| names(&lower, term).then_some(score));
            rank.map(|rank| {
                let detail = if file.recent {
                    format!("{} · recently used", file.place)
                } else {
                    file.place.clone()
                };
                (
                    rank,
                    Suggestion {
                        kind: Kind::File,
                        marks: marks(&file.name, query.terms()),
                        title: file.name.clone(),
                        detail,
                        target: Target::File {
                            path: file.path.clone(),
                            folder: file.folder,
                        },
                    },
                )
            })
        })
        .collect()
}

/// Whether the lowercase `name` has `term` at the start of one of its words (`disp` in
/// `monitor-display.md`), or anywhere when `term` is long enough to mean it.
fn names(name: &str, term: &str) -> bool {
    word_start(name, term).is_some() || (term.chars().count() >= 4 && name.contains(term))
}

/// Where `term` starts a word of the lowercase `text`, as a byte offset.
fn word_start(text: &str, term: &str) -> Option<usize> {
    text.match_indices(term).map(|(at, _)| at).find(|&at| {
        text[..at]
            .chars()
            .next_back()
            .is_none_or(|before| !before.is_alphanumeric())
    })
}

/// The parts of `title` that the terms match at the start of a word, merged, as byte ranges.
fn marks<'a>(title: &str, terms: impl Iterator<Item = &'a String>) -> Vec<(usize, usize)> {
    let lower = title.to_lowercase();
    // Offsets in the lowercase text only fit the title when lowercasing kept the lengths.
    if lower.len() != title.len() {
        return Vec::new();
    }
    let ranges: Vec<(usize, usize)> = terms
        .filter_map(|term| word_start(&lower, term).map(|at| (at, at + term.len())))
        .collect();
    merge(ranges)
}

/// Byte ranges in order, those that overlap or touch merged.
fn merge(mut ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    ranges.sort();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in ranges {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

/// The recently used files, then what is in Downloads and Documents, each once.
fn read_files() -> Vec<FileEntry> {
    let home = glib::home_dir();
    let mut entries: Vec<FileEntry> = Vec::new();
    let recent = glib::user_data_dir().join("recently-used.xbel");
    if let Ok(text) = std::fs::read_to_string(&recent) {
        for path in recent_files(&text).into_iter().take(RECENT) {
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            if let Some(entry) = entry(&path, &home, meta.is_dir(), true) {
                entries.push(entry);
            }
        }
    }
    for (which, usual) in [
        (glib::UserDirectory::Downloads, "Downloads"),
        (glib::UserDirectory::Documents, "Documents"),
    ] {
        // Without `user-dirs.dirs` (no xdg-user-dirs), the folder by its usual name, if there is
        // one; never the home folder itself.
        let Some(dir) = glib::user_special_dir(which)
            .filter(|dir| *dir != home)
            .or_else(|| Some(home.join(usual)).filter(|dir| dir.is_dir()))
        else {
            continue;
        };
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for item in read.flatten().take(FOLDER_ENTRIES) {
            let path = item.path();
            let hidden = item.file_name().to_string_lossy().starts_with('.');
            if hidden || entries.iter().any(|e| e.path == path) {
                continue;
            }
            let folder = item.file_type().is_ok_and(|t| t.is_dir());
            if let Some(entry) = entry(&path, &home, folder, false) {
                entries.push(entry);
            }
        }
    }
    entries
}

fn entry(path: &Path, home: &Path, folder: bool, recent: bool) -> Option<FileEntry> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    let parent = path.parent()?;
    let place = match parent.strip_prefix(home) {
        Ok(inside) if inside.as_os_str().is_empty() => "~".to_owned(),
        Ok(inside) => format!("~/{}", inside.display()),
        Err(_) => parent.display().to_string(),
    };
    Some(FileEntry {
        path: path.to_owned(),
        name,
        place,
        folder,
        recent,
    })
}

/// The local files a `recently-used.xbel` lists, the most recently changed first.
fn recent_files(xbel: &str) -> Vec<PathBuf> {
    let mut found: Vec<(String, PathBuf)> = xbel
        .split("<bookmark ")
        .skip(1)
        .filter_map(|tag| {
            let tag = &tag[..tag.find('>')?];
            let href = unescape(attribute(tag, "href")?);
            let modified = attribute(tag, "modified").unwrap_or_default().to_owned();
            let (path, _) = glib::filename_from_uri(&href).ok()?;
            Some((modified, path))
        })
        .collect();
    // ISO 8601 times sort as text.
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(_, path)| path).collect()
}

/// The value of the XML attribute `name` in `tag`, as written.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("{name}=\"");
    let at = tag.match_indices(&key).map(|(at, _)| at).find(|&at| {
        tag[..at]
            .chars()
            .next_back()
            .is_none_or(char::is_whitespace)
    })?;
    let rest = &tag[at + key.len()..];
    Some(&rest[..rest.find('"')?])
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apps() -> (tempfile_dir::Dir, Apps) {
        let dir = tempfile_dir::Dir::new();
        dir.write(
            "gnome-display-panel.desktop",
            "[Desktop Entry]\nType=Application\nName=Displays\nExec=gnome-control-center display\n\
             NoDisplay=true\nCategories=GTK;GNOME;Settings;HardwareSettings;\n\
             Keywords=Panel;Projector;Resolution;Monitor;\n",
        );
        dir.write(
            "gnome-sound-panel.desktop",
            "[Desktop Entry]\nType=Application\nName=Sound\nExec=gnome-control-center sound\n\
             NoDisplay=true\nCategories=GTK;GNOME;Settings;HardwareSettings;\n",
        );
        dir.write(
            "org.gnome.Settings.desktop",
            "[Desktop Entry]\nType=Application\nName=Settings\nExec=gnome-control-center\n\
             Categories=GTK;GNOME;Settings;\n",
        );
        dir.write(
            "firefox.desktop",
            "[Desktop Entry]\nType=Application\nName=Firefox\nGenericName=Web Browser\n\
             Exec=firefox %u\nCategories=Network;WebBrowser;\n",
        );
        dir.write(
            "hidden.desktop",
            "[Desktop Entry]\nType=Application\nName=Display helper\nExec=helper\nNoDisplay=true\n",
        );
        let apps = Apps::load_from([dir.path().to_owned()]);
        (dir, apps)
    }

    fn file(name: &str, recent: bool) -> FileEntry {
        FileEntry {
            path: PathBuf::from("/home/u/Downloads").join(name),
            name: name.into(),
            place: "~/Downloads".into(),
            folder: false,
            recent,
        }
    }

    #[test]
    fn little_words_match_nothing_and_settings_is_a_hint() {
        let query = Query::new("Change the SETTINGS, disp!");
        assert_eq!(query.names, ["disp"]);
        assert_eq!(query.hints, ["settings"]);
        assert!(Query::new("open the").is_empty());
        // On its way to "settings", but only after a name.
        assert_eq!(Query::new("disp sett").hints, ["sett"]);
        assert_eq!(Query::new("sett").names, ["sett"]);
    }

    #[test]
    fn a_text_of_more_than_two_words_is_a_message() {
        for search in [
            "firefox",
            "display settings ",
            "open firefox",
            "Open the display settings",
            "go to downloads",
            "turn off the wi-fi",
            "show me my documents",
        ] {
            assert!(is_search(search), "{search:?}");
        }
        for message in [
            "",
            "  ",
            "firefox is slow",
            "open firefox and mail",
            "what is this",
            "display settings are wrong",
            "write a mail to Firefox, please",
        ] {
            assert!(!is_search(message), "{message:?}");
            assert!(Query::new(message).is_empty(), "{message:?}");
        }
    }

    #[test]
    fn every_word_has_to_match() {
        let (_dir, apps) = apps();
        let titles = |text: &str| -> Vec<String> {
            let found = group(from_apps(&Query::new(text), &apps));
            found.into_iter().map(|s| s.title).collect()
        };
        assert_eq!(titles("open firefox"), ["Firefox"]);
        assert_eq!(titles("firefox browser"), ["Firefox"]);
        assert!(titles("firefox crashes").is_empty());
        assert_eq!(titles("firefox settings"), ["Firefox"]);
        for typed in [
            "display s",
            "display sett",
            "display settings",
            "settings display",
        ] {
            assert_eq!(titles(typed), ["Displays"], "{typed:?}");
        }
        // Loosely the words are one.
        assert_eq!(titles("fire fx"), ["Firefox"]);
    }

    #[test]
    fn a_settings_page_comes_first_when_settings_are_asked_for() {
        let (_dir, apps) = apps();
        let files = vec![file("settings-backup.json", false), file("notes.txt", true)];
        let mut found = from_apps(&Query::new("change settings disp"), &apps);
        found.extend(from_files(&Query::new("change settings disp"), &files));
        let shown = group(found);
        let titles: Vec<(&str, Kind)> = shown.iter().map(|s| (s.title.as_str(), s.kind)).collect();
        assert_eq!(titles, [("Displays", Kind::Setting),]);
        assert_eq!(shown[0].marks, [(0, 4)]);
        assert_eq!(shown[0].detail, "Settings");
        // "settings" alone names no page; a hidden entry outside settings never shows.
        let alone = group(from_apps(&Query::new("settings"), &apps));
        assert!(alone.iter().all(|s| s.kind == Kind::App));
        assert!(
            group(from_apps(&Query::new("display"), &apps))
                .iter()
                .all(|s| s.title != "Display helper")
        );
    }

    #[test]
    fn an_app_matches_by_name_or_kind() {
        let (_dir, apps) = apps();
        let shown = group(from_apps(&Query::new("open the browser"), &apps));
        assert_eq!(shown[0].title, "Firefox");
        assert_eq!(shown[0].detail, "Web Browser");
        assert!(shown[0].marks.is_empty());
    }

    #[test]
    fn an_app_matches_loosely_when_none_does_strictly() {
        let (dir, apps) = apps();
        // The letters in order, from a word start: marked where they are.
        let shown = group(from_apps(&Query::new("frfx"), &apps));
        assert_eq!(shown[0].title, "Firefox");
        assert_eq!(shown[0].marks, [(0, 1), (2, 3), (4, 5), (6, 7)]);
        let shown = group(from_apps(&Query::new("open firefx"), &apps));
        assert_eq!(shown[0].marks, [(0, 5), (6, 7)]);
        // Short words match only strictly.
        assert!(group(from_apps(&Query::new("fx"), &apps)).is_empty());
        // A strict match keeps the loose ones away.
        dir.write(
            "outline.desktop",
            "[Desktop Entry]\nType=Application\nName=Solar Outline Utility\nExec=outline\n",
        );
        let apps = Apps::load_from([dir.path().to_owned()]);
        let titles = |text: &str| -> Vec<String> {
            let found = group(from_apps(&Query::new(text), &apps));
            found.into_iter().map(|s| s.title).collect()
        };
        assert_eq!(titles("sout"), ["Solar Outline Utility"]);
        assert_eq!(titles("sou"), ["Sound"]);
    }

    #[test]
    fn a_file_matches_at_the_start_of_a_word() {
        assert!(names("monitor-setup.md", "set"));
        assert!(names("monitor-setup.md", "monitor"));
        assert!(!names("monitor-setup.md", "it"));
        assert!(names("screenshot.png", "shot"));
        assert_eq!(
            marks("bbc-headlines.txt", ["head".into(), "bbc".into()].iter()),
            [(0, 3), (4, 8)]
        );
    }

    #[test]
    fn a_skill_matches_by_its_name_and_its_phrases() {
        let mut skill = skills::tests::skill("morning-routine", "Morning routine", true);
        skill.triggers = vec!["good day".into()];
        let titles = |text: &str| -> Vec<String> {
            let found = group(from_skills(&Query::new(text), std::slice::from_ref(&skill)));
            found.into_iter().map(|s| s.title).collect()
        };
        for typed in ["morn", "routine", "run routine", "good day"] {
            assert_eq!(titles(typed), ["Morning routine"], "{typed}");
        }
        assert!(titles("outine").is_empty() && titles("morning coffee").is_empty());
    }

    #[test]
    fn recent_files_are_read_newest_first() {
        let xbel = r#"<?xml version="1.0"?>
<xbel version="1.0">
  <bookmark href="file:///home/u/Old%20notes.txt" added="2026-01-01T00:00:00Z" modified="2026-01-01T00:00:00Z" visited="2026-01-01T00:00:00Z"></bookmark>
  <bookmark href="file:///home/u/new&amp;fresh.md" modified="2026-12-01T00:00:00Z"></bookmark>
  <bookmark href="https://example.com/" modified="2026-12-02T00:00:00Z"></bookmark>
</xbel>"#;
        assert_eq!(
            recent_files(xbel),
            [
                PathBuf::from("/home/u/new&fresh.md"),
                PathBuf::from("/home/u/Old notes.txt")
            ]
        );
    }

    /// A folder of its own for a test, removed afterwards.
    mod tempfile_dir {
        use std::path::{Path, PathBuf};

        pub struct Dir(PathBuf);

        impl Dir {
            pub fn new() -> Dir {
                use std::sync::atomic::{AtomicU32, Ordering};
                static NEXT: AtomicU32 = AtomicU32::new(0);
                let path = std::env::temp_dir().join(format!(
                    "skyarch-search-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                std::fs::create_dir_all(&path).unwrap();
                Dir(path)
            }

            pub fn path(&self) -> &Path {
                &self.0
            }

            pub fn write(&self, name: &str, text: &str) {
                std::fs::write(self.0.join(name), text).unwrap();
            }
        }

        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }
}
