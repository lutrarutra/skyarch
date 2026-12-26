//! The person's trash, as the desktop's file managers have it, so that they can put back what skyarch
//! moved there: freedesktop's Trash specification 1.0, for the trash in the home.
//!
//! Something in it is two files: the thing itself in `files`, and in `info` under the same name where
//! it was and when it went. A thing gets there by one rename, whole or not at all: from another disk
//! that can't be, and then it stays where it is.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use jiff::tz::TimeZone;
use rustix::fs::{CWD, RenameFlags};

/// How many names are tried for a thing whose own is taken.
const NAMES: u32 = 10_000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Trash(PathBuf);

impl Trash {
    pub fn at(dir: PathBuf) -> Trash {
        Trash(dir)
    }

    /// Moves what is at `path`, which is absolute, here. After an error it is where it was.
    pub fn take(&self, path: &Path) -> io::Result<()> {
        let name = path
            .file_name()
            .filter(|_| path.is_absolute() && self.0.is_absolute())
            .ok_or_else(|| io::Error::other("it has no place of its own"))?;
        let (files, info) = (self.0.join("files"), self.0.join("info"));
        for dir in [&files, &info] {
            DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        }
        for n in 1..=NAMES {
            let mut name = name.to_owned();
            if n > 1 {
                name.push(format!(".{n}"));
            }
            let mut about = name.clone();
            about.push(".trashinfo");
            let about = info.join(about);
            // First what is known of it: who creates that has the name.
            let written = match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&about)
            {
                Ok(file) => write(file, path),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            };
            let moved = written.and_then(|()| {
                let to = files.join(&name);
                Ok(rustix::fs::renameat_with(
                    CWD,
                    path,
                    CWD,
                    &to,
                    RenameFlags::NOREPLACE,
                )?)
            });
            let Err(e) = moved else { return Ok(()) };
            let _ = fs::remove_file(&about);
            // Something of that name is there that nothing is known of.
            if e.kind() != ErrorKind::AlreadyExists {
                return Err(e);
            }
        }
        Err(io::Error::other("the trash has too many of that name"))
    }
}

fn write(mut file: File, path: &Path) -> io::Result<()> {
    let now = jiff::Timestamp::now().to_zoned_datetime(TimeZone::system());
    let now = now.strftime("%Y-%m-%dT%H:%M:%S");
    let path = escaped(path);
    file.write_all(format!("[Trash Info]\nPath={path}\nDeletionDate={now}\n").as_bytes())?;
    file.sync_all()
}

/// The path as in a URL.
fn escaped(path: &Path) -> String {
    let mut out = String::new();
    for byte in path.as_os_str().as_bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(*byte));
            }
            other => out += &format!("%{other:02X}"),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::own_data::tests::home;

    #[test]
    fn it_is_whole_in_the_trash_with_where_it_was() {
        let home = home(&["a/Größe 100%/x", "b/Größe 100%/y", "c/Größe 100%"]);
        let trash = Trash::at(home.0.join("share/Trash"));
        for from in ["a", "b", "c"] {
            trash.take(&home.0.join(from).join("Größe 100%")).unwrap();
            assert!(!home.0.join(from).join("Größe 100%").exists());
        }
        let at = |path: &str| home.0.join("share/Trash").join(path);
        assert!(at("files/Größe 100%/x").exists());
        assert!(at("files/Größe 100%.2/y").exists());
        assert!(at("files/Größe 100%.3").is_file());
        let mode = fs::metadata(at("files")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        let info = fs::read_to_string(at("info/Größe 100%.2.trashinfo")).unwrap();
        let lines: Vec<&str> = info.lines().collect();
        assert_eq!(lines[0], "[Trash Info]");
        let was = format!("Path={}/b/Gr%C3%B6%C3%9Fe%20100%25", home.0.display());
        assert_eq!(lines[1], was);
        let date = lines[2].strip_prefix("DeletionDate=").unwrap();
        assert!(date.parse::<jiff::civil::DateTime>().is_ok(), "{date}");
        assert_eq!(date.len(), "2026-12-22T17:00:00".len());
    }

    #[test]
    fn what_cant_be_moved_stays_and_leaves_no_trace() {
        let home = home(&["app/x", "Trash/files/app/older"]);
        let trash = Trash::at(home.0.join("Trash"));
        // Something is there under its name that nothing is known of.
        trash.take(&home.0.join("app")).unwrap();
        assert!(home.0.join("Trash/files/app/older").exists());
        assert!(home.0.join("Trash/files/app.2/x").exists());
        assert!(!home.0.join("Trash/info/app.trashinfo").exists());
        assert!(trash.take(&home.0.join("gone")).is_err());
        let known = fs::read_dir(home.0.join("Trash/info")).unwrap().count();
        assert_eq!(known, 1);
        assert!(Trash::default().take(&home.0.join("Trash")).is_err());
        // From another disk nothing is moved, nor deleted.
        let other = Path::new("/dev/shm").join(format!("skyarch-trash-{}", std::process::id()));
        if fs::create_dir(&other).is_ok() {
            use std::os::unix::fs::MetadataExt;
            let disk = |path: &Path| fs::metadata(path).unwrap().dev();
            if disk(&other) != disk(&home.0) {
                assert!(trash.take(&other).is_err());
                assert!(other.exists());
                let known = fs::read_dir(home.0.join("Trash/info")).unwrap().count();
                assert_eq!(known, 1);
            }
            fs::remove_dir(&other).unwrap();
        }
    }
}
