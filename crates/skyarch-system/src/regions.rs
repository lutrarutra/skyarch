//! Languages, keyboards and time zones, from the lists the system has of them: glibc's locales,
//! xkeyboard-config's layouts, tzdata's zones. One choice suggests the next: English for Britain
//! suggests the British keyboard and London's time.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::FileExt;
use std::path::Path;

use crate::desktop;

/// A language as it is spoken in a country: a locale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Language {
    /// `en_GB.UTF-8`.
    pub id: String,
    /// `Français (France), French`: in its own words first, and in English to be found by.
    pub name: String,
}

/// A keyboard layout, or one of its variants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keyboard {
    /// `de`.
    pub layout: String,
    /// `nodeadkeys`, or empty.
    pub variant: String,
    /// `German (no dead keys)`.
    pub name: String,
}

/// What the keyboard is set to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Xkb {
    pub layout: String,
    pub variant: String,
    pub options: &'static str,
}

/// A time zone, by its city.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Zone {
    /// `Europe/London`.
    pub id: String,
    /// `London, Britain (UK)`.
    pub name: String,
    /// `GB`; empty for UTC.
    country: String,
}

/// Layouts that type no Latin letters, by their names in xkeyboard-config: a user name can't be
/// typed with one alone.
const NOT_LATIN: &[&str] = &[
    "af", "am", "ara", "bd", "bg", "bt", "by", "dz", "eg", "et", "ge", "gr", "id", "il", "in",
    "iq", "ir", "kg", "kh", "kz", "la", "lk", "ma", "mk", "mm", "mn", "mv", "np", "pk", "rs", "ru",
    "sy", "th", "tj", "ua",
];

impl Keyboard {
    /// `de`, `de:nodeadkeys`.
    pub fn id(&self) -> String {
        if self.variant.is_empty() {
            self.layout.clone()
        } else {
            format!("{}:{}", self.layout, self.variant)
        }
    }

    /// Whether Latin letters can be typed with it.
    pub fn is_latin(&self) -> bool {
        !NOT_LATIN.contains(&self.layout.as_str())
            || ["Latin", "English", "(US"]
                .iter()
                .any(|l| self.name.contains(l))
    }

    /// What to set: without Latin letters it comes after the US layout, Alt + Shift switching.
    pub fn xkb(&self) -> Xkb {
        if self.is_latin() {
            Xkb {
                layout: self.layout.clone(),
                variant: self.variant.clone(),
                options: "",
            }
        } else {
            Xkb {
                layout: format!("us,{}", self.layout),
                variant: if self.variant.is_empty() {
                    String::new()
                } else {
                    format!(",{}", self.variant)
                },
                options: "grp:alt_shift_toggle",
            }
        }
    }
}

/// The languages, sorted by name.
pub fn languages() -> Vec<Language> {
    languages_in(Path::new("/usr/share/i18n"))
}

fn languages_in(i18n: &Path) -> Vec<Language> {
    let supported = fs::read_to_string(i18n.join("SUPPORTED")).unwrap_or_default();
    let mut languages: Vec<Language> = supported
        .lines()
        .filter_map(|line| {
            // Those in UTF-8, whether their names say it (`en_GB.UTF-8`) or not (`hi_IN`).
            let (id, charset) = line.split_once(char::is_whitespace)?;
            if charset.trim() != "UTF-8" {
                return None;
            }
            let locale = id.strip_suffix(".UTF-8").unwrap_or(id);
            // Not C.
            if !locale.contains('_') {
                return None;
            }
            let file = fs::read(i18n.join("locales").join(locale)).ok()?;
            let mut name = language_name(&String::from_utf8_lossy(&file))?;
            // A spelling or dialect: `be_BY@latin` beside `be_BY`.
            if let Some((_, kind)) = locale.split_once('@') {
                name.push_str(", ");
                name.push_str(kind);
            }
            Some(Language {
                id: id.to_owned(),
                name,
            })
        })
        .collect();
    languages.sort_by_key(|language| language.name.to_lowercase());
    languages.dedup();
    languages
}

