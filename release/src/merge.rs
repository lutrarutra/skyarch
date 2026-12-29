//! Lists of packages taken apart and put together: Arch has one for each of its repositories, and the copy has one for
//! all of them and skyarch's own. One file is replaced at one moment, and several never are.
//!
//! A list is an archive with a folder for each package, `bash-5.3-1/desc`. Arch Linux ARM has `depends` beside it, and
//! the list of which files they have (`.files`) also has `files`. What is in them stays as it is.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use crate::list::{Package, arch_s};
use crate::{Result, at, make_folder, printed, read, tool, write};

/// What a package's folder may have in it, in the order it is packed.
const PARTS: [&str; 3] = ["desc", "depends", "files"];

/// A package, as a list has it.
#[derive(Debug, Clone)]
pub struct Entry {
    pub package: Package,
    /// How large its file is.
    pub size: u64,
    /// When it was built, in seconds.
    pub built: u64,
    /// Its signature in base64, where the list has it.
    pub signature: Option<String>,
    /// Its folder.
    folder: PathBuf,
}

/// A list, taken apart into folders.
#[derive(Debug, Default)]
pub struct Lists {
    pub entries: BTreeMap<String, Entry>,
}

impl Lists {
    /// Takes the list `db` for `arch` apart into the new folder `to`, with what `files` says of the same packages. The two may
    /// be of a different age: what only `files` has is left out.
    pub fn unpack(db: &Path, files: &Path, to: &Path, arch: &str) -> Result<Self> {
        let (here, beside) = (to.join("db"), to.join("files"));
        unpack(db, &here, &[])?;
        // All but the lists of files is there twice.
        unpack(files, &beside, &["--include=*/files"])?;
        let mut lists = Self::default();
        for folder in fs::read_dir(&here).map_err(|e| at(&here, e))? {
            let folder = folder.map_err(|e| at(&here, e))?;
            let name = folder.file_name().to_string_lossy().into_owned();
            let wrong = |why: &str| format!("{}: {name:?} {why}", db.display());
            let folder = folder.path();
            // A link could name a file of this computer.
            if !is_folder(&folder) || !is_file(&folder.join("desc")) {
                return Err(wrong("isn't a package's folder"));
            }
            let desc = read(&folder.join("desc"))?;
            let desc = std::str::from_utf8(&desc).map_err(|_| wrong("isn't text"))?;
            let entry = entry(desc, arch, folder.clone()).ok_or_else(|| wrong("is broken"))?;
            if name != format!("{}-{}", entry.package.name, entry.package.version) {
                return Err(wrong("says that it is another package"));
            }
            let of_it = beside.join(&name).join("files");
            if is_folder(&beside.join(&name)) && is_file(&of_it) {
                let to = folder.join("files");
                fs::rename(&of_it, &to).map_err(|e| at(&to, e))?;
            }
            if let Some(two) = lists.entries.insert(entry.package.name.clone(), entry) {
                return Err(wrong(&format!("is there as {} too", two.package.version)));
            }
        }
        fs::remove_dir_all(&beside).map_err(|e| at(&beside, e))?;
        Ok(lists)
    }

    /// Takes in what `other` has and this doesn't: whoever comes first wins, as with the repositories in pacman.conf.
    pub fn add(&mut self, other: Self) {
        for (name, entry) in other.entries {
            self.entries.entry(name).or_insert(entry);
        }
    }

    /// Splits off the packages with these names.
    pub fn split_off(&mut self, names: &[&str]) -> Self {
        let all = std::mem::take(&mut self.entries);
        let (those, others) = all
            .into_iter()
            .partition(|(name, _)| names.contains(&name.as_str()));
        self.entries = others;
        Self { entries: those }
    }

    /// When the newest of the packages was built.
    pub fn newest(&self) -> u64 {
        let built = self.entries.values().map(|entry| entry.built);
        built.max().unwrap_or(0)
    }

    /// Puts the list together: `db`, and `files`, which also says which files the packages have.
    pub fn pack(&self, db: &Path, files: &Path) -> Result {
        let work = db.with_extension("folders");
        make_folder(&work)?;
        for entry in self.entries.values() {
            let name = entry.folder.file_name().unwrap_or_default();
            let to = work.join(name);
            fs::rename(&entry.folder, &to).map_err(|e| at(&to, e))?;
        }
        // How hard zstd tries: every computer fetches the first, and hardly any the other.
        let packed = self
            .pack_parts(&work, db, &PARTS[..2], 19)
            .and_then(|()| self.pack_parts(&work, files, &PARTS, 9));
        for entry in self.entries.values() {
            let from = work.join(entry.folder.file_name().unwrap_or_default());
            fs::rename(&from, &entry.folder).map_err(|e| at(&from, e))?;
        }
        packed
    }

    fn pack_parts(&self, work: &Path, to: &Path, parts: &[&str], level: u8) -> Result {
        let mut names = String::new();
        for entry in self.entries.values() {
            let name = entry.folder.file_name().unwrap_or_default();
            let name = name.to_string_lossy();
            let _ = writeln!(names, "{name}/");
            for part in parts.iter().filter(|part| entry.folder_in(work, part)) {
                let _ = writeln!(names, "{name}/{part}");
            }
        }
        let list = to.with_extension("names");
        write(&list, names.as_bytes())?;
        printed(
            tool("bsdtar")
                .args(["--create", "--zstd", "--no-recursion"])
                .args(["--uid", "0", "--gid", "0", "--uname", "", "--gname", ""])
                .args(["--options", &format!("zstd:compression-level={level}")])
                .arg("--file")
                .arg(to)
                .arg("--directory")
                .arg(work)
                .arg("--files-from")
                .arg(&list),
        )?;
        fs::remove_file(&list).map_err(|e| at(&list, e))
    }
}

