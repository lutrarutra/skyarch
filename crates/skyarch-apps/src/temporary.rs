//! Temporary projects of the person's developer agents: each a new folder of its own in `/var/tmp/projects-<user>`, which is
//! on the disk (`/tmp` is memory) and outlives a restart. Nothing of skyarch's deletes one: systemd-tmpfiles does, once a day,
//! file by file, what nobody used for as long as its configuration says ([`kept_for`]). It leaves out a folder that somebody
//! holds a lock on, which `skyarch agent begin` does for as long as the agent runs.

use std::collections::BTreeMap;
use std::fs::{self, DirBuilder, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

const ON_DISK: &str = "/var/tmp";
/// Where systemd-tmpfiles is configured: a file takes the place of one of the same name in a later folder.
const CONFIGURED: [&str; 4] = [
    "/etc/tmpfiles.d",
    "/run/tmpfiles.d",
    "/usr/local/lib/tmpfiles.d",
    "/usr/lib/tmpfiles.d",
];

fn me() -> io::Result<u32> {
    Ok(fs::metadata("/proc/self")?.uid())
}

/// The folder with this person's temporary projects. It need not be there.
pub fn folder() -> io::Result<PathBuf> {
    Ok(Path::new(ON_DISK).join(format!("projects-{}", me()?)))
}

/// Makes a new project in [`folder`], called `name`, or `name-2` and so on where there is one.
pub fn make(name: &str) -> io::Result<PathBuf> {
    make_in(&folder()?, name, me()?)
}

fn make_in(folder: &Path, name: &str, me: u32) -> io::Result<PathBuf> {
    let new = |folder: &Path| DirBuilder::new().mode(0o700).create(folder);
    let there = |e: &io::Error| e.kind() == io::ErrorKind::AlreadyExists;
    match new(folder) {
        Err(e) if !there(&e) => return Err(e),
        _ => {}
    }
    // Everybody may make things beside it, so it may be somebody else's, or lead elsewhere.
    let about = fs::symlink_metadata(folder)?;
    if !about.is_dir() || about.uid() != me {
        let why = format!("{} is there already and isn't yours", folder.display());
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
    }
    if about.mode() & 0o077 != 0 {
        fs::set_permissions(folder, Permissions::from_mode(0o700))?;
    }
    for number in 1..1000 {
        let project = folder.join(match number {
            1 => name.to_owned(),
            number => format!("{name}-{number}"),
        });
        match new(&project) {
            Err(e) if there(&e) => {}
            made => return made.map(|()| project),
        }
    }
    Err(io::Error::other("there are too many of today's"))
}

/// How long a file there is kept that nobody uses, in words: `30 days`. None: it isn't known, or for ever.
pub fn kept_for() -> Option<String> {
    let mut files: BTreeMap<_, PathBuf> = BTreeMap::new();
    for folder in CONFIGURED {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            if entry.path().extension().is_some_and(|end| end == "conf") {
                files.entry(entry.file_name()).or_insert(entry.path());
            }
        }
    }
    // The first that says something of the folder counts.
    let texts = files.values().filter_map(|f| fs::read_to_string(f).ok());
    texts.into_iter().find_map(|text| age(&text))?
}

/// The age in the line for `/var/tmp`, in words, if `text` has that line.
fn age(text: &str) -> Option<Option<String>> {
    text.lines().find_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let makes = fields.first()?.starts_with(['d', 'D', 'v', 'q', 'Q']);
        if !makes || fields.get(1)?.trim_end_matches('/') != ON_DISK {
            return None;
        }
        Some(fields.get(5).and_then(|age| in_words(age)))
    })
}

/// `30d` as people say it. None for what is put in a way that few use.
fn in_words(age: &str) -> Option<String> {
    let end = age.find(|c: char| !c.is_ascii_digit())?;
    let (count, unit) = age.split_at(end);
    let count: u32 = count.parse().ok()?;
    let unit = match unit {
        "h" => "hour",
        "d" => "day",
        "w" => "week",
        _ => return None,
    };
    match count {
        0 => None,
        1 => Some(format!("1 {unit}")),
        _ => Some(format!("{count} {unit}s")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_is_a_new_folder_in_one_that_is_the_persons() {
        let root = std::env::temp_dir().join(format!("skyarch-temporary-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let (within, me) = (root.join("projects"), me().unwrap());
        let mode = |folder: &Path| fs::metadata(folder).unwrap().mode() & 0o777;
        let one = make_in(&within, "dec-25", me).unwrap();
        assert_eq!(one, within.join("dec-25"));
        assert_eq!((mode(&within), mode(&one)), (0o700, 0o700));
        fs::set_permissions(&within, Permissions::from_mode(0o755)).unwrap();
        let two = make_in(&within, "dec-25", me).unwrap();
        assert_eq!((two, mode(&within)), (within.join("dec-25-2"), 0o700));
        // Somebody else made it, or had it lead to a folder of the person's.
        assert!(make_in(&within, "x", me + 1).is_err());
        let link = root.join("link");
        std::os::unix::fs::symlink(&within, &link).unwrap();
        assert!(make_in(&link, "x", me).is_err());
        assert_eq!(fs::read_dir(&within).unwrap().count(), 2);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn how_long_they_are_kept_is_read() {
        let usual = "# x\nq /tmp 1777 root root 10d\nq /var/tmp 1777 root root 30d\n";
        assert_eq!(age(usual), Some(Some("30 days".into())));
        assert_eq!(age("x /var/tmp/a\nd /var/tmp 1777 root root -"), Some(None));
        assert_eq!(age("q /tmp 1777 root root 10d"), None);
        assert_eq!(in_words("1w").as_deref(), Some("1 week"));
        assert_eq!(in_words("1d12h"), None);
    }
}
