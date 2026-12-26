//! What is remembered from one start to the next: whether the login screen came up.
//!
//! A mark is written to the disk before it is tried, and taken away when a login worked or it ended in order. One
//! that is found at the next start tells of a computer that stopped, or of a black screen that somebody
//! switched off. Then, as after a failure, this start of the computer has the text login. After two in a row
//! it stays with that until one of the programs changes, so an update is tried again.

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// After how many failures in a row it isn't tried again.
const MOST: u32 = 2;
const FILE: &str = "tries";
/// The same for a computer started without NVIDIA's driver (docs/nvidia.md): a login screen that stayed black with it says
/// nothing about the one without, which is how the person gets their desktop back.
const WITHOUT_NVIDIA: &str = "tries-without-nvidia";

/// This start of the computer, and which programs there are.
#[derive(Debug, Clone)]
pub struct Now {
    pub boot: String,
    pub version: String,
}

#[derive(Debug)]
pub struct Kept {
    file: PathBuf,
    now: Now,
    failures: u32,
    /// The start in which it was begun and hasn't ended.
    trying: Option<String>,
    /// The start that has the text login.
    text: Option<String>,
}

impl Kept {
    /// `kernel` is the kernel's command line. Fails where nothing can be written.
    pub fn open(folder: &Path, kernel: &str, now: Now) -> io::Result<Kept> {
        let without = kernel
            .split_ascii_whitespace()
            .any(|word| word == "module_blacklist=nvidia");
        let file = folder.join(if without { WITHOUT_NVIDIA } else { FILE });
        let written = fs::read_to_string(&file).unwrap_or_default();
        let value = |name: &str| {
            let mut lines = written.lines().filter_map(|line| line.split_once(' '));
            lines
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_owned())
        };
        // What failed with other programs says nothing about these, but this start of the computer had its try.
        let same = value("version").as_deref() == Some(&now.version);
        let failures = value("failures").and_then(|n| n.parse().ok()).unwrap_or(0);
        let kept = Kept {
            file,
            failures: if same { failures } else { 0 },
            trying: value("trying"),
            text: value("text"),
            now,
        };
        kept.write()?;
        Ok(kept)
    }

    /// Says why it may not start.
    pub fn may_start(&mut self) -> Result<(), String> {
        if self.trying.is_some() {
            let next = self.failed().unwrap_or_else(|e| e.to_string());
            return Err(format!("The computer stopped at it the last time. {next}"));
        }
        if self.failures >= MOST {
            return Err(format!("It failed {MOST} times. {}", self.next()));
        }
        if self.text.as_ref() == Some(&self.now.boot) {
            return Err(format!("It failed before. {}", self.next()));
        }
        Ok(())
    }

    /// It is about to be tried.
    pub fn begin(&mut self) -> io::Result<()> {
        self.trying = Some(self.now.boot.clone());
        self.write()
    }

    /// Somebody logged in with it.
    pub fn worked(&mut self) -> io::Result<()> {
        (self.failures, self.text) = (0, None);
        self.undone()
    }

    /// It ended without having failed.
    pub fn undone(&mut self) -> io::Result<()> {
        self.trying = None;
        self.write()
    }

    /// It failed. Returns when it is tried again, in words.
    pub fn failed(&mut self) -> io::Result<String> {
        self.failures += 1;
        self.trying = None;
        self.text = Some(self.now.boot.clone());
        self.write()?;
        Ok(self.next())
    }

    fn next(&self) -> String {
        if self.failures >= MOST {
            format!(
                "It is tried again after an update, or with: sudo rm {}",
                self.file.display()
            )
        } else {
            "It is tried again when the computer starts next.".to_owned()
        }
    }

    /// On the disk when this returns: the computer may stop right after.
    fn write(&self) -> io::Result<()> {
        let mut text = format!("version {}\nfailures {}\n", self.now.version, self.failures);
        for (name, value) in [("trying", &self.trying), ("text", &self.text)] {
            if let Some(value) = value {
                text.push_str(&format!("{name} {value}\n"));
            }
        }
        let new = self.file.with_extension("new");
        let mut file = File::create(&new)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&new, &self.file)?;
        File::open(self.file.parent().unwrap_or(Path::new("/")))?.sync_all()
    }
}