/// The locales that programs can use now: those that `locale-gen` made of the ones there are.
#[derive(Debug, Clone, Default)]
pub struct Generated(HashSet<String>);

impl Generated {
    pub fn read() -> Generated {
        Generated::in_folder(Path::new("/usr/lib/locale"))
    }

    /// Those in glibc's archive, and those in folders of their own.
    fn in_folder(folder: &Path) -> Generated {
        let mut names = archived(&folder.join("locale-archive")).unwrap_or_default();
        let folders = fs::read_dir(folder).into_iter().flatten().flatten();
        let folders = folders.filter(|entry| entry.path().join("LC_CTYPE").exists());
        names.extend(folders.filter_map(|entry| entry.file_name().into_string().ok()));
        Generated(names.iter().map(|name| plain(name)).collect())
    }

    pub fn has(&self, locale: &str) -> bool {
        let locale = plain(locale);
        // These are a part of glibc itself.
        ["C", "POSIX", "C.utf8"].contains(&locale.as_str()) || self.0.contains(&locale)
    }
}

/// `en_GB.UTF-8` as glibc writes it: `en_GB.utf8`.
fn plain(locale: &str) -> String {
    let Some((language, codeset)) = locale.split_once('.') else {
        return locale.to_owned();
    };
    let codeset = codeset.chars().filter(char::is_ascii_alphanumeric);
    format!("{language}.{}", codeset.collect::<String>().to_lowercase())
}

/// The names in glibc's `locale-archive`: a table of hashes that point to them, and to their data.
/// Only that is read; the data can be hundreds of megabytes.
fn archived(archive: &Path) -> Option<Vec<String>> {
    const MAGIC: u32 = 0xde02_0109;
    /// More than ten times what all of glibc's locales need.
    const MOST: u32 = 1 << 20;
    let numbers = |bytes: &[u8]| -> Vec<u32> {
        let (numbers, _) = bytes.as_chunks::<4>();
        numbers.iter().map(|n| u32::from_ne_bytes(*n)).collect()
    };
    let file = fs::File::open(archive).ok()?;
    let part = |from: u32, len: u32| {
        let mut bytes = vec![0; len.min(MOST) as usize];
        file.read_exact_at(&mut bytes, from.into()).ok()?;
        Some(bytes)
    };
    let head = numbers(&part(0, 32)?);
    // magic, serial, the table's place, used, size, the names' place, used, size
    let [MAGIC, _, table, _, size, names, used, _] = head[..] else {
        return None;
    };
    let table = numbers(&part(table, size.checked_mul(12)?)?);
    let words = part(names, used)?;
    let (entries, _) = table.as_chunks::<3>();
    let named = entries.iter().filter(|entry| entry[2] != 0);
    let named = named.filter_map(|entry| {
        let from = entry[1].checked_sub(names)? as usize;
        let name = words.get(from..)?.split(|byte| *byte == 0).next()?;
        String::from_utf8(name.to_vec()).ok()
    });
    Some(named.collect())
}

/// The language's name from its locale's source: its own, the country's, and the English one.
fn language_name(source: &str) -> Option<String> {
    let field = |key: &str| {
        source.lines().find_map(|line| {
            let value = line.trim_start().strip_prefix(key)?;
            let value = value.strip_prefix([' ', '\t'])?.trim();
            let value = value.strip_prefix('"')?.split('"').next()?;
            Some(unescaped(value)).filter(|v| !v.is_empty())
        })
    };
    let english = field("language")?;
    let own = field("lang_name").unwrap_or_else(|| english.clone());
    let country = field("country_name").or_else(|| field("territory"))?;
    let mut name = format!("{} ({country})", capital(&own));
    // Not said twice: English (United States), American English.
    if english != own && !english.ends_with(&own) {
        name.push_str(", ");
        name.push_str(&english);
    }
    Some(name)
}

