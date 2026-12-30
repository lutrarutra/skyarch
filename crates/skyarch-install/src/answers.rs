//! The window's answers, and whether they can be used. A refusal names the page it belongs to.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::disks::Disk;
use crate::password::Secrets;
use crate::space::Place;

/// What goes back over D-Bus: `ai.skyarch.Install1.Error.<page id>`, with a sentence to show.
#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "ai.skyarch.Install1.Error")]
pub enum Error {
    #[zbus(error)]
    ZBus(zbus::Error),
    #[zbus(name = "locale")]
    Locale(String),
    #[zbus(name = "network")]
    Network(String),
    #[zbus(name = "disk")]
    Disk(String),
    #[zbus(name = "user")]
    User(String),
    #[zbus(name = "timezone")]
    Timezone(String),
    #[zbus(name = "review")]
    Review(String),
    #[zbus(name = "progress")]
    Progress(String),
    /// Not for one page: the window and the service don't understand each other.
    #[zbus(name = "invalid")]
    Invalid(String),
    /// polkit said no.
    #[zbus(name = "denied")]
    Denied(String),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answers {
    pub disk: String,
    pub disk_id: String,
    /// Where on it: all of it, the free space, or one partition.
    #[serde(default)]
    pub place: Place,
    /// `Disk::layout` as it was shown, except for the whole disk.
    #[serde(default)]
    pub layout: String,
    /// The name of the disk or partition as the person typed it, to allow erasing it. Not asked for with the
    /// free space, where nothing is erased.
    #[serde(default)]
    pub erase: String,
    pub encrypt: bool,
    pub user: String,
    pub host: String,
    pub locale: String,
    pub keyboard: Keyboard,
    pub timezone: String,
    /// NVIDIA's driver too, if there is a card for it.
    #[serde(default)]
    pub nvidia: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Keyboard {
    pub layout: String,
    #[serde(default)]
    pub variant: String,
}

impl Answers {
    pub fn parse(json: &str) -> Result<Answers, Error> {
        serde_json::from_str(json).map_err(|e| Error::Invalid(format!("The answers: {e}")))
    }

    /// Everything that can be said without the passwords. Gives the disk to install on.
    pub fn check(&self, disks: &[Disk]) -> Result<Disk, Error> {
        self.check_locale()?;
        self.check_user()?;
        self.check_timezone()?;
        self.check_disk(disks)
    }

    /// The disk is the one that was shown, can be used, and its name was typed.
    fn check_disk(&self, disks: &[Disk]) -> Result<Disk, Error> {
        let disk = disks
            .iter()
            .find(|disk| disk.name == self.disk)
            .ok_or_else(|| Error::Disk(format!("The disk {} isn't there any more", self.disk)))?;
        if disk.id != self.disk_id {
            return Err(Error::Disk(format!(
                "{} is another disk now than the one you chose",
                self.disk
            )));
        }
        if !disk.usable {
            return Err(Error::Disk(format!("{}: {}", disk.name, disk.why)));
        }
        self.check_place(disk)?;
        Ok(disk.clone())
    }

    /// The place on it can be used, is as it was shown, and what is erased was typed.
    fn check_place(&self, disk: &Disk) -> Result<(), Error> {
        let (name, room) = match &self.place {
            Place::Disk => (Some(&disk.name), None),
            Place::Free => (None, Some(&disk.free)),
            Place::Partition(name) => {
                let part = disk.partition(&self.place);
                let part = part.ok_or_else(|| {
                    Error::Disk(format!("The partition {name} isn't there any more"))
                })?;
                (Some(name), Some(&part.room))
            }
        };
        if let Some(room) = room {
            if !room.usable {
                return Err(Error::Disk(format!("{}: {}", disk.name, room.why)));
            }
            if self.layout != disk.layout {
                return Err(Error::Disk(format!(
                    "The partitions of {} changed since you chose. Look at them again",
                    disk.name
                )));
            }
        }
        match name {
            Some(name) if self.erase != *name => {
                Err(Error::Review(format!("Type {name} to allow erasing it")))
            }
            _ => Ok(()),
        }
    }

    fn check_locale(&self) -> Result<(), Error> {
        check_locale(&self.locale, &self.keyboard)
    }

    fn check_user(&self) -> Result<(), Error> {
        check_user(&self.user, &self.host, Path::new("/etc"))
    }

    fn check_timezone(&self) -> Result<(), Error> {
        check_timezone(&self.timezone)
    }

    /// The passwords fit the other answers.
    pub fn check_secrets(&self, secrets: &Secrets) -> Result<(), Error> {
        check_password(&secrets.password)?;
        if self.encrypt && !is_typed(&secrets.passphrase) {
            return Err(Error::Disk(
                "Choose a passphrase for the encrypted disk".into(),
            ));
        }
        Ok(())
    }
}

/// A language and a keyboard that there are.
pub fn check_locale(locale: &str, keyboard: &Keyboard) -> Result<(), Error> {
    let supported = fs::read_to_string("/usr/share/i18n/SUPPORTED").ok();
    if !is_language(locale, supported.as_deref()) {
        return Err(Error::Locale(format!("There is no language {locale:?}")));
    }
    let xkb_name = |name: &str| {
        name.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-,".contains(c))
    };
    let Keyboard { layout, variant } = keyboard;
    // Neither may look like an option to a program that is given it.
    let is_option = layout.starts_with('-') || variant.starts_with('-');
    if layout.is_empty() || is_option || !xkb_name(layout) || !xkb_name(variant) {
        return Err(Error::Locale(format!(
            "There is no keyboard layout {layout:?} {variant:?}"
        )));
    }
    Ok(())
}

/// Names for a person and a computer. `etc` has the lists of the accounts that the system has itself.
pub fn check_user(user: &str, host: &str, etc: &Path) -> Result<(), Error> {
    let refused = |why: String| Err(Error::User(why));
    if !is_user_name(user) {
        return refused(
            "A user name has small letters, digits, _ and -, starts with a letter, and is at \
             most 31 long"
                .into(),
        );
    }
    // A user gets a group of the same name, so groups count too: useradd would fail over "video"
    // or "wheel" once the disk is erased.
    for list in ["passwd", "group"] {
        let list = fs::read_to_string(etc.join(list)).unwrap_or_default();
        if is_the_systems(user, &list) {
            return refused(format!("The name {user} is the system's own"));
        }
    }
    let host_ok = !host.is_empty()
        && host.len() <= 63
        && !host.starts_with('-')
        && !host.ends_with('-')
        && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if !host_ok {
        return refused(
            "A computer's name has letters, digits and -, and is at most 63 long".into(),
        );
    }
    Ok(())
}

pub fn is_user_name(user: &str) -> bool {
    let mut chars = user.chars();
    let starts_well = chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_');
    let goes_well = chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c));
    starts_well && goes_well && user.len() <= 31
}

