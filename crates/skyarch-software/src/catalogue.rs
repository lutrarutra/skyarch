//! Reading AppStream's catalogues: which files there are, and what each says of an app.

use std::collections::HashMap;
use std::env;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use flate2::bufread::GzDecoder;
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::ratings::Ratings;
use crate::{FLATHUB, is_app_id, is_flathub_address};

/// The most that is read of one catalogue, unpacked. Flathub's is 54 MB in December 2026.
const MAX_XML: u64 = 256 << 20;
/// How deep its elements may stand in one another, and the most that is read of the text of one, in
/// bytes. In Flathub's the deepest are 6 deep, and the longest is a few thousand bytes.
const MAX_DEPTH: usize = 32;
const MAX_TEXT: usize = 64 << 10;
/// The longest texts kept of an app, in characters.
const MAX_NAME: usize = 80;
const MAX_SUMMARY: usize = 160;
const MAX_DESCRIPTION: usize = 600;
/// The most keywords and categories kept of an app.
const MAX_WORDS: usize = 40;

/// Where an app comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Flathub: installed for the user alone, in a sandbox.
    Flathub {
        /// The branch it is on: `stable`.
        branch: String,
    },
    /// Arch's repositories: installed for everybody, as root.
    Arch {
        /// The package.
        package: String,
    },
}

/// An app of a catalogue. All but [`Entry::id`], [`Entry::source`] and [`Entry::verified`] is its
/// publisher's own text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its ID: `org.gimp.GIMP`.
    pub id: String,
    pub source: Source,
    pub name: String,
    /// What it is, in a sentence.
    pub summary: String,
    /// The beginning of its description.
    pub description: String,
    /// Who makes it, as they say.
    pub publisher: Option<String>,
    /// Who Flathub has checked the publisher to be: a website, or an account.
    pub verified: Option<String>,
    /// Its license, as an SPDX expression: `GPL-3.0-or-later`, `LicenseRef-proprietary`.
    pub license: Option<String>,
    pub categories: Vec<String>,
    pub keywords: Vec<String>,
    /// How many languages it, or what the catalogue says of it, is translated to: the best sign a
    /// catalogue has of an app that many use.
    pub languages: usize,
    /// How many people have rated it (ratings.rs).
    pub ratings: u32,
}

impl Entry {
    pub fn from_flathub(&self) -> bool {
        matches!(self.source, Source::Flathub { .. })
    }

    /// Whether its license says that it isn't free software.
    pub fn proprietary(&self) -> bool {
        self.license
            .as_deref()
            .is_some_and(|l| l.to_lowercase().contains("proprietary"))
    }
}

/// The files that may hold a catalogue.
#[derive(Debug, Clone, Default)]
pub struct Places {
    /// skyarch's own Flatpak installation, in its cache: it holds Flathub's catalogue and no app.
    pub own: Option<PathBuf>,
    /// Flatpak's installations, the user's first.
    pub flatpak: Vec<PathBuf>,
    /// Directories of Arch's catalogues, one file for each repository.
    pub arch: Vec<PathBuf>,
    /// Pacman's database of the installed packages.
    pub pacman: Option<PathBuf>,
    /// How many ratings the apps have, as fetched last.
    pub ratings: Option<PathBuf>,
    /// Where Flatpak keeps what apps store, a folder each.
    pub data: Option<PathBuf>,
}

