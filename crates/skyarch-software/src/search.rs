//! Finding an app by its name, or by what it is for.
//!
//! A catalogue's own search matches names: "photo editor" doesn't find GIMP, which says that it
//! creates and manipulates images (docs/reports/appstream.md). So a query is matched three ways:
//! by the app's name, by the words of its texts in their stems ("editor" is "editing"), and by the
//! kinds of app people ask for ([`KINDS`]), which are the desktop's own categories. Between those that
//! fit, it counts how many people have rated an app (ratings.rs), so the best known of a kind are among
//! the first. No app is preferred by name.

use std::collections::HashSet;

use crate::catalogue::{Catalogue, Entry, Source};
use crate::is_app_id;

/// An app that was found, once for all the places it comes from.
#[derive(Debug, Clone, Copy)]
pub struct Found<'a> {
    pub entry: &'a Entry,
    /// The Arch package of the same app, where the entry is Flathub's.
    pub package: Option<&'a str>,
}

/// Words that say nothing about which app is meant.
const EMPTY: [&str; 31] = [
    "a",
    "an",
    "and",
    "any",
    "app",
    "application",
    "apps",
    "best",
    "can",
    "for",
    "free",
    "from",
    "good",
    "i",
    "install",
    "linux",
    "me",
    "my",
    "of",
    "on",
    "one",
    "or",
    "program",
    "software",
    "some",
    "that",
    "the",
    "to",
    "tool",
    "with",
    "your",
];

/// Kinds of app as people ask for them, in any form of the words, and the categories of those apps:
/// one of each group. The first kind whose words are all in the query counts, so the longer ones come
/// first.
const KINDS: &[(&[&str], &[&[&str]])] = &[
    (&["photo", "editor"], &[PICTURES]),
    (&["image", "editor"], &[PICTURES]),
    (&["picture", "editor"], &[PICTURES]),
    (
        &["video", "editor"],
        &[&["AudioVideoEditing"], &["Video", "AudioVideo"]],
    ),
    (&["audio", "editor"], &[&["Audio"]]),
    (&["sound", "editor"], &[&["Audio"]]),
    (
        &["code", "editor"],
        &[&["IDE", "TextEditor"], &["Development"]],
    ),
    (&["text", "editor"], &[&["TextEditor"]]),
    (
        &["video", "player"],
        &[&["Video", "AudioVideo"], &["Player", "Video"]],
    ),
    (
        &["music", "player"],
        &[&["Audio", "Music", "AudioVideo"], &["Player", "Music"]],
    ),
    (&["file", "manager"], &[&["FileManager"]]),
    (&["password", "manager"], &[&["Security"]]),
    (&["photo", "manager"], &[&["Photography"]]),
    (&["image", "viewer"], &[&["Viewer"], &["Graphics"]]),
    (&["photo", "viewer"], &[&["Viewer"], &["Graphics"]]),
    (&["pdf", "viewer"], &[&["Viewer"], &["Office", "Graphics"]]),
    (&["pdf", "reader"], &[&["Viewer"], &["Office", "Graphics"]]),
    (&["screen", "recorder"], &[&["Recorder"]]),
    (&["word", "processor"], &[&["WordProcessor", "Office"]]),
    (&["web", "browser"], &[&["WebBrowser"]]),
    (&["browser"], &[&["WebBrowser"]]),
    (&["ide"], &[&["IDE"]]),
    (&["email"], &[&["Email"]]),
    (&["mail"], &[&["Email"]]),
    (&["calendar"], &[&["Calendar"]]),
    (&["calculator"], &[&["Calculator"]]),
    (&["terminal"], &[&["TerminalEmulator"]]),
    (&["spreadsheet"], &[&["Spreadsheet"]]),
    (&["presentation"], &[&["Presentation"]]),
    (&["office"], &[&["Office"]]),
    (
        &["draw"],
        &[&["2DGraphics", "RasterGraphics", "VectorGraphics"]],
    ),
    (&["paint"], &[&["2DGraphics", "RasterGraphics"]]),
    (&["pdf"], &[&["Viewer"]]),
    (&["messenger"], &[&["InstantMessaging", "Chat"]]),
    (&["chat"], &[&["InstantMessaging", "Chat", "IRCClient"]]),
    (&["torrent"], &[&["P2P"]]),
    (&["backup"], &[&["Archiving"]]),
    (&["3d"], &[&["3DGraphics"]]),
    (&["music"], &[&["Audio", "Music", "AudioVideo"]]),
    (&["photo"], &[PICTURES]),
];
const PICTURES: &[&str] = &["Photography", "RasterGraphics", "2DGraphics"];

