//! What an icon in a set goes by.

use std::collections::BTreeMap;

use skyarch_apps::{App, Apps};

/// Before the ID of an app whose entry has no icon by name.
const BY_ID: &str = "skyarch-app-";
/// With a file's ending it still fits any file system.
const LONGEST: usize = 128;

/// The name that an icon theme has an app's picture under: the one in its desktop entry (`Icon=firefox`), which several
/// apps may share. An app whose entry names a file, or nothing, gets one from its ID, which only skyarch looks up.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key(String);

impl Key {
    /// `name` as a key, if it can name a file in a set and a theme: no folders, nothing hidden, no spaces.
    pub fn new(name: &str) -> Option<Key> {
        let good = |c: char| c.is_ascii_alphanumeric() || "._-+@~".contains(c);
        let fits = (1..=LONGEST).contains(&name.len()) && !name.starts_with(['.', '-']);
        (fits && name.chars().all(good)).then(|| Key(name.to_owned()))
    }

    /// The key of `app`'s icon. None only where neither its icon's name nor its ID can be one.
    pub fn of(app: &App) -> Option<Key> {
        // A symbolic icon is drawn in the text's colour: a picture under its name would lose its own.
        let named = app.icon.as_deref().filter(|i| !i.ends_with("-symbolic"));
        named.and_then(Key::new).or_else(|| {
            let id = app.id.strip_suffix(".desktop").unwrap_or(&app.id);
            Key::new(&format!("{BY_ID}{id}"))
        })
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// An icon of the installed apps, and whose it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub key: Key,
    /// The app's name, or the first one's.
    pub name: String,
    /// The other apps with the same icon.
    pub others: Vec<String>,
    /// What the entry says, for the icon the app has itself.
    pub icon: Option<String>,
}

/// The icons of the installed apps that menus show, by the apps' names. What `also` says of the hidden ones is in too.
pub fn installed(apps: &Apps, also: impl Fn(&App) -> bool) -> Vec<Named> {
    let mut all: BTreeMap<Key, Named> = BTreeMap::new();
    for app in apps.all() {
        if app.no_display && !also(app) {
            continue;
        }
        let Some(key) = Key::of(app) else { continue };
        all.entry(key.clone())
            .and_modify(|named| named.others.push(app.name.clone()))
            .or_insert_with(|| Named {
                key,
                name: app.name.clone(),
                others: Vec::new(),
                icon: app.icon.clone(),
            });
    }
    let mut all: Vec<Named> = all.into_values().collect();
    for named in &mut all {
        let name = named.name.clone();
        named.others.retain(|other| *other != name);
        named.others.sort_by_key(|other| other.to_lowercase());
        named.others.dedup();
    }
    all.sort_by_key(|named| named.name.to_lowercase());
    all
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_key_names_a_file_and_nothing_else() {
        for good in ["firefox", "org.gnome.Nautilus", "steam_icon_440", "c++"] {
            assert_eq!(Key::new(good).unwrap().as_str(), good);
        }
        let long = "a".repeat(LONGEST + 1);
        for bad in [
            "", ".", "..", ".hidden", "../x", "a/b", "a\\b", "a b", "a\n", "é", "-rf", &long,
        ] {
            assert_eq!(Key::new(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn each_icon_is_there_once_with_whose_it_is() {
        let folder = tempfile::tempdir().unwrap();
        let entry = |id: &str, name: &str, more: &str| {
            let text =
                format!("[Desktop Entry]\nType=Application\nExec=true\nName={name}\n{more}\n");
            fs::write(folder.path().join(format!("{id}.desktop")), text).unwrap();
        };
        entry("a", "Zebra", "Icon=shared");
        entry("b", "ape", "Icon=/opt/ape/icon.png");
        entry("c", "Cat", "Icon=shared");
        entry("d", "Dog", "");
        entry("e", "Elk", "Icon=elk-symbolic");
        entry("f", "Hidden", "Icon=hidden\nNoDisplay=true");
        entry("g", "An agent", "Icon=agent\nNoDisplay=true");
        let apps = Apps::load_from([folder.path().to_owned()]);
        let all = installed(&apps, |app| app.id == "g.desktop");
        let seen: Vec<_> = all
            .iter()
            .map(|n| (n.name.as_str(), n.key.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                ("An agent", "agent"),
                ("ape", "skyarch-app-b"),
                ("Dog", "skyarch-app-d"),
                ("Elk", "skyarch-app-e"),
                ("Zebra", "shared"),
            ]
        );
        assert_eq!(all[4].others, ["Cat"]);
    }
}