impl Places {
    /// Those of this computer.
    pub fn here() -> Places {
        let path = |name: &str| {
            env::var_os(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let home = path("HOME").unwrap_or_default();
        let user = path("FLATPAK_USER_DIR").unwrap_or_else(|| {
            path("XDG_DATA_HOME")
                .unwrap_or_else(|| home.join(".local/share"))
                .join("flatpak")
        });
        let system =
            path("FLATPAK_SYSTEM_DIR").unwrap_or_else(|| PathBuf::from("/var/lib/flatpak"));
        let cache = path("XDG_CACHE_HOME").or_else(|| Some(path("HOME")?.join(".cache")));
        Places {
            own: cache.as_ref().map(|c| c.join("skyarch/flathub")),
            ratings: cache.map(|c| c.join("skyarch/app-ratings.json")),
            flatpak: vec![user, system],
            arch: vec![
                PathBuf::from("/usr/share/swcatalog/xml"),
                PathBuf::from("/var/lib/swcatalog/xml"),
            ],
            pacman: Some(PathBuf::from("/var/lib/pacman/local")),
            data: path("HOME").map(|home| home.join(".var/app")),
        }
    }

    /// Whether there is a catalogue at all.
    pub fn any(&self) -> bool {
        !self.files().is_empty()
    }

    /// Flathub's catalogue, if there is one: from the first installation that has the real Flathub
    /// set up and its catalogue fetched, skyarch's own before the others.
    pub fn flathub(&self) -> Option<PathBuf> {
        self.own
            .iter()
            .chain(&self.flatpak)
            .filter(|dir| has_flathub(dir))
            .find_map(|dir| {
                let active = dir
                    .join("appstream")
                    .join(FLATHUB)
                    .join(env::consts::ARCH)
                    .join("active");
                ["appstream.xml.gz", "appstream.xml"]
                    .into_iter()
                    .map(|name| active.join(name))
                    .find(|file| file.is_file())
            })
    }

    fn files(&self) -> Vec<(PathBuf, Of)> {
        let mut files: Vec<(PathBuf, Of)> = self
            .flathub()
            .map(|f| (f, Of::Flathub))
            .into_iter()
            .collect();
        for dir in &self.arch {
            let mut found: Vec<PathBuf> = fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    name.ends_with(".xml") || name.ends_with(".xml.gz")
                })
                .collect();
            found.sort();
            files.extend(found.into_iter().map(|f| (f, Of::Arch)));
        }
        files
    }
}

/// Whether Flathub itself is set up in the Flatpak installation `dir`: a source of its name, with
/// its address.
fn has_flathub(dir: &Path) -> bool {
    fs::read_to_string(dir.join("repo/config")).is_ok_and(|config| is_flathub(&config))
}

fn is_flathub(config: &str) -> bool {
    let ours = format!("[remote \"{FLATHUB}\"]");
    let mut inside = false;
    let mut url = None;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == ours;
        } else if inside
            && let Some((key, value)) = line.split_once('=')
            && key.trim() == "url"
        {
            url = Some(value.trim());
        }
    }
    url.is_some_and(is_flathub_address)
}

/// Whose catalogue a file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Of {
    Flathub,
    Arch,
}

/// A file as it was read: its path and when it was written.
type Stamp = (PathBuf, Option<SystemTime>);

/// The apps of every catalogue on this computer.
#[derive(Debug, Clone, Default)]
pub struct Catalogue {
    entries: Vec<Entry>,
    stamps: Vec<Stamp>,
}

impl Catalogue {
    /// Reads the catalogues at `places`. One that can't be read is left out, and why is returned
    /// beside what could.
    pub fn load(places: &Places) -> (Catalogue, Vec<String>) {
        let mut catalogue = Catalogue {
            stamps: stamps(places),
            ..Catalogue::default()
        };
        let mut errors = Vec::new();
        for (path, of) in places.files() {
            match read(&path, of) {
                Ok(entries) => catalogue.entries.extend(entries),
                Err(e) => errors.push(format!("{}: {e}", path.display())),
            }
        }
        // Not there before the first fetch: then the order goes without.
        if let Some(path) = places.ratings.as_ref().filter(|p| p.exists()) {
            match Ratings::read(path) {
                Ok(ratings) => catalogue.rate(&ratings),
                Err(e) => errors.push(format!("{}: {e}", path.display())),
            }
        }
        (catalogue, errors)
    }

    /// Whether the files at `places` are still those it was read from.
    pub fn is_current(&self, places: &Places) -> bool {
        self.stamps == stamps(places)
    }

    pub fn of(entries: Vec<Entry>) -> Catalogue {
        Catalogue {
            entries,
            stamps: Vec::new(),
        }
    }

