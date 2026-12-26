//! `cargo xtask licenses`: the license texts of the crates that are linked into skyarch's programs, which their licenses ask
//! to come along with them. They are collected into [`FILE`], which the package installs. `cargo xtask ci` says when a
//! change of the crates makes it out of date.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use crate::{Result, SPEECH, workspace_root};

const FILE: &str = "packaging/licenses/rust-crates.txt";

/// The kinds of computer that there are packages for: some crates are only in one of them.
const TARGETS: [&str; 2] = ["aarch64-unknown-linux-gnu", "x86_64-unknown-linux-gnu"];

/// What the packages build (packaging/arch/skyarch-git, skyarch-installer).
const PROGRAMS: [&str; 11] = [
    "skyarchd",
    "skyarch",
    "skyarch-shell",
    "skyarch-greeter",
    "skyarch-login",
    "skyarch-settings",
    "skyarch-idle",
    "skyarch-flatpak",
    "skyarch-pkgd",
    "skyarch-links",
    "skyarch-install",
];

/// Folders of a crate that nothing is built from, or that would bring the licenses of its tests.
const NOT_BUILT: [&str; 6] = [
    "tests",
    "test",
    "examples",
    "benches",
    "target",
    "node_modules",
];

pub fn licenses(check: bool) -> Result {
    let root = workspace_root();
    let mut crates = BTreeMap::new();
    for target in TARGETS {
        linked(&metadata(&root, target)?, &mut crates)?;
    }
    let text = write(&crates)?;
    let file = root.join(FILE);
    if !check {
        fs::create_dir_all(file.parent().expect("a folder")).map_err(|e| e.to_string())?;
        fs::write(&file, text).map_err(|e| format!("{FILE}: {e}"))?;
        println!("{FILE}: the licenses of {} crates", crates.len());
        return Ok(());
    }
    if fs::read_to_string(&file).unwrap_or_default() == text {
        return Ok(());
    }
    Err(format!(
        "{FILE} isn't what the crates in Cargo.lock ask for: run `cargo xtask licenses`"
    ))
}

fn metadata(root: &Path, target: &str) -> Result<Value> {
    let out = Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--locked"])
        .args(["--features", SPEECH, "--filter-platform", target])
        .current_dir(root)
        .output()
        .map_err(|e| format!("cargo metadata: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "cargo metadata: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("cargo metadata: {e}"))
}

/// A crate by its name and version.
type Crates = BTreeMap<(String, String), Crate>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Crate {
    license: String,
    authors: Vec<String>,
    folder: PathBuf,
}

/// Adds the crates that the programs are linked with: not what only builds or tests them, nor macros, which run in the
/// compiler. Our own have the license of the source.
fn linked(metadata: &Value, crates: &mut Crates) -> Result {
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let packages: BTreeMap<String, Value> = list(&metadata["packages"])
        .into_iter()
        .map(|package| (text(&package["id"]), package))
        .collect();
    let nodes: BTreeMap<String, Value> = list(&metadata["resolve"]["nodes"])
        .into_iter()
        .map(|node| (text(&node["id"]), node))
        .collect();
    let is_macro = |package: &Value| {
        list(&package["targets"])
            .iter()
            .any(|target| list(&target["kind"]).iter().any(|k| k == "proc-macro"))
    };
    let mut left: Vec<String> = Vec::new();
    for program in PROGRAMS {
        let found = packages
            .iter()
            .find(|(_, package)| package["name"] == program && package["source"].is_null());
        left.push(
            found
                .ok_or(format!("there is no crate {program}"))?
                .0
                .clone(),
        );
    }
    let mut seen = BTreeSet::new();
    while let Some(id) = left.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let package = &packages[&id];
        if is_macro(package) {
            continue;
        }
        if !package["source"].is_null() {
            let manifest = PathBuf::from(text(&package["manifest_path"]));
            crates.insert(
                (text(&package["name"]), text(&package["version"])),
                Crate {
                    license: text(&package["license"]),
                    authors: list(&package["authors"]).iter().map(text).collect(),
                    folder: manifest.parent().unwrap_or(Path::new("")).to_owned(),
                },
            );
        }
        for dependency in list(&nodes[&id]["deps"]) {
            let normal = |kind: &Value| kind["kind"].is_null();
            if list(&dependency["dep_kinds"]).iter().any(normal) {
                left.push(text(&dependency["pkg"]));
            }
        }
    }
    Ok(())
}

