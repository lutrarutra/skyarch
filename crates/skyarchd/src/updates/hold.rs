//! The sign to wait: a small file that skyarch's makers put on the web when a version from Arch breaks something of
//! skyarch, as their daily build finds out. docs/updates.md says how it is written.
//!
//! It can only advise. The person may update all the same, one that is forgotten ends by itself after at most
//! [`LONGEST`], and one that is missing or can't be read is none. So whoever could write it could delay an update by days,
//! and nothing else: https from an address of our own is enough for that, without a signature.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use skyarch_system::updates::{Found, Hold};

use crate::settled::visible;

/// Where it is. If this is empty, nothing is asked over the network.
pub const ADDRESS: &str = "https://r2.skyarch.ai/wait.json";
/// The most that is read of it.
pub const MAX: u64 = 64 << 10;
/// How long one holds at most, whatever it says itself, in seconds.
const LONGEST: i64 = 7 * 86400;
/// The longest reason that is shown.
const MAX_WHY: usize = 300;

/// The file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Holds {
    holds: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Entry {
    /// The versions that are better waited out, by the package's name.
    versions: BTreeMap<String, String>,
    /// The kind of computer it is about, `x86_64` or `aarch64`; all without it.
    #[serde(default)]
    arch: Option<String>,
    /// A sentence for the person.
    why: String,
    #[serde(with = "time")]
    from: i64,
    #[serde(with = "time")]
    until: i64,
}

/// A time as the file has it, `2026-12-26T06:00:00Z`, in seconds.
mod time {
    use jiff::Timestamp;
    use serde::de::Error;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(at: &i64, to: S) -> Result<S::Ok, S::Error> {
        let at = Timestamp::from_second(*at).unwrap_or_default();
        at.to_string().serialize(to)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<i64, D::Error> {
        let at: Timestamp = String::deserialize(from)?
            .parse()
            .map_err(D::Error::custom)?;
        Ok(at.as_second())
    }
}

impl Holds {
    /// What a file says; nothing if it is none.
    pub fn read(file: &[u8]) -> Holds {
        serde_json::from_slice(file).unwrap_or_else(|e| {
            eprintln!("skyarchd: the sign to wait with updates can't be read: {e}");
            Holds::default()
        })
    }

    /// Why to wait `now` with what was `found` on a computer of `arch`, if there is a reason.
    pub fn of(&self, found: &Found, arch: &str, now: i64) -> Option<Hold> {
        let comes = |(name, version): (&String, &String)| {
            let mut all = found.system.items.iter().chain(&found.skyarch.items);
            all.any(|item| item.name == *name && item.to == *version)
        };
        self.holds.iter().find_map(|entry| {
            let from = entry.from;
            let until = entry.until.min(from.saturating_add(LONGEST));
            let here = entry.arch.as_deref().is_none_or(|of| of == arch);
            let holds = here && (from..until).contains(&now) && entry.versions.iter().any(comes);
            holds.then(|| Hold {
                why: visible(&entry.why.chars().take(MAX_WHY).collect::<String>()),
                until,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use skyarch_system::updates::{Item, Part};

    use super::*;

    const FILE: &str = r#"{ "holds": [{
        "versions": { "mesa": "1:27.1-1" },
        "arch": "aarch64",
        "why": "With this version windows stay black. A repaired one is on its way.",
        "from": "2026-12-26T06:00:00Z",
        "until": "2026-12-28T06:00:00Z"
    }] }"#;

    fn found(version: &str) -> Found {
        let item = Item {
            name: "mesa".into(),
            to: version.into(),
            ..Item::default()
        };
        Found {
            system: Part {
                items: vec![item],
                download: 1,
            },
            ..Found::default()
        }
    }

    fn at(time: &str) -> i64 {
        time.parse::<jiff::Timestamp>().unwrap().as_second()
    }

    #[test]
    fn it_holds_only_its_versions_on_its_computers_and_in_its_time() {
        let holds = Holds::read(FILE.as_bytes());
        let during = at("2026-12-27T00:00:00Z");
        let hold = holds.of(&found("1:27.1-1"), "aarch64", during).unwrap();
        assert!(hold.why.starts_with("With this version"));
        assert_eq!(hold.until, at("2026-12-28T06:00:00Z"));
        assert_eq!(holds.of(&found("1:27.1-2"), "aarch64", during), None);
        assert_eq!(holds.of(&found("1:27.1-1"), "x86_64", during), None);
        assert_eq!(holds.of(&Found::default(), "aarch64", during), None);
        for over in ["2026-12-26T05:59:59Z", "2026-12-28T06:00:00Z"] {
            assert_eq!(holds.of(&found("1:27.1-1"), "aarch64", at(over)), None);
        }
    }

    #[test]
    fn a_forgotten_one_ends_by_itself() {
        let holds = Holds::read(FILE.replace("2026-12-28", "2099-12-28").as_bytes());
        let holds = |time| holds.of(&found("1:27.1-1"), "aarch64", at(time));
        assert!(holds("2027-01-02T05:00:00Z").is_some());
        assert_eq!(holds("2027-01-02T06:00:00Z"), None);
    }

    #[test]
    fn what_cant_be_read_holds_nothing() {
        for file in [
            "",
            "<html>not found</html>",
            r#"{"holds":[{"why":"x"}]}"#,
            "{}",
        ] {
            assert_eq!(Holds::read(file.as_bytes()), Holds::default(), "{file}");
        }
    }
}
