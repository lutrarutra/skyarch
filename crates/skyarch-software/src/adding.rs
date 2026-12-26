//! The note that Flathub is being set up for the person, kept while an install does it.
//!
//! An install that fails takes Flathub away again. One that is killed can't, so its note stays, and
//! whoever finds it does that instead. The note is locked while its install runs, so that nobody
//! takes the source from under one.
//!
//! The person may add Flathub themselves at any moment, and then it is theirs. So the note says
//! whether it was added at all, and what Flatpak's file of sources looked like then: if that has
//! been written since, by whomever, Flathub stays.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::catalogue::Places;

/// The note's name, in skyarch's own installation.
const NOTE: &str = "skyarch-adding-flathub";

/// Flatpak's file of the person's sources, as it is at one moment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Sources {
    text: String,
    /// It may be written anew with the same in it.
    written: SystemTime,
}

/// The note, held.
#[derive(Debug)]
pub struct Adding {
    /// Its lock goes with it.
    file: File,
    path: PathBuf,
    /// Where the person's sources are kept.
    sources: PathBuf,
}

impl Adding {
    /// Writes the note, which says that nothing was added yet. An error when another install is at it.
    pub fn begin(places: &Places) -> io::Result<Adding> {
        let (path, sources) = note(places).ok_or(io::ErrorKind::NotFound)?;
        if let Some(own) = path.parent() {
            fs::create_dir_all(own)?;
        }
        let file = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)?;
        file.try_lock()?;
        file.set_len(0)?;
        Ok(Adding {
            file,
            path,
            sources,
        })
    }

    /// The note of an install that was killed, if there is one.
    pub fn left(places: &Places) -> Option<Adding> {
        let (path, sources) = note(places)?;
        let file = File::options().read(true).write(true).open(&path).ok()?;
        file.try_lock().ok()?;
        // Its install may have ended and taken it away just now.
        path.exists().then_some(Adding {
            file,
            path,
            sources,
        })
    }

    /// Notes that Flathub was added, and what the sources look like with it.
    pub fn added(&self) -> io::Result<()> {
        let now = serde_json::to_vec(&self.now()?)?;
        let mut file = &self.file;
        // Killed in between, it says nothing, and Flathub stays.
        file.set_len(0)?;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&now)
    }

    /// Whether Flathub is there because of this install and nobody else: it was added, and the
    /// sources are as they were then.
    pub fn is_ours(&self) -> bool {
        let mut noted = Vec::new();
        let mut file = &self.file;
        let read = file
            .seek(SeekFrom::Start(0))
            .and_then(|_| file.read_to_end(&mut noted));
        let noted = read
            .ok()
            .and_then(|_| serde_json::from_slice::<Sources>(&noted).ok());
        noted.is_some() && noted == self.now().ok()
    }

    fn now(&self) -> io::Result<Sources> {
        Ok(Sources {
            text: fs::read_to_string(&self.sources)?,
            written: fs::metadata(&self.sources)?.modified()?,
        })
    }

    /// Takes the note away: Flathub is to stay, or is gone again.
    pub fn done(&self) -> io::Result<()> {
        fs::remove_file(&self.path)
    }
}

/// A child process that is just being started has the file open too, and would keep the lock.
impl Drop for Adding {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// Where the note is, and the person's sources.
fn note(places: &Places) -> Option<(PathBuf, PathBuf)> {
    let sources = places.flatpak.first()?.join("repo/config");
    Some((places.own.as_ref()?.join(NOTE), sources))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn places(name: &str) -> (PathBuf, Places) {
        let dir = std::env::temp_dir().join(format!("skyarch-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("user/repo")).unwrap();
        fs::write(dir.join("user/repo/config"), "[core]\n").unwrap();
        let places = Places {
            own: Some(dir.join("own")),
            flatpak: vec![dir.join("user")],
            ..Places::default()
        };
        (dir, places)
    }

    #[test]
    fn a_note_is_left_only_by_an_install_that_was_killed() {
        let (dir, places) = places("adding");
        assert!(Adding::left(&places).is_none());
        let running = Adding::begin(&places).unwrap();
        // It runs: nobody else touches Flathub.
        assert!(Adding::left(&places).is_none());
        assert!(Adding::begin(&places).is_err());
        running.done().unwrap();
        assert!(Adding::left(&places).is_none());
        // Killed: the lock goes with the process, and the note stays.
        drop(Adding::begin(&places).unwrap());
        let left = Adding::left(&places).unwrap();
        left.done().unwrap();
        assert!(Adding::left(&places).is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_child_that_has_the_file_open_doesnt_keep_the_lock() {
        let (dir, places) = places("adding-child");
        let note = Adding::begin(&places).unwrap();
        // As a process has it between its start and its program's.
        let child = note.file.try_clone().unwrap();
        drop(note);
        assert!(Adding::left(&places).is_some());
        drop(child);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_flathub_that_somebody_else_added_isnt_ours() {
        let (dir, places) = places("adding-whose");
        let config = dir.join("user/repo/config");
        let with = "[core]\n[remote \"flathub\"]\nurl=x\n";
        // Killed before it added it, and the person did then.
        drop(Adding::begin(&places).unwrap());
        fs::write(&config, with).unwrap();
        assert!(!Adding::left(&places).unwrap().is_ours());
        // Killed after.
        let note = Adding::begin(&places).unwrap();
        assert!(!note.is_ours(), "what the one before noted is gone");
        note.added().unwrap();
        drop(note);
        assert!(Adding::left(&places).unwrap().is_ours());
        // Written anew, by somebody who wants it there, though with the same in it.
        let file = File::options().write(true).open(&config).unwrap();
        let later = SystemTime::now() + Duration::from_secs(5);
        file.set_modified(later).unwrap();
        assert!(!Adding::left(&places).unwrap().is_ours());
        // The install has changed it itself, and notes that.
        let note = Adding::left(&places).unwrap();
        note.added().unwrap();
        assert!(note.is_ours());
        fs::write(&config, "[core]\n").unwrap();
        assert!(!note.is_ours());
        fs::remove_dir_all(&dir).unwrap();
    }
}