    /// Gives each app its number of ratings.
    pub fn rate(&mut self, ratings: &Ratings) {
        for entry in &mut self.entries {
            entry.ratings = ratings.of(&entry.id);
        }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The app of Flathub's with exactly this ID.
    pub fn flathub(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.from_flathub() && e.id == id)
    }

    /// The app of Arch's with exactly this ID, and the package it is in.
    pub fn arch(&self, id: &str) -> Option<(&Entry, &str)> {
        self.entries.iter().find_map(|e| match &e.source {
            Source::Arch { package } if e.id == id => Some((e, package.as_str())),
            _ => None,
        })
    }

    /// Whether there is anything of Flathub's in it.
    pub fn has_flathub(&self) -> bool {
        self.entries.iter().any(Entry::from_flathub)
    }
}

fn stamps(places: &Places) -> Vec<Stamp> {
    let written = |path: &Path| fs::metadata(path).and_then(|m| m.modified()).ok();
    places
        .files()
        .into_iter()
        // `active` is a link to the fetched version, so the file behind it is another then.
        .map(|(path, _)| path)
        .chain(places.ratings.clone())
        .map(|path| {
            let real = fs::canonicalize(&path).unwrap_or(path);
            let when = written(&real);
            (real, when)
        })
        .collect()
}

fn read(path: &Path, of: Of) -> Result<Vec<Entry>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let file = BufReader::with_capacity(1 << 16, file);
    if path.extension().is_some_and(|e| e == "gz") {
        let unpacked = GzDecoder::new(file).take(MAX_XML);
        parse(BufReader::with_capacity(1 << 16, unpacked), of)
    } else {
        parse(BufReader::new(file.take(MAX_XML)), of)
    }
}

/// What is being read of a component.
#[derive(Debug, Default)]
struct Draft {
    kind: String,
    /// The text of its own elements, by name, the untranslated ones.
    texts: HashMap<&'static str, String>,
    flatpak: Option<String>,
    description: String,
    categories: Vec<String>,
    keywords: Vec<String>,
    custom: HashMap<String, String>,
    languages: usize,
    /// The languages its summary is in, besides English.
    translations: usize,
}

/// The elements directly in a component whose text is kept.
const TEXTS: [&str; 6] = [
    "id",
    "name",
    "summary",
    "developer_name",
    "project_license",
    "pkgname",
];