/// `fran<U00E7>ais` as `français`.
fn unescaped(text: &str) -> String {
    let mut plain = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("<U") {
        plain.push_str(before);
        let letter = after.split_once('>').and_then(|(code, after)| {
            let letter = u32::from_str_radix(code, 16)
                .ok()
                .and_then(char::from_u32)?;
            Some((letter, after))
        });
        match letter {
            Some((letter, after)) => {
                plain.push(letter);
                rest = after;
            }
            None => {
                plain.push_str("<U");
                rest = after;
            }
        }
    }
    plain + rest
}

fn capital(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// The two parts of a locale's name: `de` and `AT`.
fn parts(locale: &str) -> Option<(&str, &str)> {
    locale.split(['.', '@']).next()?.split_once('_')
}

/// The keyboards, sorted by name.
pub fn keyboards() -> Vec<Keyboard> {
    let list = fs::read_to_string("/usr/share/X11/xkb/rules/evdev.lst").unwrap_or_default();
    keyboards_in(&list)
}

impl Xkb {
    /// To set in place of `before`, whose options stay, but for how it switched between layouts.
    pub fn after(self, before: &desktop::Keyboard) -> desktop::Keyboard {
        let others = before.options.split(',');
        let others = others.filter(|option| !option.is_empty() && !option.starts_with("grp:"));
        let own = Some(self.options).filter(|own| !own.is_empty());
        desktop::Keyboard {
            layout: self.layout,
            variant: self.variant,
            options: own.into_iter().chain(others).collect::<Vec<_>>().join(","),
        }
    }
}

/// The one of `keyboards` that is set; none when several are that wouldn't be set together here.
pub fn keyboard_set<'a>(
    now: &desktop::Keyboard,
    keyboards: &'a [Keyboard],
) -> Option<&'a Keyboard> {
    keyboards.iter().find(|keyboard| {
        let xkb = keyboard.xkb();
        xkb.layout == now.layout && xkb.variant == now.variant
            // Alone, as another program sets it.
            || keyboard.layout == now.layout && keyboard.variant == now.variant
    })
}

/// From xkeyboard-config's list: sections that start with `! layout`, `! variant`.
fn keyboards_in(list: &str) -> Vec<Keyboard> {
    let mut section = "";
    let mut keyboards = Vec::new();
    for line in list.lines() {
        if let Some(name) = line.strip_prefix('!') {
            section = name.trim();
            continue;
        }
        let Some((id, about)) = line.trim().split_once(char::is_whitespace) else {
            continue;
        };
        let about = about.trim();
        match section {
            // Its symbols are the user's own file.
            "layout" if id != "custom" => keyboards.push(Keyboard {
                layout: id.into(),
                variant: String::new(),
                name: about.into(),
            }),
            "variant" => {
                if let Some((layout, name)) = about.split_once(": ") {
                    keyboards.push(Keyboard {
                        layout: layout.into(),
                        variant: id.into(),
                        name: name.into(),
                    });
                }
            }
            _ => {}
        }
    }
    keyboards.sort_by_key(|keyboard| keyboard.name.to_lowercase());
    keyboards
}

/// The keyboard people with this locale mostly have; the US one when it can't be told.
pub fn keyboard_for<'a>(locale: &str, keyboards: &'a [Keyboard]) -> Option<&'a Keyboard> {
    let find = |layout: &str| {
        keyboards
            .iter()
            .find(|k| k.layout == layout && k.variant.is_empty())
    };
    let (language, country) = parts(locale)?;
    // Layouts are named after countries. English is written on a US one, but in a few.
    let layout = match (language, country) {
        ("en", "GB" | "IE") => "gb".to_owned(),
        ("en", _) => "us".to_owned(),
        // The country's own is another language's.
        ("fr" | "de" | "it", "CH") => "ch".to_owned(),
        ("fr", "CA") => "ca".to_owned(),
        ("es", "ES") => "es".to_owned(),
        ("es", _) => "latam".to_owned(),
        ("ar", _) => "ara".to_owned(),
        (_, country) => country.to_lowercase(),
    };
    find(&layout).or_else(|| find("us"))
}

