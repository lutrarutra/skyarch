//! The file that says to wait with an update (docs/updates.md; skyarchd's updates/hold.rs reads it).

use std::fmt::Write;

use crate::store::Store;
use crate::{ARCHES, Result, Temporary, time, write};

/// Where it is.
const NAME: &str = "wait.json";
/// It may be some minutes old: every computer asks for it each time it looks for updates.
const CACHE: &str = "public, max-age=300";
/// As skyarchd has it: what is longer is cut, and what holds longer ends.
const MAX_WHY: usize = 300;
const MAX_DAYS: u32 = 7;

/// Holds nothing.
pub const NONE: &str = "{ \"holds\": [] }\n";

/// The file for these packages, as `name=version` with spaces between.
pub fn file(packages: &str, arch: &str, days: &str, why: &str) -> Result<String> {
    let days: u32 = days
        .parse()
        .ok()
        .filter(|days| (1..=MAX_DAYS).contains(days))
        .ok_or(format!("a wait is 1 to {MAX_DAYS} days long"))?;
    let format = "%Y-%m-%dT%H:%M:%SZ";
    let until = time(&format!("{days} days"), format)?;
    json(packages, arch, why, &time("now", format)?, &until)
}

fn json(packages: &str, arch: &str, why: &str, from: &str, until: &str) -> Result<String> {
    let mut versions = Vec::new();
    for package in packages.split_whitespace() {
        let known = |c: char| c.is_ascii_alphanumeric() || "@._+-:~".contains(c);
        match package.split_once('=') {
            Some((name, version))
                if !name.is_empty()
                    && !version.is_empty()
                    && name.chars().chain(version.chars()).all(known) =>
            {
                versions.push(format!("\"{name}\": \"{version}\""));
            }
            _ => return Err(format!("{package:?} isn't name=version")),
        }
    }
    let why = why.trim();
    if versions.is_empty() || why.is_empty() || why.chars().count() > MAX_WHY {
        return Err(format!(
            "a wait needs a package and a reason of at most {MAX_WHY} characters"
        ));
    }
    let arch = match arch {
        "both" => String::new(),
        one if ARCHES.contains(&one) => format!("\n      \"arch\": \"{one}\","),
        other => return Err(format!("{other:?} is neither of {ARCHES:?} nor both")),
    };
    Ok(format!(
        r#"{{
  "holds": [
    {{
      "versions": {{ {} }},{arch}
      "why": {},
      "from": "{from}",
      "until": "{until}"
    }}
  ]
}}
"#,
        versions.join(", "),
        quoted(why)
    ))
}

pub fn quoted(text: &str) -> String {
    let mut quoted = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => quoted.extend(['\\', c]),
            c if c.is_control() => write!(quoted, "\\u{:04x}", u32::from(c)).expect("a String"),
            c => quoted.push(c),
        }
    }
    quoted + "\""
}

pub fn put(content: &str) -> Result {
    let store = Store::open()?;
    let folder = Temporary::new()?;
    let file = folder.0.join(NAME);
    write(&file, content.as_bytes())?;
    store.put(NAME, &file, CACHE, false)?;
    println!("{}/{NAME} is now:\n{content}", store.public());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_written_as_the_docs_have_it() {
        let docs = concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/updates.md");
        let docs = std::fs::read_to_string(docs).unwrap();
        let (_, example) = docs.split_once("```json\n").unwrap();
        let (example, _) = example.split_once("```").unwrap();
        let file = json(
            "mesa=1:27.1-1",
            "aarch64",
            "With the new graphics driver the overlay stays black.",
            "2026-12-26T06:00:00Z",
            "2026-12-28T06:00:00Z",
        );
        assert_eq!(file.unwrap(), example);
    }

    #[test]
    fn what_makes_no_sense_isnt_put_up() {
        let json = |packages, arch, why| json(packages, arch, why, "", "");
        assert!(!json("a=1", "both", "Why").unwrap().contains("arch"));
        assert!(
            json("a=1", "both", "a \"b\"\n\\")
                .unwrap()
                .contains(r#""a \"b\"\u000a\\""#)
        );
        for (packages, arch, why) in [
            ("", "both", "Why"),
            ("mesa", "both", "Why"),
            ("mesa=", "both", "Why"),
            ("a=1\",\"b=2", "both", "Why"),
            ("a=1", "arm", "Why"),
            ("a=1", "both", " "),
            ("a=1", "both", &"x".repeat(301)),
        ] {
            assert!(json(packages, arch, why).is_err(), "{packages} {arch}");
        }
        for days in ["0", "8", "-1", "many"] {
            assert!(file("a=1", "both", days, "Why").is_err());
        }
    }
}
