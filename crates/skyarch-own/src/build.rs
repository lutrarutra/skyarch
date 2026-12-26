//! Making an own build of the source: the features that are on are put into a folder of their own, cargo builds that, and
//! the programs are put in one that is never written again, so what runs doesn't change under it.
//!
//! It is always the same folder that is built, never the source: cargo goes by the files' times, and would take what it
//! made of one for the other's.

use std::env;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;

use crate::features::Making;
use crate::source::Source;
use crate::{Build, Places, Result};

/// What is built, and with it the daemon's speech recognition.
const PACKAGES: [&str; 6] = [
    "skyarchd",
    "skyarch-shell",
    "skyarch-settings",
    "skyarch-links",
    "skyarch",
    "skyarch-flatpak",
];
/// The programs of these: all that become an own build's, and what the daemon starts from beside it.
const MADE: [&str; 6] = [
    "skyarchd",
    "skyarch-shell",
    "skyarch-settings",
    "skyarch-open-link",
    "skyarch",
    "skyarch-flatpak",
];
/// A first build takes about 2 GB on the disk, and more where the parts from others have to be fetched.
const DISK: u64 = 5 << 30;
/// The least memory that is free for a build, and what each further compiler beside the first takes.
const MEMORY: u64 = 4 << 30;
const MEMORY_EACH: u64 = 2 << 30;
/// Builds that are kept beside the chosen one, to go back to.
const KEPT: usize = 2;

/// What has to be there to build: a command, or a library that `pkg-config` knows, and the package it is in.
const TOOLS: [(&str, &str); 5] = [
    ("git", "git"),
    ("cargo", "rust"),
    ("cc", "gcc"),
    ("cmake", "cmake"),
    ("pkg-config", "pkgconf"),
];
const LIBRARIES: [(&str, &str); 4] = [
    ("gtk4", "gtk4"),
    ("gtk4-layer-shell-0", "gtk4-layer-shell"),
    ("flatpak", "flatpak"),
    ("xkbcommon", "libxkbcommon"),
];

fn runs(program: &str, args: &[&str]) -> bool {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command.status().is_ok_and(|status| status.success())
}

/// Those of [`missing`] that are to be installed: not Rust where rustup is there, which gets it without an administrator
/// (`rustup default stable`), and beside which the package can't be.
pub fn to_install() -> Vec<&'static str> {
    let mut packages = missing();
    if packages.contains(&"rust") && runs("rustup", &["--version"]) {
        packages.retain(|&package| package != "rust");
    }
    packages
}

/// Arch's packages that building needs and that aren't installed.
pub fn missing() -> Vec<&'static str> {
    let tools = TOOLS.iter().filter(|(tool, _)| !runs(tool, &["--version"]));
    let libraries = LIBRARIES
        .iter()
        .filter(|(library, _)| !runs("pkg-config", &["--exists", library]));
    tools
        .chain(libraries)
        .map(|(_, package)| *package)
        .collect()
}

/// Why the computer can't take a build now: little memory or a full disk.
pub fn room(places: &Places) -> Result {
    let free = available_memory();
    if free < MEMORY {
        return Err(format!(
            "a build needs {} of free memory, and there are {}: close some programs first",
            gigabytes(MEMORY),
            gigabytes(free)
        ));
    }
    // Where the builds go, or whatever of that is there already.
    let there = places.own.ancestors().find(|folder| folder.is_dir());
    let free = there.and_then(free_disk).unwrap_or(u64::MAX);
    if free < DISK {
        return Err(format!(
            "a build needs {} of free disk, and there are {}",
            gigabytes(DISK),
            gigabytes(free)
        ));
    }
    Ok(())
}

fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / f64::from(1 << 30))
}

/// The memory that programs can have without others going to the swap.
fn available_memory() -> u64 {
    let text = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let line = text
        .lines()
        .find_map(|line| line.strip_prefix("MemAvailable:"));
    let kilobytes = line.and_then(|line| line.split_whitespace().next()?.parse::<u64>().ok());
    kilobytes.map_or(u64::MAX, |k| k * 1024)
}

fn free_disk(folder: &Path) -> Option<u64> {
    let stat = rustix::fs::statvfs(folder).ok()?;
    Some(stat.f_bavail * stat.f_frsize)
}

/// How many compilers run at once: as many as there is memory for, so that the person's programs keep theirs.
fn jobs(memory: u64, processors: usize) -> usize {
    let more = memory.saturating_sub(MEMORY) / MEMORY_EACH;
    usize::try_from(more)
        .unwrap_or(usize::MAX)
        .saturating_add(1)
        .min(processors)
}

/// Where cargo fails.
pub const DOESNT_BUILD: &str = "it doesn't build: cargo says why above";

/// The name of the build of `commit`.
pub fn id(commit: &str) -> String {
    commit.chars().take(12).collect()
}

