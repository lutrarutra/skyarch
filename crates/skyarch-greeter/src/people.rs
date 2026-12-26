//! Who can log in, who did last, and how each has their desktop.
//!
//! The login screen's account can't read anybody's settings, and shouldn't. So each person's shell leaves two words about
//! the look in a folder where everybody may put a file of their own ([`LOOKS`]), and it is believed only if it is
//! that person's.

use std::fs::{self, OpenOptions};
use std::io::Read as _;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::process::Command;

use rustix::fs::OFlags;

pub const LOOKS: &str = "/var/lib/skyarch-login/looks";
/// tuigreet's own file, so that both logins remember the same person.
pub const LAST: &str = "/var/cache/tuigreet/lastuser";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub name: String,
    /// What they are called: their full name, or that one.
    pub called: String,
    pub id: u32,
}

/// Dark or light, and how large the text is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub dark: bool,
    pub text: f64,
}

impl Default for Look {
    /// As skyarch comes.
    fn default() -> Look {
        Look {
            dark: true,
            text: 1.0,
        }
    }
}

/// The people of this computer. Only so many are shown, so the last one is brought among them.
pub fn all(passwd: Option<&Path>, last: Option<&str>, shown: usize) -> Vec<Person> {
    let list = match passwd {
        Some(file) => fs::read_to_string(file).unwrap_or_default(),
        // Also those who aren't in the file, such as systemd-homed's.
        None => Command::new("getent")
            .arg("passwd")
            .output()
            .ok()
            .map(|said| String::from_utf8_lossy(&said.stdout).into_owned())
            .filter(|list| !list.is_empty())
            .or_else(|| fs::read_to_string("/etc/passwd").ok())
            .unwrap_or_default(),
    };
    let defs = fs::read_to_string("/etc/login.defs").unwrap_or_default();
    let mut people = read(&list, limits(&defs));
    if let Some(at) = people
        .iter()
        .position(|person| Some(person.name.as_str()) == last)
        && at >= shown
    {
        people[..=at].rotate_right(1);
    }
    people
}

/// The numbers that people's accounts have.
fn limits(defs: &str) -> (u32, u32) {
    let value = |name: &str, usual| {
        let mut lines = defs.lines().map(str::split_ascii_whitespace);
        let found =
            lines.find_map(|mut words| (words.next() == Some(name)).then(|| words.next())?);
        found.and_then(|value| value.parse().ok()).unwrap_or(usual)
    };
    (value("UID_MIN", 1000), value("UID_MAX", 60000))
}

fn read(passwd: &str, (least, most): (u32, u32)) -> Vec<Person> {
    let mut people: Vec<Person> = Vec::new();
    for line in passwd.lines() {
        let fields: Vec<&str> = line.split(':').collect();
        let [name, _, id, _, about, _, shell] = fields[..] else {
            continue;
        };
        let Ok(id) = id.parse() else { continue };
        let no_login = ["nologin", "false"].contains(&shell.rsplit('/').next().unwrap_or(shell));
        if !(least..=most).contains(&id) || no_login || people.iter().any(|p| p.name == name) {
            continue;
        }
        let full = about.split(',').next().unwrap_or_default().trim();
        people.push(Person {
            name: name.to_owned(),
            called: if full.is_empty() { name } else { full }.to_owned(),
            id,
        });
    }
    people
}