/// The time zones, sorted by city, and UTC.
pub fn zones() -> Vec<Zone> {
    let read = |name: &str| {
        fs::read_to_string(Path::new("/usr/share/zoneinfo").join(name)).unwrap_or_default()
    };
    zones_in(&read("zone.tab"), &read("iso3166.tab"))
}

/// From tzdata's tables. `zone.tab` rather than `zone1970.tab`, which has one city for countries
/// whose clocks agree since 1970: Stockholm would have to look for Berlin.
fn zones_in(table: &str, countries: &str) -> Vec<Zone> {
    fn rows(text: &str) -> impl Iterator<Item = Vec<&str>> {
        text.lines()
            .filter(|line| !line.starts_with('#'))
            .map(|line| line.split('\t').collect())
    }
    let countries: HashMap<&str, &str> = rows(countries)
        .filter_map(|row| Some((*row.first()?, *row.get(1)?)))
        .collect();
    let mut zones: Vec<Zone> = rows(table)
        .filter_map(|row| {
            let (country, id) = (*row.first()?, *row.get(2)?);
            let city = id.rsplit('/').next()?.replace('_', " ");
            let name = match countries.get(country) {
                Some(country) => format!("{city}, {country}"),
                None => city,
            };
            Some(Zone {
                id: id.into(),
                name,
                country: country.into(),
            })
        })
        .collect();
    zones.sort_by_key(|zone| zone.name.to_lowercase());
    zones.push(Zone {
        id: "UTC".into(),
        name: "UTC".into(),
        country: String::new(),
    });
    zones
}

/// The time zone this system is set to. None for UTC, which is what a system has before anybody
/// has set it, and for one that isn't among `zones`.
pub fn zone_set(zones: &[Zone]) -> Option<&Zone> {
    zone_of(&fs::read_link("/etc/localtime").ok()?, zones)
}

/// By what `/etc/localtime` points to.
fn zone_of<'a>(link: &Path, zones: &'a [Zone]) -> Option<&'a Zone> {
    let (_, id) = link.to_str()?.split_once("/zoneinfo/")?;
    zones.iter().find(|zone| zone.id == id && id != "UTC")
}