impl Entry {
    /// Whether it has this part, when its folder is in `work`.
    fn folder_in(&self, work: &Path, part: &str) -> bool {
        let folder = work.join(self.folder.file_name().unwrap_or_default());
        is_file(&folder.join(part))
    }
}

fn unpack(list: &Path, to: &Path, only: &[&str]) -> Result {
    make_folder(to)?;
    let mut tar = tool("bsdtar");
    tar.args(["--extract", "--no-same-owner", "--no-same-permissions"])
        .args(only)
        .arg("--directory")
        .arg(to)
        .arg("--file")
        .arg(list);
    printed(&mut tar).map(|_| ())
}

fn is_file(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_file())
}

fn is_folder(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
}

/// What `desc` says: `%KEY%`, its values each on a line, and an empty line. None if it isn't a package for `arch` whose
/// file is named after it.
fn entry(desc: &str, arch: &str, folder: PathBuf) -> Option<Entry> {
    let value = |key: &str| {
        let mut lines = desc.lines();
        lines.find(|line| line.strip_prefix('%').and_then(|l| l.strip_suffix('%')) == Some(key))?;
        lines.next().filter(|value| !value.is_empty())
    };
    let (name, version) = (value("NAME")?, value("VERSION")?);
    let (file, sha256) = (value("FILENAME")?, value("SHA256SUM")?);
    // asahi-alarm's packages are files of a GitHub release, which can't have the colon of an epoch in their names.
    let named = format!("{name}-{version}-");
    let rest = file
        .strip_prefix(&named)
        .or_else(|| file.strip_prefix(&named.replace(':', ".")))?;
    let (is_for, end) = rest.split_once('.')?;
    let fine = arch_s(file)
        && (is_for == "any" || is_for == arch)
        && ["pkg.tar.zst", "pkg.tar.xz", "pkg.tar.gz"].contains(&end)
        && sha256.len() == 64
        && sha256.bytes().all(|b| b.is_ascii_hexdigit());
    fine.then_some(Entry {
        package: Package {
            name: name.into(),
            version: version.into(),
            file: file.into(),
            sha256: sha256.into(),
        },
        size: value("CSIZE")?.parse().ok()?,
        built: value("BUILDDATE")?.parse().ok()?,
        signature: value("PGPSIG").map(str::to_owned),
        folder,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc(file: &str, name: &str, version: &str) -> String {
        format!(
            "%FILENAME%\n{file}\n\n%NAME%\n{name}\n\n%VERSION%\n{version}\n\n%CSIZE%\n12\n\n%SHA256SUM%\n{}\n\n\
             %PGPSIG%\niQE=\n\n%BUILDDATE%\n1789501639\n\n%DEPENDS%\nglibc\n\n",
            "a".repeat(64)
        )
    }

    #[test]
    fn a_package_is_named_after_what_it_says() {
        let entry = |file: &str, version: &str| {
            entry(&desc(file, "gtk+", version), "x86_64", PathBuf::new())
        };
        let good = entry("gtk+-1:2.0+r3-1-x86_64.pkg.tar.zst", "1:2.0+r3-1").unwrap();
        assert_eq!(good.package.file, "gtk+-1:2.0+r3-1-x86_64.pkg.tar.zst");
        assert_eq!((good.size, good.built), (12, 1_789_501_639));
        assert_eq!(good.signature.as_deref(), Some("iQE="));
        assert!(entry("gtk+-1-1-any.pkg.tar.xz", "1-1").is_some());
        // As GitHub names it.
        assert!(entry("gtk+-1.2.0-1-x86_64.pkg.tar.zst", "1:2.0-1").is_some());
        for (file, version) in [
            ("gtk+-1-1-aarch64.pkg.tar.zst", "1-1"),
            ("gtk+-1-1-x86_64.pkg.tar.zst.sig", "1-1"),
            ("gtk+-1-1-x86_64.db", "1-1"),
            ("glibc-1-1-x86_64.pkg.tar.zst", "1-1"),
            ("gtk+-../1-1-x86_64.pkg.tar.zst", "../1-1"),
        ] {
            assert!(entry(file, version).is_none(), "{file}");
        }
    }

    #[test]
    fn who_comes_first_wins_and_ours_are_split_off() {
        let lists = |all: &[(&str, &str, u64)]| Lists {
            entries: all
                .iter()
                .map(|(name, version, built)| {
                    let file = format!("{name}-{version}-any.pkg.tar.zst");
                    let mut entry =
                        entry(&desc(&file, name, version), "x86_64", PathBuf::new()).unwrap();
                    entry.built = *built;
                    ((*name).to_owned(), entry)
                })
                .collect(),
        };
        let mut all = lists(&[("grub", "2-3", 5)]);
        all.add(lists(&[("bash", "1-1", 9), ("grub", "2-1", 7)]));
        assert_eq!(all.entries["grub"].package.version, "2-3");
        assert_eq!(all.newest(), 9);
        let ours = all.split_off(&["bash", "skyarch-git"]);
        assert_eq!(ours.entries.keys().collect::<Vec<_>>(), ["bash"]);
        assert_eq!(all.entries.keys().collect::<Vec<_>>(), ["grub"]);
    }
}