pub fn check_timezone(timezone: &str) -> Result<(), Error> {
    let zones = Path::new("/usr/share/zoneinfo");
    let well_formed = !timezone.is_empty()
        && !timezone.starts_with('-')
        && timezone.split('/').all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-+".contains(c))
        });
    if !well_formed || (zones.exists() && !zones.join(timezone).is_file()) {
        return Err(Error::Timezone(format!(
            "There is no time zone {timezone:?}"
        )));
    }
    Ok(())
}

/// A password for the login.
pub fn check_password(password: &str) -> Result<(), Error> {
    if is_typed(password) {
        Ok(())
    } else {
        Err(Error::User("Choose a password".into()))
    }
}

/// A control character can't be typed at the login or at the start of the computer.
fn is_typed(secret: &str) -> bool {
    !secret.is_empty() && !secret.chars().any(char::is_control)
}

/// Whether glibc has this locale in UTF-8. Its list has a name and a character set in each line, and only
/// some of the names say UTF-8 too: `fr_FR.UTF-8 UTF-8`, but `hi_IN UTF-8`.
fn is_language(name: &str, supported: Option<&str>) -> bool {
    let well_formed = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_.@-".contains(c));
    let listed = match supported {
        Some(list) => list.lines().any(|line| {
            let mut columns = line.split_whitespace();
            columns.next() == Some(name) && columns.next() == Some("UTF-8")
        }),
        // No list here: a name that says it.
        None => name.len() > ".UTF-8".len() && name.ends_with(".UTF-8"),
    };
    well_formed && listed
}

/// Whether the system has a user or a group of its own by this name.
fn is_the_systems(name: &str, list: &str) -> bool {
    named(list).any(|(is, person)| is == name && !person)
}