fn parse(xml: impl BufRead, of: Of) -> Result<Vec<Entry>, String> {
    let mut reader = Reader::from_reader(xml);
    let mut buffer = Vec::new();
    let mut entries = Vec::new();
    let mut draft: Option<Draft> = None;
    // The elements open inside the component, and the text of the innermost.
    let mut open: Vec<String> = Vec::new();
    let mut text = String::new();
    // The value a `<value key="…">` is of.
    let mut key = None;
    // Inside a translated element, or one that isn't needed: how many are open.
    let mut skipped = 0_usize;
    // All that are open, in a component or not, and whether there was one at all.
    let mut depth = 0_usize;
    let mut begun = false;
    let add = |text: &mut String, part: &str| {
        let left = MAX_TEXT.saturating_sub(text.len());
        if part.len() <= left {
            text.push_str(part);
            return;
        }
        let fits = part.char_indices().take_while(|(at, _)| *at < left);
        text.extend(fits.map(|(_, c)| c));
    };
    loop {
        buffer.clear();
        let event = reader
            .read_event_into(&mut buffer)
            .map_err(|e| format!("not a catalogue: {e}"))?;
        match &event {
            Event::Start(_) => (depth, begun) = (depth + 1, true),
            Event::End(_) => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth > MAX_DEPTH {
            return Err("not a catalogue: its elements are too deep in one another".into());
        }
        match event {
            // Half a catalogue is none: what is missing would look as if it didn't exist.
            Event::Eof if depth > 0 || !begun => return Err("it is cut off".into()),
            Event::Eof => return Ok(entries),
            Event::Start(_) if skipped > 0 => skipped += 1,
            Event::End(_) if skipped > 0 => skipped -= 1,
            Event::Start(element) => {
                let name = String::from_utf8_lossy(element.name().as_ref()).into_owned();
                if draft.is_none() {
                    if name == "component" {
                        draft = Some(Draft {
                            kind: attribute(&element, "type").unwrap_or_default(),
                            ..Draft::default()
                        });
                        open.clear();
                    }
                    continue;
                }
                let translated = attribute(&element, "xml:lang").is_some();
                let unneeded = matches!(name.as_str(), "screenshots" | "releases" | "provides");
                if translated && open.is_empty() && name == "summary" {
                    draft.as_mut().expect("just seen").translations += 1;
                }
                if translated || unneeded {
                    skipped = 1;
                    continue;
                }
                if name == "bundle" && attribute(&element, "type").as_deref() != Some("flatpak") {
                    skipped = 1;
                    continue;
                }
                key = attribute(&element, "key");
                open.push(name);
                text.clear();
            }
            Event::Text(part) if skipped == 0 && draft.is_some() => {
                add(&mut text, &part.decode().map_err(|e| e.to_string())?);
            }
            Event::CData(part) if skipped == 0 && draft.is_some() => {
                add(&mut text, &part.decode().map_err(|e| e.to_string())?);
            }
            // `&amp;` and its like.
            Event::GeneralRef(_) if text.len() >= MAX_TEXT => {}
            Event::GeneralRef(entity) if skipped == 0 && draft.is_some() => {
                match entity.resolve_char_ref() {
                    Ok(Some(c)) => text.push(c),
                    _ => match entity.decode().as_deref() {
                        Ok("amp") => text.push('&'),
                        Ok("lt") => text.push('<'),
                        Ok("gt") => text.push('>'),
                        Ok("quot") => text.push('"'),
                        Ok("apos") => text.push('\''),
                        // Another isn't defined in a catalogue.
                        _ => text.push(' '),
                    },
                }
            }
            Event::End(element) => {
                let Some(this) = &mut draft else { continue };
                if open.is_empty() {
                    if element.name().as_ref() == b"component" {
                        entries.extend(draft.take().and_then(|d| d.finish(of)));
                    }
                    continue;
                }
                let path: Vec<&str> = open.iter().map(String::as_str).collect();
                this.take(&path, key.take(), &text);
                open.pop();
                text.clear();
            }
            _ => {}
        }
    }
}

fn attribute(element: &BytesStart<'_>, name: &str) -> Option<String> {
    let found = element.try_get_attribute(name).ok()??;
    Some(String::from_utf8_lossy(&found.value).into_owned())
}

/// `text` in one line, at most `most` characters of it.
fn line(text: &str, most: usize) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let line = words.join(" ");
    if line.chars().count() <= most {
        return line;
    }
    line.chars().take(most - 1).collect::<String>() + "…"
}

impl Draft {
    /// An element at `path` in the component ended, with its own `text`.
    fn take(&mut self, path: &[&str], key: Option<String>, text: &str) {
        match path {
            [name] => {
                if let Some(known) = TEXTS.into_iter().find(|t| t == name) {
                    self.texts
                        .entry(known)
                        .or_insert_with(|| text.trim().to_owned());
                } else if *name == "bundle" {
                    self.flatpak.get_or_insert_with(|| text.trim().to_owned());
                }
            }
            ["developer", "name"] => {
                self.texts
                    .entry("developer")
                    .or_insert_with(|| text.trim().to_owned());
            }
            ["categories", "category"] if self.categories.len() < MAX_WORDS => {
                self.categories.push(line(text, MAX_NAME));
            }
            ["keywords", "keyword"] if self.keywords.len() < MAX_WORDS => {
                self.keywords.push(line(text, MAX_NAME));
            }
            ["languages", "lang"] => self.languages += 1,
            // Not `metadata`, its older name: see `verified`.
            ["custom", "value"] => {
                if let Some(key) = key {
                    self.custom.insert(key, text.trim().to_owned());
                }
            }
            ["description", .., "p" | "li"]
                if self.description.chars().count() < MAX_DESCRIPTION =>
            {
                self.description.push_str(text);
                self.description.push(' ');
            }
            _ => {}
        }
    }