/// The files of a crate that hold licenses, also of what it brings along, such as whisper.cpp.
fn texts(folder: &Path, into: &mut BTreeSet<String>) -> std::io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            if !NOT_BUILT.contains(&&*name) && !name.starts_with('.') {
                texts(&entry.path(), into)?;
            }
        } else if kind.is_file() && is_license(&name) {
            let bytes = fs::read(entry.path())?;
            let text = String::from_utf8_lossy(&bytes).replace('\r', "");
            let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
            let text = lines.join("\n").trim_matches('\n').to_owned();
            if !text.is_empty() {
                into.insert(text);
            }
        }
    }
    Ok(())
}

fn is_license(name: &str) -> bool {
    let named = [
        "license",
        "licence",
        "copying",
        "notice",
        "unlicense",
        "copyright",
    ]
    .iter()
    .any(|word| name.starts_with(word));
    let source = [
        ".rs", ".c", ".h", ".py", ".toml", ".cmake", ".html", ".sh", ".json",
    ];
    named && !source.iter().any(|ending| name.ends_with(ending))
}

fn write(crates: &Crates) -> Result<String> {
    // A text that several have in the same words is there once, however its lines are broken.
    let mut by_text: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
    let mut without = Vec::new();
    for ((name, version), one) in crates {
        let mut own = BTreeSet::new();
        texts(&one.folder, &mut own).map_err(|e| format!("{}: {e}", one.folder.display()))?;
        if own.is_empty() {
            let by = match one.authors.as_slice() {
                [] => String::new(),
                authors => format!(", by {}", authors.join(", ")),
            };
            without.push(format!("{name} {version} ({}){by}", one.license));
        }
        for text in own {
            let who = format!("{name} {version} ({})", one.license);
            let words: Vec<&str> = text.split_whitespace().collect();
            let same = by_text.entry(words.join(" "));
            let (_, all) = same.or_insert_with(|| (text, Vec::new()));
            if !all.contains(&who) {
                all.push(who);
            }
        }
    }
    let line = "=".repeat(80);
    let mut out = String::from(
        "The Rust crates that skyarch's programs are linked with, and their licenses. Where a crate lets one choose, all\n\
         that it comes with is here. Made by `cargo xtask licenses`; don't change it by hand.\n",
    );
    if !without.is_empty() {
        out.push_str("\nThese come without a file of their own. The texts of their licenses are among those below:\n\n");
        for one in without {
            writeln!(out, "  {one}").expect("a string");
        }
    }
    let mut parts: Vec<(Vec<String>, String)> = by_text
        .into_values()
        .map(|(text, who)| (who, text))
        .collect();
    parts.sort();
    for (who, text) in parts {
        write!(out, "\n{line}\n{}\n{line}\n\n{text}\n", who.join("\n")).expect("a string");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_linked_counts() {
        let package = |id: &str, source: Value, kind: &str| {
            serde_json::json!({"id": id, "name": id, "version": "1", "license": "MIT", "authors": [], "source": source,
                "manifest_path": format!("/{id}/Cargo.toml"), "targets": [{"kind": [kind]}]})
        };
        let node = |id: &str, on: &[(&str, Value)]| {
            let deps: Vec<Value> = (on.iter())
                .map(|(id, kind)| serde_json::json!({"pkg": id, "dep_kinds": [{"kind": kind}]}))
                .collect();
            serde_json::json!({"id": id, "deps": deps})
        };
        let registry = || Value::from("registry");
        let mut packages: Vec<Value> = PROGRAMS.map(|p| package(p, Value::Null, "bin")).into();
        let mut nodes: Vec<Value> = PROGRAMS[1..].iter().map(|p| node(p, &[])).collect();
        nodes.push(node(
            PROGRAMS[0],
            &[
                ("used", Value::Null),
                ("macro", Value::Null),
                ("tests", "dev".into()),
            ],
        ));
        packages.push(package("used", registry(), "lib"));
        packages.push(package("macro", registry(), "proc-macro"));
        packages.push(package("tests", registry(), "lib"));
        packages.push(package("builds", registry(), "lib"));
        nodes.push(node("used", &[("builds", "build".into())]));
        nodes.push(node("macro", &[]));
        let mut crates = Crates::new();
        let metadata = serde_json::json!({"packages": packages, "resolve": {"nodes": nodes}});
        linked(&metadata, &mut crates).unwrap();
        let names: Vec<_> = crates.keys().map(|(name, _)| &**name).collect();
        assert_eq!(names, ["used"]);
    }

    #[test]
    fn a_license_goes_by_its_files_name() {
        for name in [
            "license",
            "license-mit",
            "copying.txt",
            "unlicense",
            "notice",
            "licence.md",
        ] {
            assert!(is_license(name), "{name}");
        }
        for name in ["license.rs", "readme.md", "licenses.toml"] {
            assert!(!is_license(name), "{name}");
        }
    }
}