/// The people of `/etc/passwd`.
pub fn people(passwd: &str) -> impl Iterator<Item = &str> {
    named(passwd)
        .filter(|(_, person)| *person)
        .map(|(name, _)| name)
}

/// The names of `/etc/passwd` or `/etc/group`, and whether each is a person's: the system's own have a number below
/// 1000, or are nobody. Both lists have the number in the third field.
fn named(list: &str) -> impl Iterator<Item = (&str, bool)> {
    list.lines().filter_map(|line| {
        let mut fields = line.split(':');
        let name = fields.next()?;
        let number: u32 = fields.nth(1)?.parse().ok()?;
        Some((name, (1000..65000).contains(&number)))
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use zeroize::Zeroizing;

    pub fn answers() -> Answers {
        Answers::parse(
            r#"{"disk": "nvme0n1", "disk_id": "1", "erase": "nvme0n1", "encrypt": true,
                "user": "ada", "host": "skyarch", "locale": "en_US.UTF-8",
                "keyboard": {"layout": "de", "variant": ""}, "timezone": "Europe/London"}"#,
        )
        .unwrap()
    }

    pub fn disk() -> Disk {
        Disk {
            name: "nvme0n1".into(),
            id: "1".into(),
            model: "Made up".into(),
            size: 500 << 30,
            removable: false,
            usable: true,
            why: String::new(),
            fs: String::new(),
            label: String::new(),
            partitions: Vec::new(),
            free: crate::space::Room::default(),
            layout: String::new(),
            table: None,
            sector: 512,
            seq: 1,
        }
    }

    #[test]
    fn a_disk_is_erased_only_as_it_was_shown_and_typed() {
        let good = answers();
        assert_eq!(good.check(&[disk()]).unwrap().name, "nvme0n1");
        assert!(matches!(good.check(&[]), Err(Error::Disk(_))));

        let mut other = disk();
        other.id = "2".into();
        assert!(matches!(good.check(&[other]), Err(Error::Disk(_))));

        let mut busy = disk();
        busy.usable = false;
        busy.why = "It is in use".into();
        assert!(matches!(good.check(&[busy]), Err(Error::Disk(_))));

        for typed in ["", "NVME0N1", "nvme0n1 ", "/dev/nvme0n1", "yes"] {
            let mut answers = answers();
            answers.erase = typed.into();
            assert!(
                matches!(answers.check(&[disk()]), Err(Error::Review(_))),
                "{typed:?}"
            );
        }
    }

    #[test]
    fn beside_others_it_goes_where_it_was_shown() {
        use crate::space::Room;
        let room = |usable| Room {
            size: 1,
            usable,
            why: if usable {
                String::new()
            } else {
                "Windows is on it".into()
            },
        };
        let part = |name: &str, usable| crate::disks::Partition {
            name: name.into(),
            size: 1,
            fs: String::new(),
            label: String::new(),
            what: "",
            starts_windows: false,
            room: room(usable),
            number: 1,
            start: 0,
        };
        let mut disk = disk();
        disk.free = room(true);
        disk.layout = "shown".into();
        disk.partitions = vec![part("nvme0n1p3", false), part("nvme0n1p4", true)];
        let check = |place: &str, erase: &str, layout: &str| {
            let mut answers = answers();
            answers.place = serde_json::from_str(place).unwrap();
            answers.erase = erase.into();
            answers.layout = layout.into();
            answers.check(std::slice::from_ref(&disk))
        };
        assert!(check(r#""free""#, "", "shown").is_ok());
        assert!(check(r#"{"partition": "nvme0n1p4"}"#, "nvme0n1p4", "shown").is_ok());
        assert!(check(r#""disk""#, "nvme0n1", "").is_ok());
        for (place, erase, layout) in [
            (r#""free""#, "", "another"),
            (r#"{"partition": "nvme0n1p4"}"#, "nvme0n1p4", "another"),
            (r#"{"partition": "nvme0n1p3"}"#, "nvme0n1p3", "shown"),
            (r#"{"partition": "nvme0n1p9"}"#, "nvme0n1p9", "shown"),
        ] {
            let error = check(place, erase, layout);
            assert!(matches!(error, Err(Error::Disk(_))), "{place}: {error:?}");
        }
        for (place, erase) in [
            (r#"{"partition": "nvme0n1p4"}"#, "nvme0n1"),
            (r#"{"partition": "nvme0n1p4"}"#, ""),
            (r#""disk""#, ""),
        ] {
            assert!(
                matches!(check(place, erase, "shown"), Err(Error::Review(_))),
                "{place}"
            );
        }
    }

    #[test]
    fn names_that_could_mean_something_else_are_refused() {
        let with = |change: &dyn Fn(&mut Answers)| {
            let mut answers = answers();
            change(&mut answers);
            answers.check(&[disk()])
        };
        for user in ["", "Ada", "1a", "a b", "a:b", "root", "a\nb", "-a"] {
            assert!(
                matches!(with(&|a| a.user = user.into()), Err(Error::User(_))),
                "{user:?}"
            );
        }
        for host in ["", "a b", "-a", "a.b", "a\n"] {
            assert!(matches!(
                with(&|a| a.host = host.into()),
                Err(Error::User(_))
            ));
        }
        for zone in [
            "",
            "../../etc/passwd",
            "/etc/passwd",
            "Europe//London",
            "Europe",
        ] {
            assert!(
                matches!(with(&|a| a.timezone = zone.into()), Err(Error::Timezone(_))),
                "{zone:?}"
            );
        }
        for locale in ["", "en_US", "en_US.UTF-8\nx", ".UTF-8", "de_DE@euro"] {
            assert!(matches!(
                with(&|a| a.locale = locale.into()),
                Err(Error::Locale(_))
            ));
        }
        assert!(matches!(
            with(&|a| a.keyboard.layout = "de\"; x".into()),
            Err(Error::Locale(_))
        ));
        assert!(Answers::parse(r#"{"disk": "sda"}"#).is_err());
    }

    #[test]
    fn a_language_is_one_glibc_has_in_utf8() {
        let supported = "fr_FR.UTF-8 UTF-8\nfr_FR ISO-8859-1\nfr_FR@euro ISO-8859-15\n\
                         hi_IN UTF-8\nbe_BY@latin UTF-8\n";
        let is = |name: &str| is_language(name, Some(supported));
        for name in ["fr_FR.UTF-8", "hi_IN", "be_BY@latin"] {
            assert!(is(name), "{name}");
        }
        for name in [
            "",
            "fr_FR",
            "fr_FR@euro",
            "hi_IN.UTF-8",
            "hi",
            "UTF-8",
            "hi_IN UTF-8",
        ] {
            assert!(!is(name), "{name:?}");
        }
        assert!(is_language("fr_FR.UTF-8", None));
        assert!(!is_language("hi_IN", None) && !is_language("a b.UTF-8", None));
    }

    #[test]
    fn system_users_and_groups_are_told_from_people() {
        let passwd = "root:x:0:0::/root:/bin/sh\nada:x:1000:1000::/home/ada:/bin/sh\n\
                      nobody:x:65534:65534::/:/bin/false\n";
        assert!(is_the_systems("root", passwd));
        assert!(is_the_systems("nobody", passwd));
        assert!(!is_the_systems("ada", passwd));
        assert!(!is_the_systems("bob", passwd));
        let group = "root:x:0:root\nwheel:x:998:ada\nvideo:x:985:\nada:x:1000:\n";
        for name in ["wheel", "video"] {
            assert!(is_the_systems(name, group), "{name}");
        }
        assert!(!is_the_systems("ada", group));
    }

    #[test]
    fn an_encrypted_disk_needs_a_passphrase() {
        let secrets = |password: &str, passphrase: &str| Secrets {
            password: Zeroizing::new(password.into()),
            passphrase: Zeroizing::new(passphrase.into()),
        };
        let mut answers = answers();
        assert!(answers.check_secrets(&secrets("a", "b")).is_ok());
        assert!(matches!(
            answers.check_secrets(&secrets("a", "")),
            Err(Error::Disk(_))
        ));
        assert!(matches!(
            answers.check_secrets(&secrets("", "b")),
            Err(Error::User(_))
        ));
        assert!(matches!(
            answers.check_secrets(&secrets("a\nb", "b")),
            Err(Error::User(_))
        ));
        answers.encrypt = false;
        assert!(answers.check_secrets(&secrets("a", "")).is_ok());
    }
}
