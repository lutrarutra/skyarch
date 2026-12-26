//! The firmware's list of what it can start, and skyarch's line in it.
//!
//! `bootctl` writes that line when `archinstall` installs it, but an empty one: `arch-chroot` runs it in a namespace of
//! processes, which it takes for a container, and there it doesn't look at the partition (systemd 263,
//! src/shared/find-esp.c: `VERIFY_ESP_SKIP_DEVICE_CHECK`). The line then says partition 0 without a UUID, and the
//! firmware finds nothing. So the last step of an install takes such lines out, adds the right one before all others with
//! `efibootmgr`, and reads the list again.
//!
//! Firmware that forgets its list, or doesn't look at it, starts `/EFI/BOOT/BOOTX64.EFI`, which `bootctl` puts beside
//! (`finish.rs` checks that it is there).

use std::fs;
use std::path::Path;
use std::process::Command;

use crate::disks::{self, Disk};
use crate::finish;
use crate::table::Entry;

/// Where the kernel shows the firmware's variables.
pub const VARIABLES: &str = "/sys/firmware/efi/efivars";
const GLOBAL: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";

/// systemd-boot, and the one before it, which `bootctl` keeps for when the new one doesn't work.
const START: &str = "/EFI/systemd/systemd-bootx64.efi";
const START_BEFORE: &str = "/EFI/systemd/systemd-boot-fallbackx64.efi";
const NAME: &str = "Linux Boot Manager";
const NOWHERE: &str = "00000000-0000-0000-0000-000000000000";

/// A line of the list that starts a file on a partition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// `0003`, of `Boot0003`.
    pub number: String,
    pub title: String,
    pub is_active: bool,
    /// The partition's UUID in small letters.
    pub uuid: String,
    /// With `/` between its folders.
    pub file: String,
}

impl Line {
    fn is_skyarchs(&self) -> bool {
        [START, START_BEFORE]
            .iter()
            .any(|file| self.file.eq_ignore_ascii_case(file))
    }
}

/// The lines that start a file on a partition of a GPT, by their numbers.
pub fn lines(variables: &Path) -> Vec<Line> {
    let mut lines: Vec<Line> = fs::read_dir(variables)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|file| {
            let name = file.file_name();
            let number = number(name.to_str()?)?;
            line(number, &fs::read(file.path()).ok()?)
        })
        .collect();
    lines.sort_by(|a, b| a.number.cmp(&b.number));
    lines
}

/// Of `Boot0001-8be4df61-93ca-11d2-aa0d-00e098032b8c`.
fn number(name: &str) -> Option<&str> {
    let number = name
        .strip_prefix("Boot")?
        .strip_suffix(GLOBAL)?
        .strip_suffix('-')?;
    (number.len() == 4 && number.chars().all(|c| c.is_ascii_hexdigit())).then_some(number)
}

/// UEFI 2.10, 3.1.3 `EFI_LOAD_OPTION`, after the 4 bytes with the variable's attributes that efivarfs puts before each.
fn line(number: &str, bytes: &[u8]) -> Option<Line> {
    let option = bytes.get(4..)?;
    let is_active = option.first()? & 1 == 1;
    let paths = usize::from(u16::from_le_bytes([*option.get(4)?, *option.get(5)?]));
    let (title, used) = text(option.get(6..)?)?;
    let mut paths = option.get(6 + used..)?.get(..paths)?;
    let (mut uuid, mut file) = (None, None);
    while let [kind, sub, low, high, rest @ ..] = paths {
        let length = usize::from(u16::from_le_bytes([*low, *high]));
        let content = rest.get(..length.checked_sub(4)?)?;
        match (kind, sub) {
            // A partition: of a GPT (2), known by its UUID (2).
            (4, 1) if content.get(36..38) == Some(&[2, 2]) => uuid = guid(content.get(20..36)?),
            (4, 4) => file = Some(text(content)?.0.replace('\\', "/")),
            (0x7f, _) => break,
            _ => {}
        }
        paths = &rest[length - 4..];
    }
    Some(Line {
        number: number.to_owned(),
        title,
        is_active,
        uuid: uuid?,
        file: file?,
    })
}

