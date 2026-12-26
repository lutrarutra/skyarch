//! The repositories' lists of packages: pacman's, and a copy of the service's own to plan with.
//!
//! pacman's lists may only be renewed together with a full upgrade: with newer ones than the system
//! was upgraded from, installing a single package pulls in half an upgrade. So a plan is made in a
//! folder of the service's own, as Arch's `checkupdates` does it, and pacman's lists become those
//! once that plan is carried out.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::config::Config;

/// The service's own folder with a copy of the lists.
#[derive(Debug, Clone)]
pub struct Lists {
    own: PathBuf,
    pacmans: PathBuf,
    repos: Vec<String>,
}

impl Lists {
    /// Those of the configuration's repositories, copied to `own`.
    pub fn new(config: &Config, own: &Path) -> Lists {
        Lists {
            own: own.to_owned(),
            pacmans: config.db_path.clone(),
            repos: config.repos.iter().map(|r| r.name.clone()).collect(),
        }
    }

    /// The folder to plan in, in the place of pacman's own.
    pub fn own(&self) -> &Path {
        &self.own
    }

    /// Makes the folder ready: with pacman's lists where those are newer, what is installed as it
    /// is, and nothing else.
    pub fn prepare(&self) -> Result<(), String> {
        self.try_prepare()
            .map_err(|e| format!("the lists of packages can't be prepared: {e}"))
    }

    fn try_prepare(&self) -> io::Result<()> {
        let sync = self.own.join("sync");
        // Readable for the user who fetches, and it is no secret.
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o755)
            .create(&sync)?;
        // Only this service locks its folder, and does one job at a time.
        gone(&self.own.join("db.lck"))?;
        let installed = self.pacmans.join("local");
        let link = self.own.join("local");
        if fs::read_link(&link).ok().as_ref() != Some(&installed) {
            gone(&link)?;
            symlink(&installed, &link)?;
        }
        // What a job left that was stopped, and the lists of repositories that aren't set up now.
        for entry in fs::read_dir(&sync)? {
            let entry = entry?;
            let name = entry.file_name();
            let known = |repo: &String| *list(repo) == *name || *signature(repo) == *name;
            if !self.repos.iter().any(known) {
                match entry.file_type()?.is_dir() {
                    true => fs::remove_dir_all(entry.path())?,
                    false => fs::remove_file(entry.path())?,
                }
            }
        }
        self.renew(&self.pacmans.join("sync"), &sync)
    }

    /// Gives pacman the lists that were planned with. The caller holds pacman's lock.
    pub fn publish(&self) -> Result<(), String> {
        self.renew(&self.own.join("sync"), &self.pacmans.join("sync"))
            .map_err(|e| format!("pacman's lists can't be renewed: {e}"))
    }

    /// Copies each list that is newer in `from`, with its signature.
    fn renew(&self, from: &Path, to: &Path) -> io::Result<()> {
        for repo in &self.repos {
            let newer = match (time(&from.join(list(repo)))?, time(&to.join(list(repo)))?) {
                (Some(from), Some(to)) => from > to,
                (Some(_), None) => true,
                (None, _) => false,
            };
            if !newer {
                continue;
            }
            if !to.is_dir() {
                fs::DirBuilder::new().mode(0o755).create(to)?;
            }
            // One that was signed before and isn't now would be checked against the old signature.
            gone(&to.join(signature(repo)))?;
            copy(from, to, &list(repo))?;
            if from.join(signature(repo)).exists() {
                copy(from, to, &signature(repo))?;
            }
        }
        Ok(())
    }
}

fn list(repo: &str) -> String {
    format!("{repo}.db")
}

fn signature(repo: &str) -> String {
    format!("{repo}.db.sig")
}