/// Changes with each of these files.
pub fn version(files: &[&Path]) -> String {
    let of = |path: &&Path| match fs::metadata(path) {
        Ok(is) => format!("{}-{}.{}", is.len(), is.mtime(), is.mtime_nsec()),
        Err(_) => "none".to_owned(),
    };
    files.iter().map(of).collect::<Vec<_>>().join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let path =
                std::env::temp_dir().join(format!("skyarch-kept-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Folder(path)
        }

        fn at(&self, boot: &str, version: &str) -> Kept {
            let now = Now {
                boot: boot.into(),
                version: version.into(),
            };
            Kept::open(&self.0, "quiet splash", now).unwrap()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_login_that_worked_leaves_nothing() {
        let folder = Folder::new("worked");
        let mut kept = folder.at("a", "1");
        kept.may_start().unwrap();
        kept.begin().unwrap();
        kept.worked().unwrap();
        // Logged out, and the next day.
        folder.at("a", "1").may_start().unwrap();
        folder.at("b", "1").may_start().unwrap();
    }

    #[test]
    fn after_a_failure_this_start_has_text_and_the_next_tries_again() {
        let folder = Folder::new("failed");
        let mut kept = folder.at("a", "1");
        kept.begin().unwrap();
        assert!(kept.failed().unwrap().contains("starts next"));
        assert!(folder.at("a", "1").may_start().is_err());
        folder.at("b", "1").may_start().unwrap();
    }

    #[test]
    fn after_two_in_a_row_only_an_update_tries_again() {
        let folder = Folder::new("two");
        for boot in ["a", "b"] {
            let mut kept = folder.at(boot, "1");
            kept.may_start().unwrap();
            kept.begin().unwrap();
            kept.failed().unwrap();
        }
        for boot in ["b", "c", "d"] {
            let why = folder.at(boot, "1").may_start().unwrap_err();
            assert!(why.contains("sudo rm"), "{why}");
        }
        folder.at("e", "2").may_start().unwrap();
    }

    #[test]
    fn a_login_in_between_makes_it_one_in_a_row() {
        let folder = Folder::new("between");
        let mut kept = folder.at("a", "1");
        kept.failed().unwrap();
        let mut kept = folder.at("b", "1");
        kept.begin().unwrap();
        kept.worked().unwrap();
        folder.at("c", "1").failed().unwrap();
        folder.at("d", "1").may_start().unwrap();
    }

    #[test]
    fn a_computer_that_stopped_at_it_has_text_at_the_next_start() {
        let folder = Folder::new("stopped");
        folder.at("a", "1").begin().unwrap();
        assert!(
            folder
                .at("b", "1")
                .may_start()
                .unwrap_err()
                .contains("stopped")
        );
        assert!(folder.at("b", "1").may_start().is_err());
        // Tried once more; stopped once more.
        let mut kept = folder.at("c", "1");
        kept.may_start().unwrap();
        kept.begin().unwrap();
        assert!(
            folder
                .at("d", "1")
                .may_start()
                .unwrap_err()
                .contains("sudo rm")
        );
        assert!(folder.at("e", "1").may_start().is_err());
    }

    #[test]
    fn also_when_an_update_came_in_between() {
        let folder = Folder::new("update");
        folder.at("a", "1").begin().unwrap();
        assert!(folder.at("b", "2").may_start().is_err());
        folder.at("c", "2").may_start().unwrap();
    }

    #[test]
    fn a_black_screen_with_nvidias_driver_doesnt_count_without_it() {
        let folder = Folder::new("nvidia");
        folder.at("a", "1").begin().unwrap();
        let without = |boot: &str| {
            let now = Now {
                boot: boot.into(),
                version: "1".into(),
            };
            Kept::open(&folder.0, "root=x module_blacklist=nvidia\n", now).unwrap()
        };
        let mut kept = without("b");
        kept.may_start().unwrap();
        kept.begin().unwrap();
        kept.worked().unwrap();
        without("c").may_start().unwrap();
        assert!(folder.at("d", "1").may_start().is_err(), "with it, it does");
    }

    #[test]
    fn a_broken_file_counts_for_nothing() {
        let folder = Folder::new("broken");
        fs::write(folder.0.join(FILE), b"\xff\xfe failures\nfailures many\n\n").unwrap();
        folder.at("a", "1").may_start().unwrap();
    }

    #[test]
    fn without_a_place_to_write_it_says_so() {
        let now = Now {
            boot: "a".into(),
            version: "1".into(),
        };
        assert!(Kept::open(Path::new("/nonexistent"), "", now).is_err());
    }

    #[test]
    fn the_version_changes_with_a_file() {
        let folder = Folder::new("version");
        let file = folder.0.join("program");
        let before = version(&[&file]);
        fs::write(&file, "one").unwrap();
        let one = version(&[&file]);
        assert_ne!(before, one);
        fs::write(&file, "three").unwrap();
        assert_ne!(one, version(&[&file]));
    }
}