/// What a word of the query is worth, by where it is found.
const IN_NAME: f64 = 10.0;
const BEGINS_NAME: f64 = 7.0;
const IN_KEYWORDS: f64 = 6.0;
const IN_SUMMARY: f64 = 6.0;
const IN_DESCRIPTION: f64 = 2.5;
/// What it is worth that the app is of the kind asked for.
const OF_KIND: f64 = 9.0;
/// What it is worth that the query is the app's whole name, and what that is worth where the name
/// is only a kind of app: a terminal called Terminal is one of many.
const IS_NAME: f64 = 60.0;
const IS_NAMED_AS_KIND: f64 = 2.0;
/// The most it is worth that many people know the app: how many have rated it ([`Entry::ratings`]),
/// as much again as a word in its name, since between apps of the kind that was asked for it says
/// more than how each words what it is.
const IS_KNOWN: f64 = 20.0;
/// So many ratings are the most that count: the best known have two thousand or so.
const MANY: f64 = 1500.0;
/// The most a weaker sign of the same is worth ([`Entry::languages`]), and that Flathub knows its
/// publisher: only between apps that fit alike.
const IS_USED: f64 = 4.0;
const IS_VERIFIED: f64 = 1.5;
/// What a word of the kind costs an app that is of that kind but never says it, of several: a music
/// player is "Audio" as an audio editor is, but nothing in it edits.
const UNSAID: f64 = -4.0;
/// What a word costs that an app says nothing of, where there are enough others.
const MISSING: f64 = -6.0;
const ENOUGH: usize = 3;

impl Catalogue {
    /// The apps that fit `query`, best first, each once: of Flathub and Arch, Flathub's. The ID of an
    /// app gives that app alone.
    pub fn search(&self, query: &str) -> Vec<Found<'_>> {
        let query = query.trim();
        // `discord` is an ID too, of Arch's, and a name to look for.
        let named = |entry: &&Entry| is_app_id(query) && entry.id.eq_ignore_ascii_case(query);
        if let Some(entry) = self.entries().iter().find(named) {
            return vec![self.found(entry)];
        }
        let asked = Asked::new(query);
        let mut fits: Vec<(f64, &Entry)> = self
            .entries()
            .iter()
            .filter_map(|entry| Some((asked.fits(entry)?, entry)))
            .collect();
        fits.sort_by(|(a, one), (b, other)| {
            b.total_cmp(a)
                .then_with(|| other.from_flathub().cmp(&one.from_flathub()))
                .then_with(|| one.id.cmp(&other.id))
        });
        let mut seen = HashSet::new();
        fits.into_iter()
            .filter(|(_, entry)| seen.insert(entry.id.to_lowercase()))
            .map(|(_, entry)| self.found(entry))
            .collect()
    }

    /// `entry` with where else it is; Flathub's, if it is there too.
    fn found<'a>(&'a self, entry: &'a Entry) -> Found<'a> {
        let same = |other: &&Entry| other.id.eq_ignore_ascii_case(&entry.id);
        let all = || self.entries().iter().filter(same);
        Found {
            entry: all().find(|e| e.from_flathub()).unwrap_or(entry),
            package: all().find_map(|e| match &e.source {
                Source::Arch { package } => Some(package.as_str()),
                Source::Flathub { .. } => None,
            }),
        }
    }
}

