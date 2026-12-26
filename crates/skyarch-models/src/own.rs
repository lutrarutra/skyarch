//! Harness programs skyarch keeps a copy of its own of, in folders of its own.
//!
//! They are started so that they have skyarch's tools and no others. That rests on how one version of
//! each behaves, so skyarch installs that version ([`Program`]) and starts no other: not one on `PATH`,
//! and it doesn't update itself. A copy that the user installs for their own work is another program:
//! neither has the other's version, sign-in, settings, MCP servers, plugins or history, and signing out
//! of one, or deleting it, does nothing to the other:
//!
//! - what stays (the program, its sign-in) is under `$XDG_DATA_HOME/skyarch/<agent>` ([`data`]);
//! - what may hold something of the desktop is under `$XDG_RUNTIME_DIR/skyarch/<agent>`, in memory,
//!   and goes with its process ([`Passing`]).

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::{Error, Result};

/// The version of a harness's program that skyarch installs and starts. Another version, or another
/// program that speaks the same protocol, is a change here alone.
#[derive(Debug)]
pub struct Program {
    /// For people: `Pi`.
    pub name: &'static str,
    pub version: &'static str,
    /// The address of the folder with the release's files.
    pub release: &'static str,
    pub sums: Sums,
    pub archives: &'static [Archive],
    /// The program in the unpacked archive.
    pub path: &'static str,
}

/// The file of a release with the SHA-256 of the others.
#[derive(Debug, Clone, Copy)]
pub enum Sums {
    /// As `sha256sum` writes them.
    List(&'static str),
    /// JSON, with the `checksum` of each of its `platforms`, which the file's folder is named after.
    Manifest(&'static str),
}

/// A release's `.tar.gz` for one kind of processor, or the program itself.
#[derive(Debug)]
pub struct Archive {
    /// As [`std::env::consts::ARCH`] names it.
    pub arch: &'static str,
    pub file: &'static str,
    /// What its maker published when skyarch took this version up.
    pub sha256: &'static str,
}

impl Program {
    /// Where it is under `folder`, once installed.
    pub fn at(&self, folder: &Path) -> PathBuf {
        folder.join(self.version).join(self.path)
    }

    /// The version in what it answers to `--version`: its first word that begins with a digit.
    pub fn said_version(&self, answer: &str) -> Option<String> {
        answer
            .split_whitespace()
            .map(|word| word.trim_start_matches('v'))
            .find(|word| word.starts_with(|c: char| c.is_ascii_digit()))
            .map(str::to_owned)
    }
}

fn invalid(why: impl Into<String>) -> Error {
    Error::Invalid(why.into())
}

fn absolute(var: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

/// Where the agent `id` keeps what stays: `$XDG_DATA_HOME/skyarch/<id>`.
pub fn data(id: &str) -> Result<PathBuf> {
    let data = absolute("XDG_DATA_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/share")))
        .ok_or_else(|| invalid("HOME isn't set"))?;
    Ok(data.join("skyarch").join(id))
}

/// The user's runtime folder, in memory: `$XDG_RUNTIME_DIR`.
pub fn runtime() -> Result<PathBuf> {
    absolute("XDG_RUNTIME_DIR").ok_or_else(|| invalid("XDG_RUNTIME_DIR isn't set"))
}

/// Makes `dir` and those above it that are missing, for the user only.
pub fn folder(dir: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

/// Deletes all in `dir` but what `keep` says.
pub fn sweep(dir: &Path, keep: impl Fn(&OsStr) -> bool) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !keep(&entry.file_name()) {
            // A link is deleted, not followed.
            remove(&entry.path(), entry.file_type()?.is_dir())?;
        }
    }
    Ok(())
}