/// When a file was changed; for a list, by its server's clock.
fn time(file: &Path) -> io::Result<Option<SystemTime>> {
    match fs::metadata(file) {
        Ok(meta) => meta.modified().map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Copies a file with its time, which is what the server is asked for changes since. It is there
/// whole or not at all.
fn copy(from: &Path, to: &Path, name: &str) -> io::Result<()> {
    let part = to.join(format!(".{name}.skyarch"));
    let copied = (|| {
        let mut source = File::open(from.join(name))?;
        gone(&part)?;
        let mut target = File::create_new(&part)?;
        io::copy(&mut source, &mut target)?;
        target.set_permissions(fs::Permissions::from_mode(0o644))?;
        target.set_modified(source.metadata()?.modified()?)?;
        target.sync_all()?;
        fs::rename(&part, to.join(name))
    })();
    if copied.is_err() {
        let _ = fs::remove_file(&part);
    }
    copied
}

fn gone(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::testing::{Folder, plain_config};

    fn at(file: &Path, seconds: u64) {
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
        File::options()
            .write(true)
            .open(file)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }

    fn lists(folder: &Folder) -> Lists {
        fs::create_dir_all(folder.path().join("pacman/local")).unwrap();
        let mut config = plain_config();
        config.db_path = folder.path().join("pacman");
        Lists::new(&config, &folder.path().join("own"))
    }

    fn content(folder: &Folder, name: &str) -> String {
        fs::read_to_string(folder.path().join(name)).unwrap_or_default()
    }

    #[test]
    fn the_own_folder_has_pacman_s_lists_and_what_is_installed() {
        let folder = Folder::new();
        at(&folder.write("pacman/sync/extra.db", "old"), 100);
        folder.write("pacman/sync/gone.db", "not set up");
        folder.write("pacman/local/vlc-3/desc", "installed");
        folder.write("own/db.lck", "");
        folder.write("own/sync/download-x/extra.db.part", "half");
        folder.write("own/sync/former.db", "");
        let lists = lists(&folder);
        lists.prepare().unwrap();
        lists.prepare().unwrap();
        assert_eq!(content(&folder, "own/sync/extra.db"), "old");
        assert_eq!(content(&folder, "own/local/vlc-3/desc"), "installed");
        let mut there: Vec<_> = fs::read_dir(folder.path().join("own/sync"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        there.sort();
        assert_eq!(there, ["extra.db"]);
        assert!(!folder.path().join("own/db.lck").exists());
        // pacman's own are as they were.
        assert_eq!(content(&folder, "pacman/sync/gone.db"), "not set up");
    }

    #[test]
    fn a_newer_list_goes_either_way_with_its_time_and_signature() {
        let folder = Folder::new();
        at(&folder.write("pacman/sync/extra.db", "old"), 100);
        folder.write("pacman/sync/extra.db.sig", "of the old one");
        let lists = lists(&folder);
        lists.prepare().unwrap();
        assert_eq!(content(&folder, "own/sync/extra.db.sig"), "of the old one");
        // The service fetches a newer one, which isn't signed.
        at(&folder.write("own/sync/extra.db", "new"), 200);
        fs::remove_file(folder.path().join("own/sync/extra.db.sig")).unwrap();
        lists.publish().unwrap();
        assert_eq!(content(&folder, "pacman/sync/extra.db"), "new");
        assert!(!folder.path().join("pacman/sync/extra.db.sig").exists());
        let time = time(&folder.path().join("pacman/sync/extra.db")).unwrap();
        assert_eq!(
            time,
            Some(SystemTime::UNIX_EPOCH + Duration::from_secs(200))
        );
        // Meanwhile pacman fetched a newer one still: that one stays, and is planned with next.
        at(&folder.write("pacman/sync/extra.db", "newest"), 300);
        lists.publish().unwrap();
        assert_eq!(content(&folder, "pacman/sync/extra.db"), "newest");
        lists.prepare().unwrap();
        assert_eq!(content(&folder, "own/sync/extra.db"), "newest");
    }

    #[test]
    fn what_can_t_be_copied_is_said_and_leaves_nothing_half() {
        let folder = Folder::new();
        at(&folder.write("own/sync/extra.db", "new"), 200);
        folder.write("pacman/sync/extra.db/in-the-way", "");
        at(&folder.write("pacman/sync/other", ""), 1);
        let sync = File::open(folder.path().join("pacman/sync/extra.db")).unwrap();
        sync.set_modified(SystemTime::UNIX_EPOCH).unwrap();
        let why = lists(&folder).publish().unwrap_err();
        assert!(why.contains("can't be renewed"), "{why}");
        assert!(!folder.path().join("pacman/sync/.extra.db.skyarch").exists());
    }
}