/// UTF-16 up to its end, and how many bytes that was.
fn text(bytes: &[u8]) -> Option<(String, usize)> {
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes(*unit));
    let letters: Vec<u16> = units.take_while(|unit| *unit != 0).collect();
    let used = 2 * (letters.len() + 1);
    (used <= bytes.len()).then(|| (String::from_utf16_lossy(&letters), used))
}

/// As it is written: the first three groups are stored backwards.
fn guid(bytes: &[u8]) -> Option<String> {
    let order = [3, 2, 1, 0, 5, 4, 7, 6, 8, 9, 10, 11, 12, 13, 14, 15];
    let mut uuid = String::new();
    for (n, at) in order.into_iter().enumerate() {
        if [4, 6, 8, 10].contains(&n) {
            uuid.push('-');
        }
        uuid += &format!("{:02x}", bytes.get(at)?);
    }
    Some(uuid)
}

/// The number of what the firmware starts first.
fn first(variables: &Path) -> Option<String> {
    let order = fs::read(variables.join(format!("BootOrder-{GLOBAL}"))).ok()?;
    let first = order.get(4..6)?;
    Some(format!("{:04X}", u16::from_le_bytes([first[0], first[1]])))
}

/// Has the firmware start skyarch from this partition of the disk, before anything else. `now` are the disk's
/// partitions as they are after the install.
pub fn start_from(disk: &Disk, boot: &Entry, now: &[Entry]) -> Result<(), String> {
    let variables = Path::new(VARIABLES);
    let before = disk.table.iter().flat_map(|table| &table.entries);
    let gone: Vec<&str> = before
        .map(|entry| &*entry.uuid)
        .filter(|uuid| now.iter().all(|entry| entry.uuid != *uuid))
        .collect();
    for number in dead(&lines(variables), &boot.uuid, &gone) {
        // One that stays does no harm behind the right one.
        if let Err(e) = finish::run(Command::new("efibootmgr").args(["-q", "-b", &number, "-B"])) {
            eprintln!("Boot{number} can't be taken out: {e}");
        }
    }
    let added = finish::run(
        Command::new("efibootmgr")
            .args(["-q", "-c", "-d"])
            .arg(disks::node(&disk.name))
            .args(["-p", &boot.number.to_string()])
            .args(["-l", &START.replace('/', "\\"), "-L", NAME]),
    );
    let why = match added {
        Err(e) => e,
        Ok(()) if is_first(variables, &boot.uuid) => return Ok(()),
        Ok(()) => "it isn't the first in its list".into(),
    };
    Err(format!(
        "skyarch is on the disk, but the computer's firmware didn't take note of it ({why}). Restart, open the \
         computer's own start menu (often F12, F11 or Esc right after switching it on) and choose {}",
        match disk.model.trim() {
            "" => "the disk",
            model => model,
        }
    ))
}

/// The numbers of the lines to take out: those of skyarch's start program without a partition or on this very one, as after
/// an earlier try, and all of partitions that this install erased.
fn dead(lines: &[Line], ours: &str, gone: &[&str]) -> Vec<String> {
    lines
        .iter()
        .filter(|line| {
            (line.is_skyarchs() && (line.uuid == NOWHERE || line.uuid == ours))
                || gone.contains(&&*line.uuid)
        })
        .map(|line| line.number.clone())
        .collect()
}