/// Who logged in last.
pub fn last(file: &Path) -> Option<String> {
    let name = fs::read_to_string(file).ok()?;
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

pub fn remember(file: &Path, name: &str) {
    if let Err(e) = fs::write(file, name) {
        eprintln!("skyarch-greeter: {}: {e}", file.display());
    }
}

/// How a person has their desktop, or as skyarch comes.
pub fn look(folder: &Path, id: u32) -> Look {
    read_look(folder, id).unwrap_or_default()
}

fn read_look(folder: &Path, id: u32) -> Option<Look> {
    // Anybody may have put something there: a link, a pipe, a file as large as the disk.
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits() as i32)
        .open(folder.join(id.to_string()))
        .ok()?;
    let is = file.metadata().ok()?;
    if !is.is_file() || is.uid() != id {
        return None;
    }
    let mut text = String::new();
    file.take(200).read_to_string(&mut text).ok()?;
    let value = |name: &str| {
        let mut lines = text.lines().filter_map(|line| line.split_once('='));
        lines.find(|(key, _)| *key == name).map(|(_, value)| value)
    };
    let larger = value("text").and_then(|n| n.parse::<f64>().ok());
    Some(Look {
        dark: value("scheme") != Some("light"),
        text: larger
            .filter(|n| n.is_finite())
            .unwrap_or(1.0)
            .clamp(0.75, 2.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWD: &str = "root:x:0:0::/root:/bin/bash\n\
        greeter:x:963:963:greetd greeter user:/:/bin/bash\n\
        nobody:x:65534:65534:Kernel Overflow User:/:/usr/bin/nologin\n\
        anna:x:1000:1000:Anna Berg,,,:/home/anna:/bin/zsh\n\
        jonas:x:1001:1001::/home/jonas:/bin/bash\n\
        backup:x:1002:1002::/:/usr/bin/nologin\n\
        jonas:x:1001:1001::/home/jonas:/bin/bash\n\
        broken:x\n";

    #[test]
    fn only_people_are_listed_once_and_by_their_full_name() {
        let people = read(PASSWD, (1000, 60000));
        let names: Vec<_> = people
            .iter()
            .map(|p| (p.name.as_str(), p.called.as_str()))
            .collect();
        assert_eq!(names, [("anna", "Anna Berg"), ("jonas", "jonas")]);
    }

    #[test]
    fn the_last_one_is_among_those_shown() {
        let file = std::env::temp_dir().join(format!("skyarch-passwd-{}", std::process::id()));
        fs::write(&file, PASSWD).unwrap();
        let names = |last, shown| {
            all(Some(&file), last, shown)
                .into_iter()
                .map(|p| p.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(None, 1), ["anna", "jonas"]);
        assert_eq!(names(Some("jonas"), 2), ["anna", "jonas"]);
        assert_eq!(names(Some("jonas"), 1), ["jonas", "anna"]);
        assert_eq!(names(Some("gone"), 1), ["anna", "jonas"]);
        fs::remove_file(&file).unwrap();
    }

    #[test]
    fn the_numbers_of_people_are_the_systems() {
        assert_eq!(
            limits("# UID_MIN 5\nUID_MIN\t\t 500\nUID_MAX  9000\n"),
            (500, 9000)
        );
        assert_eq!(limits(""), (1000, 60000));
    }

    #[test]
    fn a_look_counts_only_if_it_is_the_persons() {
        let folder = std::env::temp_dir().join(format!("skyarch-looks-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let me = fs::metadata(&folder).unwrap().uid();
        let mine = folder.join(me.to_string());
        fs::write(&mine, "scheme=light\ntext=1.25\n").unwrap();
        assert_eq!(
            look(&folder, me),
            Look {
                dark: false,
                text: 1.25
            }
        );
        fs::write(&mine, "text=NaN\nscheme=pink\n").unwrap();
        assert_eq!(look(&folder, me), Look::default());
        fs::write(&mine, "text=90\n").unwrap();
        assert_eq!(look(&folder, me).text, 2.0);
        // Somebody else's, a link, a folder, none.
        fs::write(folder.join("4242"), "scheme=light\n").unwrap();
        assert_eq!(look(&folder, 4242), Look::default());
        fs::remove_file(&mine).unwrap();
        std::os::unix::fs::symlink(folder.join("4242"), &mine).unwrap();
        assert_eq!(look(&folder, me), Look::default());
        fs::remove_file(&mine).unwrap();
        fs::create_dir(&mine).unwrap();
        assert_eq!(look(&folder, me), Look::default());
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(look(&folder, me), Look::default());
    }
}