/// A query, read once.
struct Asked {
    /// All of it, as a name is compared: `text editor`.
    whole: String,
    /// The stems of its words that say something.
    stems: Vec<String>,
    /// The categories of the kind it names, one of each group.
    kind: Option<&'static [&'static [&'static str]]>,
    /// Which of the stems name that kind.
    of_kind: Vec<bool>,
}

impl Asked {
    fn new(query: &str) -> Asked {
        let words = words(query);
        let telling: Vec<&String> = words
            .iter()
            .filter(|w| !EMPTY.contains(&w.as_str()))
            .collect();
        // "the app" alone asks for nothing, but an app may be called so.
        let telling = if telling.is_empty() {
            words.iter().collect()
        } else {
            telling
        };
        let mut stems: Vec<String> = telling.into_iter().map(|w| stem(w)).collect();
        stems.dedup();
        let named = KINDS
            .iter()
            .find(|(kind, _)| kind.iter().all(|k| stems.contains(&stem(k))));
        Asked {
            whole: words.join(" "),
            kind: named.map(|(_, categories)| *categories),
            of_kind: stems
                .iter()
                .map(|s| named.is_some_and(|(kind, _)| kind.iter().any(|k| stem(k) == *s)))
                .collect(),
            stems,
        }
    }

    /// How well `entry` fits, if it does: every word must be found in it, or be of its kind; of
    /// several, one may be missing.
    fn fits(&self, entry: &Entry) -> Option<f64> {
        if self.stems.is_empty() {
            return None;
        }
        // `org.gimp.GIMP` is GIMP too, whatever its name spells out.
        let last = entry.id.rsplit('.').next().unwrap_or_default();
        let name = words(&entry.name);
        let last = words(last);
        let called = [name.join(" "), last.join(" ")];
        let whole = called.contains(&self.whole)
            || called
                .iter()
                .any(|c| c.replace(' ', "") == self.whole.replace(' ', ""));
        let stems_of =
            |text: &str| -> Vec<String> { words(text).iter().map(|w| stem(w)).collect() };
        let name: Vec<String> = name.iter().chain(&last).map(|w| stem(w)).collect();
        let keywords = stems_of(&entry.keywords.join(" "));
        let summary = stems_of(&entry.summary);
        let description = stems_of(&entry.description);
        let is_kind = self.kind.is_some_and(|groups| {
            groups
                .iter()
                .all(|group| entry.categories.iter().any(|c| group.contains(&c.as_str())))
        });
        let mut score = 0.0;
        let mut missing = 0;
        for (stem, of_kind) in self.stems.iter().zip(&self.of_kind) {
            let has = |list: &[String]| list.iter().any(|w| begins(w, stem));
            let worth = if name.contains(stem) {
                IN_NAME
            } else if has(&name) {
                BEGINS_NAME
            } else if has(&keywords) {
                IN_KEYWORDS
            } else if has(&summary) {
                IN_SUMMARY
            } else if has(&description) {
                IN_DESCRIPTION
            } else if whole || (is_kind && *of_kind) {
                match self.stems.len() {
                    1 => 0.0,
                    _ => UNSAID,
                }
            } else {
                missing += 1;
                if missing > 1 || self.stems.len() < ENOUGH {
                    return None;
                }
                MISSING
            };
            // An app of a kind needn't say so: how it words that tells little.
            score += match is_kind && *of_kind {
                true => worth.min(BEGINS_NAME),
                false => worth,
            };
        }
        // A name of several words says it no more than one does.
        score /= self.stems.len() as f64;
        if is_kind {
            score += OF_KIND;
        }
        if whole {
            let only_a_kind = self.of_kind.iter().all(|of_kind| *of_kind);
            score += if only_a_kind {
                IS_NAMED_AS_KIND
            } else {
                IS_NAME
            };
        }
        let known = (1.0 + f64::from(entry.ratings)).ln() / (1.0 + MANY).ln();
        score += IS_KNOWN * known.min(1.0);
        score += IS_USED * (1.0 + entry.languages as f64).ln() / 80_f64.ln();
        if entry.verified.is_some() {
            score += IS_VERIFIED;
        }
        Some(score)
    }
}

/// Whether the word `word` is `stem` or goes on from it; a short stem has to be the whole word, as
/// "ide" isn't "identity".
fn begins(word: &str, stem: &str) -> bool {
    word == stem || (stem.chars().count() >= 4 && word.starts_with(stem))
}

/// A text's words, lowercase; `TextEditor` is two.
fn words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut before = ' ';
    for c in text.chars() {
        let starts = !c.is_alphanumeric() || (c.is_uppercase() && before.is_lowercase());
        if starts && !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
        if c.is_alphanumeric() {
            word.extend(c.to_lowercase());
        }
        before = c;
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

/// An English word without what follows its stem: "editor", "editing" and "edits" are "edit". It
/// needn't be a word, only the same for all of them.
fn stem(word: &str) -> String {
    const ENDINGS: [&str; 14] = [
        "ations", "ation", "ators", "ator", "ings", "ing", "ers", "ors", "er", "or", "es", "ed",
        "s", "e",
    ];
    if !word.is_ascii() {
        return word.to_owned();
    }
    ENDINGS
        .iter()
        .find_map(|ending| {
            let stem = word.strip_suffix(ending)?;
            (stem.len() >= 3).then(|| {
                // "calculator" and "calculate" are "calculat".
                if ending.starts_with("at") {
                    format!("{stem}at")
                } else {
                    stem.to_owned()
                }
            })
        })
        .map_or_else(|| word.to_owned(), |stem| single(&stem).to_owned())
}

/// `stem` without its last letter if that is doubled, as before an ending: "modell" is "model".
fn single(stem: &str) -> &str {
    let mut last = stem.chars().rev();
    let doubled = last.next() == last.next() && !stem.ends_with(['a', 'e', 'o', 's']);
    if doubled && stem.len() > 4 {
        &stem[..stem.len() - 1]
    } else {
        stem
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalogue::tests::sample;

    fn ids(catalogue: &Catalogue, query: &str) -> Vec<String> {
        let found = catalogue.search(query);
        found.iter().map(|f| f.entry.id.clone()).collect()
    }

    #[test]
    fn an_app_is_found_by_what_it_is_for() {
        let catalogue = sample();
        assert_eq!(ids(&catalogue, "photo editor")[0], "org.gimp.GIMP");
        assert_eq!(
            ids(&catalogue, "an app for retouching photos"),
            ["org.gimp.GIMP"]
        );
        assert_eq!(ids(&catalogue, "music player"), ["com.example.Player"]);
        assert_eq!(ids(&catalogue, "web browser"), ["io.example.Pretender"]);
        assert!(ids(&catalogue, "tax return").is_empty());
        assert!(ids(&catalogue, "").is_empty());
    }

    #[test]
    fn the_better_known_of_a_kind_comes_first() {
        let mut catalogue = sample();
        let pretender = catalogue.entries()[0].clone();
        let browser = |id: &str, name: &str, ratings: u32| Entry {
            id: id.into(),
            name: name.into(),
            summary: "Browse the web".into(),
            categories: vec!["WebBrowser".into()],
            ratings,
            ..pretender.clone()
        };
        catalogue = Catalogue::of(vec![
            browser("org.example.Web", "Web Browser", 0),
            browser("org.example.Fox", "Fox", 2400),
            browser("org.example.Web2", "Browser", 90),
        ]);
        assert_eq!(ids(&catalogue, "web browser")[0], "org.example.Fox");
        // By its name an app is found whoever knows it.
        catalogue = Catalogue::of(vec![
            browser("org.example.Fox", "Fox", 0),
            browser("org.example.FoxHelper", "Fox Helper", 2400),
        ]);
        assert_eq!(ids(&catalogue, "fox")[0], "org.example.Fox");
    }

    #[test]
    fn one_word_of_several_may_be_missing() {
        let catalogue = sample();
        assert_eq!(
            ids(&catalogue, "retouching photos zebra")[0],
            "org.gimp.GIMP"
        );
        assert!(ids(&catalogue, "photos zebra").is_empty());
    }

    #[test]
    fn an_app_is_found_by_its_name_or_its_id() {
        let catalogue = sample();
        for query in [
            "gimp",
            "GIMP",
            "install gimp",
            "GNU Image Manipulation Program",
        ] {
            assert_eq!(ids(&catalogue, query)[0], "org.gimp.GIMP", "{query}");
        }
        assert_eq!(ids(&catalogue, "krita"), ["org.kde.krita"]);
        assert_eq!(ids(&catalogue, "org.gimp.gimp"), ["org.gimp.GIMP"]);
    }

    #[test]
    fn an_app_of_two_sources_is_told_once() {
        let catalogue = sample();
        let found = catalogue.search("gimp");
        assert_eq!(found.len(), 1);
        assert!(found[0].entry.from_flathub());
        assert_eq!(found[0].package, Some("gimp"));
        let krita = catalogue.search("krita");
        assert!(!krita[0].entry.from_flathub());
        assert_eq!(krita[0].package, Some("krita"));
    }

    #[test]
    fn stems_are_the_same_for_the_forms_of_a_word() {
        for forms in [
            &["edit", "editor", "editors", "editing", "edits"][..],
            &["browse", "browser", "browsing"],
            &["calculator", "calculate", "calculation"],
            &["play", "player", "playing"],
        ] {
            for form in forms {
                assert_eq!(stem(form), stem(forms[0]), "{form}");
            }
        }
        assert_eq!(stem("ide"), "ide");
        assert_eq!(words("TextEditor, 2.0"), ["text", "editor", "2", "0"]);
    }

    /// Where the app most people would mean stands, in the real catalogues.
    #[test]
    #[ignore = "reads the files at SKYARCH_FLATPAK_DIR, SKYARCH_ARCH_XML and SKYARCH_RATINGS"]
    fn rank_in_the_real_catalogues() {
        let path = |name: &str| std::env::var_os(name).map(std::path::PathBuf::from);
        let places = crate::Places {
            flatpak: path("SKYARCH_FLATPAK_DIR").into_iter().collect(),
            arch: path("SKYARCH_ARCH_XML").into_iter().collect(),
            ratings: path("SKYARCH_RATINGS"),
            ..crate::Places::default()
        };
        // An app's place in some other list of the best known (`ID<tab>place`), to compare with.
        let known: std::collections::HashMap<String, String> = path("SKYARCH_KNOWN")
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .map(|(id, place)| (id.to_owned(), place.to_owned()))
            .collect();
        let started = std::time::Instant::now();
        let (catalogue, errors) = Catalogue::load(&places);
        let flathub = catalogue.entries().iter().filter(|e| e.from_flathub());
        println!(
            "{} apps, {} of Flathub's, read in {} ms; {errors:?}",
            catalogue.entries().len(),
            flathub.count(),
            started.elapsed().as_millis()
        );
        for (query, meant) in [
            ("calculator", "org.gnome.Calculator"),
            ("text editor", "org.gnome.TextEditor"),
            ("web browser", "org.mozilla.firefox"),
            ("photo editor", "org.gimp.GIMP"),
            ("office", "org.libreoffice.LibreOffice"),
            ("video player", "io.github.celluloid_player.Celluloid"),
            ("terminal", "org.gnome.Ptyxis"),
            ("draw", "org.kde.krita"),
            ("pdf", "org.kde.okular"),
            ("video editor", "org.kde.kdenlive"),
            ("password manager", "org.keepassxc.KeePassXC"),
            ("email", "org.mozilla.thunderbird"),
            ("screen recorder", "com.obsproject.Studio"),
            ("music player", "org.gnome.Music"),
            ("chat", "com.discordapp.Discord"),
            ("code editor", "com.visualstudio.code"),
            ("audio editor", "org.audacityteam.Audacity"),
            ("torrent", "org.qbittorrent.qBittorrent"),
            ("image viewer", "org.gnome.Loupe"),
            ("3d modelling", "org.blender.Blender"),
            ("spreadsheet", "org.libreoffice.LibreOffice"),
            ("play windows games", "com.usebottles.bottles"),
            ("vector graphics", "org.inkscape.Inkscape"),
            ("ebook reader", "com.calibre_ebook.calibre"),
            ("remote desktop", "org.remmina.Remmina"),
            ("spotify", "com.spotify.Client"),
            ("steam", "com.valvesoftware.Steam"),
            ("firefox", "org.mozilla.firefox"),
            ("discord", "com.discordapp.Discord"),
        ] {
            let started = std::time::Instant::now();
            let found = catalogue.search(query);
            let took = started.elapsed().as_millis();
            let rank = found.iter().position(|f| f.entry.id == meant);
            let first: Vec<String> = found
                .iter()
                .take(8)
                .map(|f| {
                    let place = known.get(&f.entry.id).map_or("-", String::as_str);
                    format!("{}[{},{place}]", f.entry.id, f.entry.ratings)
                })
                .collect();
            println!(
                "{query:?}: {} found in {took} ms, {meant} at {:?}\n    {}",
                found.len(),
                rank.map(|r| r + 1),
                first.join(" ")
            );
        }
    }
}