fn is_first(variables: &Path, uuid: &str) -> bool {
    let Some(first) = first(variables) else {
        return false;
    };
    lines(variables).iter().any(|line| {
        line.number.eq_ignore_ascii_case(&first)
            && line.is_active
            && line.uuid == uuid
            && line.file.eq_ignore_ascii_case(START)
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A folder as efivarfs shows the firmware's variables.
    pub struct Variables(pub PathBuf);

    impl Drop for Variables {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    impl Variables {
        pub fn new(name: &str) -> Variables {
            let dir = std::env::temp_dir()
                .join(format!("skyarch-firmware-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Variables(dir)
        }

        pub fn put(&self, name: &str, bytes: &[u8]) {
            fs::write(self.0.join(format!("Boot{name}-{GLOBAL}")), bytes).unwrap();
        }
    }

    fn wide(text: &str) -> Vec<u8> {
        (text.encode_utf16().chain([0]))
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    /// As firmware stores it; the partition's UUID is all `digit`.
    pub fn stored(title: &str, digit: u8, file: &str) -> Vec<u8> {
        let mut disk = vec![4, 1, 42, 0];
        disk.extend([1, 0, 0, 0]);
        disk.extend([0; 16]);
        disk.extend([digit * 0x11; 16]);
        disk.extend([2, 2]);
        let file = wide(file);
        let mut paths = disk;
        paths.extend([4, 4]);
        paths.extend((4 + file.len() as u16).to_le_bytes());
        paths.extend(file);
        paths.extend([0x7f, 0xff, 4, 0]);
        let mut all = vec![7, 0, 0, 0, 1, 0, 0, 0];
        all.extend((paths.len() as u16).to_le_bytes());
        all.extend(wide(title));
        all.extend(paths);
        all.extend(b"WINDOWS\0 more");
        all
    }

    fn uuid(digit: char) -> String {
        NOWHERE.replace('0', &digit.to_string())
    }

    /// As it was in the first trial that came this far: two lines of `bootctl`'s that point nowhere.
    #[test]
    fn dead_lines_go_and_others_stay() {
        let variables = Variables::new("dead");
        variables.put(
            "0000",
            &stored(
                "Windows Boot Manager",
                1,
                r"\EFI\Microsoft\Boot\bootmgfw.efi",
            ),
        );
        variables.put(
            "0003",
            &stored(NAME, 0, r"\EFI\systemd\systemd-bootx64.efi"),
        );
        variables.put(
            "0004",
            &stored(
                "Fallback Linux Boot Manager",
                0,
                r"\EFI\systemd\systemd-boot-fallbackx64.efi",
            ),
        );
        variables.put(
            "0005",
            &stored("Of an earlier try", 5, r"\EFI\systemd\systemd-bootx64.efi"),
        );
        variables.put(
            "0006",
            &stored("Another Arch", 6, r"\EFI\systemd\systemd-bootx64.efi"),
        );
        variables.put("0007", &stored("Erased", 7, r"\EFI\fedora\shimx64.efi"));
        variables.put("Order", &[7, 0, 0, 0, 3, 0]);
        let list = lines(&variables.0);
        assert_eq!(list.len(), 6);
        assert_eq!(list[1].uuid, NOWHERE);
        let gone = uuid('7');
        assert_eq!(
            dead(&list, &uuid('5'), &[&gone]),
            ["0003", "0004", "0005", "0007"]
        );
    }

    #[test]
    fn the_first_has_to_be_ours() {
        let variables = Variables::new("first");
        assert!(!is_first(&variables.0, &uuid('5')));
        variables.put(
            "000A",
            &stored(NAME, 5, r"\EFI\systemd\systemd-bootx64.efi"),
        );
        variables.put(
            "0001",
            &stored(NAME, 0, r"\EFI\systemd\systemd-bootx64.efi"),
        );
        assert!(!is_first(&variables.0, &uuid('5')), "no order");
        variables.put("Order", &[7, 0, 0, 0, 1, 0, 10, 0]);
        assert!(!is_first(&variables.0, &uuid('5')), "one that is nowhere");
        variables.put("Order", &[7, 0, 0, 0, 10, 0, 1, 0]);
        assert!(is_first(&variables.0, &uuid('5')));
        assert!(!is_first(&variables.0, &uuid('6')));
    }
}