    /// The app, if it is one that can be installed from there.
    fn finish(mut self, of: Of) -> Option<Entry> {
        if !matches!(self.kind.as_str(), "desktop-application" | "desktop") {
            return None;
        }
        let mut text = |name: &str| self.texts.remove(name).filter(|t| !t.is_empty());
        let id = text("id")?;
        let (id, source) = match of {
            Of::Flathub => {
                // What is installed is what the bundle names, whatever the component is called.
                let bundle = self.flatpak?;
                let parts: Vec<&str> = bundle.split('/').collect();
                let ["app", id, arch, branch] = parts[..] else {
                    return None;
                };
                if arch != env::consts::ARCH || !is_app_id(id) || !is_branch(branch) {
                    return None;
                }
                let branch = branch.to_owned();
                (id.to_owned(), Source::Flathub { branch })
            }
            Of::Arch => {
                let package = text("pkgname")?;
                let id = id.strip_suffix(".desktop").unwrap_or(&id);
                (line(id, MAX_NAME), Source::Arch { package })
            }
        };
        let publisher = text("developer").or_else(|| text("developer_name"));
        let verified = (of == Of::Flathub)
            .then(|| verified(&self.custom))
            .flatten();
        Some(Entry {
            name: text("name").map_or_else(|| id.clone(), |n| line(&n, MAX_NAME)),
            summary: line(&text("summary").unwrap_or_default(), MAX_SUMMARY),
            description: line(&self.description, MAX_DESCRIPTION),
            publisher: publisher.map(|p| line(&p, MAX_NAME)),
            verified,
            license: text("project_license").map(|l| line(&l, MAX_NAME)),
            categories: self.categories,
            keywords: self.keywords,
            languages: self.languages.max(self.translations),
            ratings: 0,
            id,
            source,
        })
    }
}

