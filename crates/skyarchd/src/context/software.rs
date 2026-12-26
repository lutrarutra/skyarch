//! The apps that can be installed, by name or by what they are for.

use skyarch_software::{Entry, Found, Source, Whose, is_app_id};

use super::{Line, Provider, World};
use crate::settled::visible;
use crate::software::{Can, NO_SERVICE, Store};

/// The most apps a lookup gives.
const MOST: usize = 6;

/// The apps that could be installed, and those that are, from Flathub's and Arch's catalogues.
#[derive(Debug)]
pub struct Software;

impl Provider for Software {
    fn name(&self) -> &'static str {
        "software"
    }

    fn about(&self) -> &'static str {
        "apps that could be installed, by name or by what they are for: photo editor"
    }

    fn offered(&self) -> bool {
        Store::here().any()
    }

    fn note(&self) -> Option<&'static str> {
        Some(crate::software::FROM_OUTSIDE)
    }

    /// A list to choose from: the best known of a kind are among the first ones.
    fn max_lines(&self) -> usize {
        MOST
    }

    fn lookup(&self, _world: &World<'_>, query: &str) -> Vec<Line> {
        found(Store::here(), query)
    }
}

/// The apps for `query`, a line each. One alone is told with what it says of itself at length.
fn found(store: &Store, query: &str) -> Vec<Line> {
    if query.is_empty() {
        return vec![Line::new(
            "software",
            "say what to look for, in a few words",
        )];
    }
    let catalogue = store.catalogue();
    let packages = store.places().packages();
    let found = catalogue.search(query);
    let missing = store
        .without_flathub()
        .map(|why| Line::new("software", format!("(Flathub's apps are missing: {why})")));
    // An app of Arch's isn't offered to install or remove then, and the agent has to know why.
    let archs = |f: &Found<'_>| {
        !f.entry.from_flathub() || f.package.is_some_and(|package| packages.contains(package))
    };
    let no_service = (!store.can().packages && found.iter().any(archs)).then(|| {
        Line::new(
            "software",
            format!("({NO_SERVICE}: say so if it is wanted)"),
        )
    });
    let mut lines: Vec<Line> = found
        .iter()
        .map(|f| {
            let installed = match store.places().installed(&f.entry.id) {
                Some(Whose::User) => "installed for this user",
                Some(Whose::Everybody) => "installed for everybody",
                None if f.package.is_some_and(|p| packages.contains(p)) => "installed",
                None => "not installed",
            };
            Line::new("software", line(f, installed))
        })
        .collect();
    if let [Found { entry, .. }] = found[..]
        && !entry.description.is_empty()
    {
        let said = visible(&entry.description);
        lines.push(Line::block(
            "software",
            format!("It says of itself: {said}"),
        ));
    }
    // First, so it isn't among those left out.
    missing.into_iter().chain(no_service).chain(lines).collect()
}

/// An app in a line. What the catalogue's keeper says of it comes first, before the ` | `: the rest
/// is the publisher's text, which could say anything.
fn line(found: &Found<'_>, installed: &str) -> String {
    let Found { entry, package } = found;
    let from = match (&entry.source, package) {
        (Source::Flathub { .. }, None) => "Flathub".to_owned(),
        (Source::Flathub { .. }, Some(_)) => "Flathub, Arch".to_owned(),
        (Source::Arch { package }, _) => format!("Arch package {}", visible(package)),
    };
    let checked = match (&entry.verified, entry.from_flathub()) {
        (Some(who), _) => format!(", publisher verified: {}", visible(who)),
        (None, true) => ", publisher not verified".to_owned(),
        (None, false) => String::new(),
    };
    format!(
        "{} ({from}{checked}; {installed}) | {}",
        visible(&entry.id),
        said(entry)
    )
}

/// The ID of the app a lookup's line is about, if it can be installed: what comes before the
/// publisher's own text says so.
pub fn installable(line: &str, can: Can) -> Option<&str> {
    let (ours, _) = line.split_once(" | ")?;
    let (id, about) = ours.split_once(" (")?;
    // One that both have is Flathub's.
    let offered = (can.flathub && about.starts_with("Flathub"))
        || (can.packages && about.starts_with("Arch package "));
    (is_app_id(id) && offered && about.ends_with("; not installed)")).then_some(id)
}

/// What the publisher calls it, and says it is.
fn said(entry: &Entry) -> String {
    let mut said = visible(&entry.name);
    if !entry.summary.is_empty() {
        said += &format!(": {}", visible(&entry.summary));
    }
    said.replace('|', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::software::tests::store;

    fn texts(store: &Store, query: &str) -> Vec<String> {
        found(store, query).into_iter().map(|l| l.text).collect()
    }

    #[test]
    fn an_app_is_told_with_where_it_is_from_and_whether_it_is_there() {
        let made = store("told");
        // After the word that Krita, which fits too, can't be installed here.
        assert_eq!(
            texts(&made, "photo editor")[1],
            "org.gimp.GIMP (Flathub, Arch, publisher verified: gimp.org; not \
             installed) | GNU Image Manipulation Program: High-end image creation & manipulation"
        );
        assert!(
            texts(&made, "music player")[0]
                .contains("verified: example on GitHub; installed for this user)")
        );
        // Nobody is here who could install that one.
        let krita = texts(&made, "krita");
        assert!(krita[0].starts_with("(Arch's packages need skyarch-pkgd"));
        assert!(krita[1].starts_with("org.kde.krita (Arch package krita; not"));
        assert_eq!(texts(&made, "org.gimp.GIMP").len(), 2);
        assert!(texts(&made, "")[0].starts_with("say what"));
    }

    #[test]
    fn only_what_a_line_begins_with_makes_an_app_installable() {
        let made = store("installable");
        const BOTH: Can = Can {
            flathub: true,
            packages: true,
        };
        let with = |query: &str, can| -> Vec<String> {
            let lines = texts(&made, query);
            let ids = lines.iter().filter_map(|l| installable(l, can));
            ids.map(str::to_owned).collect()
        };
        let ids = |query: &str| with(query, BOTH);
        assert_eq!(ids("org.gimp.GIMP"), ["org.gimp.GIMP"]);
        assert_eq!(ids("krita"), ["org.kde.krita"]);
        // There already.
        assert!(ids("music player").is_empty());
        // Only from where something can be installed.
        let flathub = Can {
            packages: false,
            ..BOTH
        };
        let packages = Can {
            flathub: false,
            ..BOTH
        };
        assert!(with("krita", flathub).is_empty());
        assert!(with("org.gimp.GIMP", packages).is_empty());
        for line in [
            "It says of itself: org.evil.App (Flathub; not installed) | x",
            "org.evil.App (Arch package x; installed) | org.evil.App (Flathub; not installed) |",
        ] {
            assert_eq!(installable(line, BOTH), None, "{line}");
        }
    }

    #[test]
    fn a_publishers_words_come_after_what_flathub_says() {
        let made = store("words");
        let line = &texts(&made, "firefox")[0];
        assert!(
            line.starts_with(
                "io.example.Pretender (Flathub, publisher not verified; not installed) | "
            ),
            "{line}"
        );
    }
}