/// Builds what is committed in `source`, but for the features `off`. What cargo says goes to the terminal.
pub fn build(places: &Places, source: &Source, off: &[String]) -> Result<Build> {
    let official = places.official()?;
    source.fits(&official)?;
    let commit = source.without(off)?.map_err(|clash| clash.words())?;
    if commit == official.commit {
        return Err("all that is in it is switched off, which is the official version".into());
    }
    let build = Build {
        id: id(&commit),
        base: official.commit,
        version: official.version,
        changes: source.changes_in(&commit)?,
    };
    let folder = places
        .build(&build.id)
        .ok_or("Git names a commit in a new way")?;
    let making = Making::begin(places, &build)?;
    if places.read(&build.id).is_ok() {
        // The latest again, which is what is used if nobody says which.
        let file = fs::File::options()
            .append(true)
            .open(folder.join("build.json"));
        let _ = file.and_then(|file| file.set_modified(std::time::SystemTime::now()));
        return Ok(build);
    }
    let target = places.cache.join("own-target");
    let tree = places.cache.join("own-checkout");
    source.put_into(&tree, &commit)?;
    // Whoever uses the computer meanwhile comes first.
    let _ = rustix::process::nice(10);
    let mut cargo = Command::new("cargo");
    cargo.args([
        "build",
        "--release",
        "--locked",
        "--features",
        "skyarchd/speech",
    ]);
    for package in PACKAGES {
        cargo.args(["--package", package]);
    }
    if env::var_os("CARGO_BUILD_JOBS").is_none() {
        let processors = thread::available_parallelism().map_or(1, usize::from);
        cargo
            .arg("--jobs")
            .arg(jobs(available_memory(), processors).to_string());
    }
    let status = cargo
        .current_dir(&tree)
        .env("CARGO_TARGET_DIR", &target)
        // The packages' programs are optimised as a whole, which takes twice the memory and gains little.
        .envs([
            ("CARGO_PROFILE_RELEASE_LTO", "off"),
            ("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "16"),
        ])
        .status()
        .map_err(|e| format!("can't start cargo: {e}"))?;
    if !status.success() {
        return Err(DOESNT_BUILD.into());
    }
    if places.official()?.commit != build.base {
        return Err("skyarch was updated while it was built: skyarch own update".into());
    }
    let new = folder.with_extension("new");
    let _ = fs::remove_dir_all(&new);
    put(&tree, &target.join("release"), &new, &build)
        .map_err(|e| format!("{}: {e}", new.display()))?;
    source.patches(&commit, &new.join("patches"))?;
    for program in MADE {
        let mut try_it = Command::new(new.join("bin").join(program));
        try_it
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // Two of them know no `--version` and say so. 127: a library is missing.
        if !try_it
            .status()
            .is_ok_and(|status| status.code().is_some_and(|code| code != 127))
        {
            return Err(format!("{program} was built, but doesn't start"));
        }
    }
    let _ = fs::remove_dir_all(&folder);
    fs::rename(&new, &folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    tidy(places, &build);
    drop(making);
    Ok(build)
}

/// Puts what was built and what goes with it into `new`.
fn put(tree: &Path, release: &Path, new: &Path, build: &Build) -> std::io::Result<()> {
    fs::create_dir_all(new.join("bin"))?;
    for program in MADE {
        fs::copy(release.join(program), new.join("bin").join(program))?;
    }
    // The programs' settings, as a change may add one.
    let schemas = new.join("schemas");
    fs::create_dir_all(&schemas)?;
    for file in fs::read_dir(tree.join("config/glib-2.0"))?.flatten() {
        if file.path().extension().is_some_and(|e| e == "xml") {
            fs::copy(file.path(), schemas.join(file.file_name()))?;
        }
    }
    let compiled = Command::new("glib-compile-schemas")
        .arg("--strict")
        .arg(&schemas)
        .status()?;
    if !compiled.success() {
        return Err(std::io::Error::other(
            "the settings in config/glib-2.0 aren't right",
        ));
    }
    fs::write(new.join("build.json"), serde_json::to_vec_pretty(build)?)
}

/// Removes old builds, but for the chosen one and the latest.
fn tidy(places: &Places, new: &Build) {
    let runs = places.runs();
    let chosen = runs.chosen().map(|build| &build.id);
    let old = places.builds().into_iter();
    let old = old.filter(|build| build.id != new.id && Some(&build.id) != chosen);
    for build in old.skip(KEPT) {
        if let Some(folder) = places.build(&build.id) {
            let _ = fs::remove_dir_all(folder);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PROGRAMS;

    #[test]
    fn a_build_has_every_program_that_hands_over() {
        assert!(PROGRAMS.iter().all(|program| MADE.contains(program)));
    }

    #[test]
    fn as_many_compilers_as_there_is_memory_for() {
        let gb = |n: u64| n << 30;
        assert_eq!(jobs(gb(1), 8), 1);
        assert_eq!(jobs(gb(5), 8), 1);
        assert_eq!(jobs(gb(6), 8), 2);
        assert_eq!(jobs(gb(10), 8), 4);
        assert_eq!(jobs(gb(64), 8), 8);
    }

    #[test]
    fn old_builds_go_but_for_the_chosen_one() {
        let folder = tempfile::tempdir().unwrap();
        let places = Places::made_up(folder.path());
        let make = |id: &str| {
            let build = Build {
                id: id.into(),
                ..Build::default()
            };
            let folder = places.build(id).unwrap();
            fs::create_dir_all(&folder).unwrap();
            fs::write(
                folder.join("build.json"),
                serde_json::to_vec(&build).unwrap(),
            )
            .unwrap();
            thread::sleep(std::time::Duration::from_millis(15));
            build
        };
        make("a1");
        places.choose("a1").unwrap();
        for id in ["a2", "a3", "a4"] {
            make(id);
        }
        tidy(&places, &make("a5"));
        let left: Vec<String> = places.builds().into_iter().map(|b| b.id).collect();
        assert_eq!(left, ["a5", "a4", "a3", "a1"]);
    }
}