/// The time zone to suggest to people with this locale, if their country has only one.
pub fn zone_for<'a>(locale: &str, zones: &'a [Zone]) -> Option<&'a Zone> {
    let (_, country) = parts(locale)?;
    let mut theirs = zones.iter().filter(|zone| zone.country == country);
    let first = theirs.next()?;
    theirs.next().is_none().then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYBOARDS: &str = "! model\n  pc105  Generic\n\n! layout\n  custom  A user-defined\n  \
        us  English (US)\n  de  German\n  ch  German (Switzerland)\n  gb  English (UK)\n  \
        ru  Russian\n  rs  Serbian\n  latam  Spanish (Latin American)\n\n\
        ! variant\n  nodeadkeys  de: German (no dead keys)\n  \
        latin  rs: Serbian (Latin)\n  phonetic  ru: Russian (phonetic)\n\n\
        ! option\n  grp  Switching\n";

    fn keyboard(id: &str) -> Keyboard {
        let found = keyboards_in(KEYBOARDS).into_iter().find(|k| k.id() == id);
        found.unwrap_or_else(|| panic!("no {id}"))
    }

    #[test]
    fn keyboards_come_from_xkeyboard_configs_list() {
        let all = keyboards_in(KEYBOARDS);
        assert_eq!(all.len(), 10);
        assert_eq!(all[0].name, "English (UK)");
        let dead = keyboard("de:nodeadkeys");
        assert_eq!(
            (dead.layout.as_str(), dead.variant.as_str()),
            ("de", "nodeadkeys")
        );
        assert_eq!(dead.xkb().layout, "de");
    }

    #[test]
    fn a_keyboard_without_latin_letters_comes_with_one_that_has_them() {
        let russian = keyboard("ru").xkb();
        assert_eq!(russian.layout, "us,ru");
        assert_eq!(russian.variant, "");
        assert_eq!(russian.options, "grp:alt_shift_toggle");
        assert_eq!(keyboard("ru:phonetic").xkb().variant, ",phonetic");
        assert_eq!(keyboard("rs").xkb().layout, "us,rs");
        assert_eq!(keyboard("rs:latin").xkb().layout, "rs");
    }

    #[test]
    fn a_keyboard_takes_the_place_of_another() {
        let all = keyboards_in(KEYBOARDS);
        let mut now = desktop::Keyboard {
            layout: "de".into(),
            variant: "nodeadkeys".into(),
            options: "ctrl:nocaps".into(),
        };
        assert_eq!(keyboard_set(&now, &all).unwrap().id(), "de:nodeadkeys");
        now = keyboard("ru:phonetic").xkb().after(&now);
        assert_eq!(now.options, "grp:alt_shift_toggle,ctrl:nocaps");
        assert_eq!(keyboard_set(&now, &all).unwrap().id(), "ru:phonetic");
        now = keyboard("ch").xkb().after(&now);
        assert_eq!(
            (now.variant.as_str(), now.options.as_str()),
            ("", "ctrl:nocaps")
        );
        now.layout = "ch,gb".into();
        assert_eq!(keyboard_set(&now, &all), None);
    }

    #[test]
    fn the_language_suggests_the_keyboard() {
        let all = keyboards_in(KEYBOARDS);
        let layout = |locale: &str| keyboard_for(locale, &all).unwrap().layout.clone();
        assert_eq!(layout("de_CH.UTF-8"), "ch");
        assert_eq!(layout("de_DE.UTF-8"), "de");
        assert_eq!(layout("en_GB.UTF-8"), "gb");
        assert_eq!(layout("en_IN.UTF-8"), "us", "not one without Latin letters");
        assert_eq!(layout("es_MX.UTF-8"), "latam");
        assert_eq!(layout("de_CH@formal"), "ch");
        assert_eq!(layout("tlh_XX.UTF-8"), "us", "no such country");
    }

    #[test]
    fn zones_are_found_by_city_and_country() {
        let zones = zones_in(
            "# comment\nGB\t+513030-0000731\tEurope/London\n\
             US\t+404251-0740023\tAmerica/New_York\tEastern\n\
             US\t+340308-1181434\tAmerica/Los_Angeles\tPacific\n",
            "#code\tname\nGB\tBritain (UK)\nUS\tUnited States\n",
        );
        let names: Vec<&str> = zones.iter().map(|z| z.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "London, Britain (UK)",
                "Los Angeles, United States",
                "New York, United States",
                "UTC"
            ]
        );
        assert_eq!(zone_for("en_GB.UTF-8", &zones).unwrap().id, "Europe/London");
        assert_eq!(zone_for("en_US.UTF-8", &zones), None, "which of the two?");
        assert_eq!(zone_for("de_DE.UTF-8", &zones), None);

        let set = |link: &str| zone_of(Path::new(link), &zones).map(|zone| zone.id.as_str());
        for link in [
            "../usr/share/zoneinfo/Europe/London",
            "/usr/share/zoneinfo/Europe/London",
        ] {
            assert_eq!(set(link), Some("Europe/London"));
        }
        for nobodys in [
            "/usr/share/zoneinfo/UTC",
            "/usr/share/zoneinfo/Etc/UTC",
            "/etc/zone",
        ] {
            assert_eq!(set(nobodys), None, "{nobodys}");
        }
    }

    #[test]
    fn a_language_is_named_in_its_own_words() {
        let britain = "language   \"British English\"\nterritory  \"United Kingdom\"\n\
            country_name \"United Kingdom\"\nlang_name     \"English\"\n";
        assert_eq!(language_name(britain).unwrap(), "English (United Kingdom)");
        let france = "language \"French\"\nterritory \"France\"\nlang_name \"fran<U00E7>ais\"\n";
        assert_eq!(language_name(france).unwrap(), "Français (France), French");
        let us = "language \"American English\"\ncountry_name \"United States\"\n\
            lang_name \"English\"\n";
        assert_eq!(language_name(us).unwrap(), "English (United States)");
        assert_eq!(unescaped("a<Ub"), "a<Ub");
    }

    #[test]
    fn what_was_generated_is_read_from_glibcs_archive() {
        let folder = std::env::temp_dir().join(format!("skyarch-locales-{}", std::process::id()));
        fs::create_dir_all(folder.join("fr_FR.utf8")).unwrap();
        fs::create_dir_all(folder.join("it_IT.utf8")).unwrap();
        fs::write(folder.join("fr_FR.utf8/LC_CTYPE"), "").unwrap();
        // Three places in the table: one is taken, one empty, one was deleted.
        let names = b"en_GB.utf8\0sv_SE.utf8\0";
        let (table, text) = (32, 32 + 36);
        let head = [0xde02_0109, 1, table, 1, 3, text, names.len() as u32, 100];
        let entries = [7, text, 500, 0, 0, 0, 9, text + 11, 0];
        let numbers = head.iter().chain(&entries);
        let mut archive: Vec<u8> = numbers.flat_map(|n: &u32| n.to_ne_bytes()).collect();
        archive.extend(names);
        fs::write(folder.join("locale-archive"), &archive).unwrap();
        let generated = Generated::in_folder(&folder);
        assert!(generated.has("en_GB.UTF-8") && generated.has("fr_FR.UTF-8"));
        assert!(!generated.has("sv_SE.UTF-8") && !generated.has("it_IT.UTF-8"));
        assert!(!generated.has("en_GB") && generated.has("C.UTF-8"));
        // One that ends too early, and none.
        fs::write(folder.join("locale-archive"), &archive[..50]).unwrap();
        assert!(!Generated::in_folder(&folder).has("en_GB.UTF-8"));
        fs::remove_dir_all(&folder).unwrap();
        assert!(Generated::in_folder(&folder).has("C"));
    }

    /// The lists of this computer, where it has them.
    #[test]
    fn the_systems_lists_are_read() {
        let languages = languages();
        if !languages.is_empty() {
            let britain = languages.iter().find(|l| l.id == "en_GB.UTF-8").unwrap();
            assert_eq!(britain.name, "English (United Kingdom)");
            assert!(languages.len() > 250, "{}", languages.len());
            // Those whose names don't say that they are in UTF-8, and other spellings.
            let name = |id: &str| &languages.iter().find(|l| l.id == id).unwrap().name;
            assert!(name("hi_IN").contains("Hindi"));
            assert!(name("be_BY@latin").ends_with("Belarusian, latin"));
            assert!(!languages.iter().any(|l| l.id.starts_with("C.")));
        }
        let keyboards = keyboards();
        if !keyboards.is_empty() {
            assert_eq!(
                keyboard_for("fr_FR.UTF-8", &keyboards).unwrap().layout,
                "fr"
            );
            // A layout of another language named like the country isn't noticed here: said by name.
            for id in NOT_LATIN {
                assert!(keyboards.iter().any(|k| k.layout == *id), "{id} is gone");
            }
        }
        let zones = zones();
        if zones.len() > 1 {
            assert_eq!(
                zone_for("sv_SE.UTF-8", &zones).unwrap().id,
                "Europe/Stockholm"
            );
        }
    }
}