fn remove(path: &Path, is_dir: bool) -> io::Result<()> {
    let removed = if is_dir {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    match removed {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Writes `path` in one rename, for the user only: another process may be reading it.
pub fn write(path: &Path, text: &str) -> io::Result<()> {
    static WRITTEN: AtomicU32 = AtomicU32::new(0);
    let n = WRITTEN.fetch_add(1, Ordering::Relaxed);
    let new = path.with_file_name(format!(".skyarch-{}-{n}", std::process::id()));
    let written = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&new)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .and_then(|()| fs::rename(&new, path));
    if written.is_err() {
        let _ = fs::remove_file(&new);
    }
    written
}

/// A folder in memory for one process of a harness, deleted with this. Those left by a skyarch
/// that was killed go when the next is made.
#[derive(Debug)]
pub struct Passing(PathBuf);

impl Passing {
    /// One for the agent `id`: `$XDG_RUNTIME_DIR/skyarch/<id>/<process>-<number>`.
    pub fn new(id: &str) -> Result<Passing> {
        Passing::under(&runtime()?.join("skyarch").join(id))
    }

    pub fn under(dir: &Path) -> Result<Passing> {
        static MADE: AtomicU32 = AtomicU32::new(0);
        folder(dir)?;
        sweep(dir, |name| {
            let process = name.to_str().and_then(|name| name.split('-').next());
            process.is_some_and(|pid| Path::new("/proc").join(pid).exists())
        })?;
        let n = MADE.fetch_add(1, Ordering::Relaxed);
        let own = dir.join(format!("{}-{n}", std::process::id()));
        folder(&own)?;
        Ok(Passing(own))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The folder `name` in it, made if it is missing.
    pub fn folder(&self, name: &str) -> Result<PathBuf> {
        let dir = self.0.join(name);
        folder(&dir)?;
        Ok(dir)
    }
}

impl Drop for Passing {
    fn drop(&mut self) {
        if let Err(e) = remove(&self.0, true) {
            eprintln!("skyarch: {} stays: {e}", self.0.display());
        }
    }
}

/// `program` with nothing of the user's environment, so none of the API keys in it either: only
/// `HOME` and `TMPDIR`, and what every program needs.
pub fn command(program: &Path, home: &Path, temporary: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("HOME", home)
        .env("TMPDIR", temporary)
        .env("PATH", "/usr/bin")
        .env("LANG", "C.UTF-8");
    command
}

/// Has `command`, an agent's own sign-in, run in the user's terminal. The browser it would start is
/// told to fail: it would run in the agent's folders, not with the user's own pages and sign-ins. The
/// agent shows the address then, which the user opens.
pub fn in_terminal(command: &mut Command) {
    if let Some(terminal) = std::env::var_os("TERM") {
        command.env("TERM", terminal);
    }
    command.env("BROWSER", "/usr/bin/false");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_read_from_what_a_program_says() {
        let program = &crate::pi::PROGRAM;
        for said in ["1.11.0\n", "v1.11.0", "pi 1.11.0 (linux)"] {
            assert_eq!(program.said_version(said).as_deref(), Some("1.11.0"));
        }
        assert_eq!(program.said_version("no such option"), None);
    }

    #[test]
    fn a_passing_folder_goes_with_its_process() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("pi");
        folder(&dir.join("999999999-0/tmp")).unwrap();
        let one = Passing::under(&dir).unwrap();
        assert!(!dir.join("999999999-0").exists());
        let at = one.path().to_owned();
        fs::write(one.folder("tmp").unwrap().join("x"), "desktop").unwrap();
        // Another leaves it alone while its process lives.
        let two = Passing::under(&dir).unwrap();
        assert!(at.join("tmp/x").exists());
        let mode = at.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        drop(one);
        assert!(!at.exists() && two.path().exists());
    }

    #[test]
    fn a_sweep_keeps_what_it_is_told_and_follows_no_link() {
        let root = tempfile::tempdir().unwrap();
        let (dir, other) = (root.path().join("a"), root.path().join("b"));
        folder(&dir.join("extensions")).unwrap();
        folder(&other).unwrap();
        write(&other.join("kept"), "").unwrap();
        write(&dir.join("auth.json"), "").unwrap();
        std::os::unix::fs::symlink(&other, dir.join("link")).unwrap();
        sweep(&dir, |name| name == "auth.json").unwrap();
        let left: Vec<_> = fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(left.len(), 1);
        assert!(other.join("kept").exists());
    }
}