fn is_branch(branch: &str) -> bool {
    !branch.is_empty()
        && branch
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Who Flathub has verified an app's publisher to be, from its keys in the component's own
/// `<custom>`: when it publishes an app, Flathub deletes every `flathub::` key there and writes its
/// own (`rewrite_appstream_xml` in github.com/flathub-infra/flat-manager-hooks, December 2026). In
/// `<metadata>` it leaves them as the publisher wrote them, so there they say nothing, though the
/// catalogue still has two apps that Flathub itself marked there years ago.
fn verified(custom: &HashMap<String, String>) -> Option<String> {
    let value = |key: &str| {
        custom
            .get(&format!("flathub::verification::{key}"))
            .filter(|v| !v.is_empty())
    };
    if value("verified")? != "true" {
        return None;
    }
    let who = match value("method").map(String::as_str) {
        Some("website") => value("website").cloned(),
        Some("login_provider") => value("login_name").map(|name| {
            let at = match value("login_provider").map(String::as_str) {
                Some("github") => "GitHub",
                Some("gitlab") => "GitLab",
                Some("gnome") => "GNOME's GitLab",
                Some("kde") => "KDE's GitLab",
                _ => "their code's host",
            };
            format!("{name} on {at}")
        }),
        _ => None,
    };
    Some(who.map_or_else(|| "by Flathub".to_owned(), |who| line(&who, MAX_NAME)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A catalogue as Flathub writes it, made by hand.
    pub(crate) const FLATHUB_XML: &str = include_str!("../tests/flathub.xml");
    const ARCH_XML: &str = include_str!("../tests/extra.xml");

    pub(crate) fn sample() -> Catalogue {
        // Made for one kind of computer, read on any.
        let flathub = FLATHUB_XML.replace("x86_64", env::consts::ARCH);
        let mut entries = parse(flathub.as_bytes(), Of::Flathub).unwrap();
        entries.extend(parse(ARCH_XML.as_bytes(), Of::Arch).unwrap());
        Catalogue::of(entries)
    }

    #[test]
    fn an_app_is_read_with_its_untranslated_texts() {
        let catalogue = sample();
        let gimp = catalogue.flathub("org.gimp.GIMP").unwrap();
        assert_eq!(gimp.name, "GNU Image Manipulation Program");
        assert_eq!(gimp.summary, "High-end image creation & manipulation");
        assert_eq!(gimp.publisher.as_deref(), Some("The GIMP team"));
        assert_eq!(gimp.verified.as_deref(), Some("gimp.org"));
        assert_eq!(gimp.categories, ["Graphics", "2DGraphics"]);
        assert_eq!(gimp.keywords, ["photo", "paint"]);
        assert_eq!(gimp.languages, 3);
        assert_eq!(
            gimp.description,
            "GIMP is an acronym for a program. It retouches photos. It paints."
        );
        assert_eq!(
            gimp.source,
            Source::Flathub {
                branch: "stable".into()
            }
        );
        assert!(!gimp.proprietary());
    }

    #[test]
    fn only_apps_with_a_proper_id_are_listed() {
        let ids: Vec<String> = sample()
            .entries()
            .iter()
            .filter(|e| e.from_flathub())
            .map(|e| e.id.clone())
            .collect();
        // No runtime, no add-on, none of another architecture, and none whose bundle is no app ID.
        assert_eq!(
            ids,
            [
                "org.gimp.GIMP",
                "com.example.Player",
                "io.example.Pretender",
                "com.example.Old"
            ]
        );
    }

    #[test]
    fn being_verified_is_flathubs_word_not_the_publishers() {
        let catalogue = sample();
        let pretender = catalogue.flathub("io.example.Pretender").unwrap();
        assert_eq!(pretender.verified, None);
        assert_eq!(
            pretender.publisher.as_deref(),
            Some("Mozilla (verified by Flathub)")
        );
        let player = catalogue.flathub("com.example.Player").unwrap();
        assert_eq!(player.verified.as_deref(), Some("example on GitHub"));
        assert!(player.proprietary());
    }

    #[test]
    fn an_arch_package_is_no_flathub_app() {
        let catalogue = sample();
        let arch: Vec<&Entry> = catalogue
            .entries()
            .iter()
            .filter(|e| !e.from_flathub())
            .collect();
        assert_eq!(arch.len(), 2);
        assert_eq!(arch[0].id, "org.gimp.GIMP");
        assert_eq!(
            arch[0].source,
            Source::Arch {
                package: "gimp".into()
            }
        );
        assert_eq!(arch[1].id, "org.kde.krita");
        assert!(catalogue.flathub("org.kde.krita").is_none());
    }

    #[test]
    fn a_source_called_flathub_counts_only_with_its_address() {
        let config = |url: &str| {
            format!(
                "[core]\nrepo_version=1\n\n[remote \"flathub\"]\nurl={url}\ngpg-verify=true\n\n\
                 [remote \"other\"]\nurl=https://dl.flathub.org/repo/\n"
            )
        };
        assert!(is_flathub(&config("https://dl.flathub.org/repo/")));
        assert!(is_flathub(&config("https://dl.flathub.org/repo")));
        assert!(!is_flathub(&config("https://dl.flathub.org.example/repo/")));
        assert!(!is_flathub(&config("http://dl.flathub.org/repo/")));
        assert!(!is_flathub(
            "[remote \"other\"]\nurl=https://dl.flathub.org/repo/"
        ));
    }

    #[test]
    fn a_broken_catalogue_is_an_error_not_a_panic() {
        for xml in [
            "<components><component type=\"desktop-application\"><id>a</b></component>",
            "\u{0}\u{1}",
        ] {
            let _ = parse(xml.as_bytes(), Of::Flathub);
        }
        assert!(
            parse("<components></components>".as_bytes(), Of::Flathub).is_ok_and(|e| e.is_empty())
        );
    }

    #[test]
    fn catalogues_are_found_and_read_again_once_they_change() {
        use std::io::Write;
        let dir = env::temp_dir().join(format!("skyarch-software-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let active = dir
            .join("user/appstream/flathub")
            .join(env::consts::ARCH)
            .join("active");
        fs::create_dir_all(&active).unwrap();
        fs::create_dir_all(dir.join("user/repo")).unwrap();
        fs::create_dir_all(dir.join("arch")).unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let xml = FLATHUB_XML.replace("x86_64", env::consts::ARCH);
        gz.write_all(xml.as_bytes()).unwrap();
        fs::write(active.join("appstream.xml.gz"), gz.finish().unwrap()).unwrap();
        fs::write(dir.join("arch/extra.xml"), ARCH_XML).unwrap();
        let places = Places {
            own: None,
            flatpak: vec![dir.join("user"), dir.join("system")],
            arch: vec![dir.join("arch")],
            pacman: None,
            ratings: None,
            data: None,
        };
        // The source isn't set up: whose catalogue that is can't be told.
        let (catalogue, errors) = Catalogue::load(&places);
        assert!(errors.is_empty(), "{errors:?}");
        assert!(!catalogue.has_flathub());
        assert_eq!(catalogue.entries().len(), 2);
        fs::write(
            dir.join("user/repo/config"),
            "[remote \"flathub\"]\nurl=https://dl.flathub.org/repo/\n",
        )
        .unwrap();
        assert!(!catalogue.is_current(&places));
        let (catalogue, _) = Catalogue::load(&places);
        assert!(catalogue.has_flathub() && catalogue.is_current(&places));
        fs::write(dir.join("arch/extra.xml"), "not xml <").unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_publisher_cant_verify_itself() {
        let app = |within: &str| {
            let keys = "<value key=\"flathub::verification::verified\">true</value>\
                <value key=\"flathub::verification::method\">website</value>\
                <value key=\"flathub::verification::website\">mozilla.org</value>";
            let (open, close) = within.split_once('|').unwrap();
            let xml = format!(
                "<components><component type=\"desktop-application\"><id>io.example.App</id>\
                 <name>Firefox</name>{open}{keys}{close}\
                 <bundle type=\"flatpak\">app/io.example.App/{}/stable</bundle>\
                 </component></components>",
                env::consts::ARCH
            );
            parse(xml.as_bytes(), Of::Flathub)
                .unwrap()
                .remove(0)
                .verified
        };
        // Where Flathub writes it, having deleted what was there.
        assert_eq!(app("<custom>|</custom>").as_deref(), Some("mozilla.org"));
        // Where it leaves what the publisher wrote.
        for elsewhere in [
            "<metadata>|</metadata>",
            "<custom><custom>|</custom></custom>",
            "<developer><custom>|</custom></developer>",
            "|",
        ] {
            assert_eq!(app(elsewhere), None, "{elsewhere}");
        }
    }

    #[test]
    fn a_catalogue_that_is_cut_off_or_made_to_choke_is_none() {
        let whole = FLATHUB_XML.trim_end();
        assert!(parse(whole.as_bytes(), Of::Flathub).is_ok());
        // At the end of an element, within one, and before its last line.
        let last = whole.rfind("</component>").unwrap();
        for end in [0, last, last + "</component>".len(), whole.len() / 2] {
            assert!(
                parse(&whole.as_bytes()[..end], Of::Flathub).is_err(),
                "{end}"
            );
        }
        let deep = |depth: usize| {
            let (open, close) = ("<p>".repeat(depth), "</p>".repeat(depth));
            format!("<components><component>{open}{close}</component></components>")
        };
        assert!(parse(deep(MAX_DEPTH - 2).as_bytes(), Of::Flathub).is_ok());
        assert!(parse(deep(MAX_DEPTH - 1).as_bytes(), Of::Flathub).is_err());
    }

    #[test]
    fn a_text_without_end_is_read_to_a_point() {
        let long = "ä&amp;".repeat(MAX_TEXT);
        let xml = FLATHUB_XML.replace("x86_64", env::consts::ARCH).replace(
            "<name>GNU Image Manipulation Program</name>",
            &format!("<name>{long}</name>"),
        );
        let entries = parse(xml.as_bytes(), Of::Flathub).unwrap();
        let gimp = entries.iter().find(|e| e.id == "org.gimp.GIMP").unwrap();
        assert_eq!(gimp.name.chars().count(), MAX_NAME);
        assert!(!gimp.summary.is_empty());
    }
}
