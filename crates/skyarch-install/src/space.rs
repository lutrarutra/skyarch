//! Putting skyarch next to what a drive has: in its free space, or in place of one partition.
//!
//! Both are the same underneath. There is one free stretch of the drive, or the stretch of the partition that
//! was chosen, and inside it two partitions are made: one to start from and one for the system. No other
//! partition is written to, moved or resized, and its line in the drive's list stays byte for byte
//! (`table.rs`).
//!
//! **The partition to start from is skyarch's own**, also where Windows has one. That one is often 100 MB,
//! which doesn't hold a kernel; nothing of it is touched this way; and taking skyarch away again is deleting
//! two partitions. How Windows gets into the menu then: `others.rs`.

use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::disks::{self, Disk, MIB, SMALLEST};
use crate::table::{self, Change, Entry, New, Piece, Table, Unread};
use crate::{fat, finish, ntfs, others};

/// The partition to start from. The same as on a whole drive.
pub const BOOT: u64 = 1024 * MIB;
/// What the partitions of a whole drive of the smallest size have, so the least here too.
const LEAST: u64 = SMALLEST - 2 * MIB;

pub const ESP: &str = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B";
const ROOT: &str = "4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709";
pub const FILES: &str = "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7";
pub const RESERVED: &str = "E3C9E316-0B5C-4DB8-817D-F92DF00215AE";
pub const REPAIR: &str = "DE94BBA4-06D1-4D40-A16A-BFD50179D6AC";
/// What people and their Linux keep files on: file systems, /home, /srv, /var, swap, encrypted.
const LINUX: [&str; 9] = [
    ROOT,
    "0FC63DAF-8483-4772-8E79-3D69D8477DE4",
    "44479540-F297-41B2-9AF7-D131D5F0458A",
    "933AC7E1-2EB4-4F13-B844-0E14E2AEF915",
    "3B8F8425-20E0-4F3B-907F-1A25A76F98E8",
    "4D21B016-B534-45C2-A9FB-5C16E091FD2D",
    "0657FD6D-A4AB-43C4-84E5-0933C84B4F4F",
    "CA7D7CCB-63ED-4C53-861C-1742536059CC",
    "7FFEC5C9-2D00-49B7-8941-3EA10A5586B7",
];

/// The names our partitions have while an install isn't finished, and then.
const UNFINISHED: [&str; 2] = [
    "skyarch start (not finished)",
    "skyarch system (not finished)",
];
const FINISHED: [&str; 2] = ["skyarch start", "skyarch system"];

/// Where on the drive skyarch goes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    /// The whole drive, erased.
    #[default]
    Disk,
    Free,
    /// One partition, by its name, erased.
    Partition(String),
}

/// The free space of a drive, or one of its partitions: whether skyarch can go there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Room {
    /// In bytes.
    pub size: u64,
    pub usable: bool,
    /// Why not, and what to do, in a sentence.
    pub why: String,
}

impl Room {
    fn not(size: u64, why: impl Into<String>) -> Room {
        Room {
            size,
            usable: false,
            why: why.into(),
        }
    }
}

/// Looks at what is on each drive, and says where skyarch can go.
pub fn look(disks: &mut [Disk]) {
    for disk in disks.iter_mut().filter(|disk| disk.usable) {
        let table = table::read(&disks::node(&disk.name), disk.sector);
        let (drive, sector) = (disks::node(&disk.name), disk.sector);
        look_at(
            disk,
            table,
            |part| ntfs::top_folder(&disks::node(part)),
            |entry| fat::has(&drive, entry.start * sector, others::WINDOWS),
        );
    }
}

pub fn look_at(
    disk: &mut Disk,
    table: Result<Table, Unread>,
    top_folder: impl Fn(&str) -> std::io::Result<Vec<String>>,
    starts_windows: impl Fn(&Entry) -> std::io::Result<bool>,
) {
    let table = match table {
        Ok(table) if knows(disk, &table) => table,
        table => {
            let why = match table {
                Err(Unread::Missing) if disk.fs.is_empty() => {
                    "Nothing is on this drive: skyarch can have all of it"
                }
                Err(Unread::Missing) => {
                    "It has no partitions, so there is no free space next to them"
                }
                Err(Unread::Old) => {
                    "This drive has the old kind of partition list (MBR), and skyarch needs the new one (GPT)"
                }
                Ok(_) => {
                    "Its list of partitions was changed since the computer started. Restart the computer"
                }
                Err(Unread::Damaged(why)) => {
                    eprintln!("skyarch-installd: {}: {why}", disk.name);
                    "Its list of partitions is damaged. Start the system that is on it once, or repair it there"
                }
            };
            for part in &mut disk.partitions {
                part.room = Room::not(part.size, why);
            }
            disk.free = Room::not(0, why);
            return;
        }
    };
    let ours = unfinished(&table);
    for part in &mut disk.partitions {
        let Some(entry) = table.entries.iter().find(|e| e.number == part.number) else {
            continue; // `knows` found it
        };
        let is_ours = ours.iter().any(|ours| ours.number == entry.number);
        let (what, why) = if is_ours {
            (
                "unfinished",
                "It is left from a try that was cut off, and counts as free space",
            )
        } else {
            told(entry, &part.fs, || top_folder(&part.name))
        };
        part.what = what;
        let bytes = Stretch::of(&table, entry.start, entry.end()).map_or(0, |s| s.bytes(&table));
        part.room = if !why.is_empty() {
            Room::not(part.size, why)
        } else if bytes < LEAST {
            Room::not(part.size, "It is too small: skyarch needs 24 GiB")
        } else {
            Room {
                size: part.size,
                usable: true,
                why: String::new(),
            }
        };
    }
    let has_windows = (disk.partitions.iter()).any(|p| matches!(p.what, "windows" | "locked"));
    for part in disk.partitions.iter_mut().filter(|p| p.what == "start") {
        let entry = table.entries.iter().find(|e| e.number == part.number);
        part.starts_windows = entry.is_some_and(|entry| {
            starts_windows(entry).unwrap_or_else(|e| {
                eprintln!("skyarch-installd: {}: {e}", part.name);
                has_windows
            })
        });
    }
    let size = free(&table).map_or(0, |stretch| stretch.bytes(&table));
    disk.free = if table.entries.len() - ours.len() + 2 > table.room {
        Room::not(
            size,
            "Its list of partitions is full: delete one you don't need",
        )
    } else if size < LEAST {
        let has = match size {
            0 => "There is no free space on this drive".into(),
            size => format!(
                "The largest free space on this drive has {} GiB",
                size >> 30
            ),
        };
        Room::not(
            size,
            format!(
                "{has}, and skyarch needs 24 GiB. Make a partition smaller first, in the system it belongs to"
            ),
        )
    } else {
        Room {
            size,
            usable: true,
            why: String::new(),
        }
    };
    let mut hash = DefaultHasher::new();
    format!("{table:?}").hash(&mut hash);
    disk.layout = format!("{:016x}", hash.finish());
    disk.table = Some(table);
}

/// Whether the kernel has the same partitions as the table.
fn knows(disk: &Disk, table: &Table) -> bool {
    let known = |entry: &Entry| {
        disk.partitions.iter().any(|part| {
            part.number == entry.number
                && part.start == entry.start * table.sector
                && part.size == entry.size * table.sector
        })
    };
    disk.partitions.len() == table.entries.len() && table.entries.iter().all(known)
}

/// What a partition is, and why skyarch can't have it, or nothing.
fn told(
    entry: &Entry,
    fs: &str,
    top_folder: impl Fn() -> std::io::Result<Vec<String>>,
) -> (&'static str, &'static str) {
    match &*entry.kind {
        ESP => return ("start", "The computer starts from it"),
        RESERVED => return ("reserved", "Windows needs it"),
        REPAIR => return ("repair", "Windows repairs itself from it"),
        _ => {}
    }
    match fs {
        "BitLocker" => {
            return (
                "locked",
                "It is locked by BitLocker, so Windows itself may be on it",
            );
        }
        "ntfs" => match top_folder() {
            Ok(names) => {
                let has = |name: &str| names.iter().any(|n| n.eq_ignore_ascii_case(name));
                if has("Windows") {
                    return ("windows", "Windows is on it");
                } else if has("Recovery") {
                    return ("repair", "Windows repairs itself from it");
                }
            }
            Err(e) => {
                eprintln!("skyarch-installd: partition {}: {e}", entry.number);
                return ("files", "It can't be told whether Windows is on it");
            }
        },
        "LVM2_member" | "linux_raid_member" | "ddf_raid_member" | "isw_raid_member"
        | "zfs_member" => {
            return ("set", "It belongs together with others (LVM or RAID)");
        }
        _ => {}
    }
    if entry.attrs.contains("RequiredPartition") {
        return ("other", "The computer's maker says that it is needed");
    }
    let is_linux = LINUX.contains(&&*entry.kind);
    if !is_linux && entry.kind != FILES {
        return ("other", "It belongs to another system");
    }
    let what = match fs {
        "" => "empty",
        "swap" => "swap",
        "ext4" | "btrfs" | "xfs" | "f2fs" | "crypto_LUKS" if is_linux => "linux",
        _ => "files",
    };
    (what, "")
}

/// Our two partitions of an install that was cut off, or none. Nobody else has two with these names, one
/// right after the other, of which the one's UUID is made from the other's.
fn unfinished(table: &Table) -> Vec<&Entry> {
    let named = |name: &str| {
        let mut all = table.entries.iter().filter(move |entry| entry.name == name);
        all.next().filter(|_| all.next().is_none())
    };
    match UNFINISHED.map(named) {
        [Some(boot), Some(root)]
            if (&*boot.kind, &*root.kind) == (ESP, ROOT)
                && boot.size * table.sector == BOOT
                && root.start == boot.end()
                && root.uuid == other_uuid(&boot.uuid) =>
        {
            vec![boot, root]
        }
        _ => Vec::new(),
    }
}

/// The system partition's UUID, from that of the one to start from: another first digit.
fn other_uuid(uuid: &str) -> String {
    let first = uuid
        .chars()
        .next()
        .and_then(|c| c.to_digit(16))
        .unwrap_or(0);
    let other = char::from_digit(first ^ 8, 16).unwrap_or('0');
    format!("{other}{}", uuid.get(1..).unwrap_or_default())
}

/// Sectors in a row, from a whole MiB to a whole MiB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stretch {
    from: u64,
    to: u64,
}

impl Stretch {
    fn of(table: &Table, from: u64, to: u64) -> Option<Stretch> {
        let mib = MIB / table.sector;
        let (from, to) = (from.next_multiple_of(mib), to / mib * mib);
        (from < to).then_some(Stretch { from, to })
    }

    fn bytes(self, table: &Table) -> u64 {
        (self.to - self.from) * table.sector
    }
}

/// The largest free stretch. What a try of ours left counts as free.
fn free(table: &Table) -> Option<Stretch> {
    let ours = unfinished(table);
    let mut taken: Vec<&Entry> = (table.entries.iter())
        .filter(|entry| !ours.contains(entry))
        .collect();
    taken.sort_by_key(|entry| entry.start);
    let mut from = table.first;
    let mut largest: Option<Stretch> = None;
    let ends = taken
        .iter()
        .map(|entry| (entry.start, entry.end()))
        .chain([(table.last + 1, 0)]);
    for (to, next) in ends {
        let found = Stretch::of(table, from, to.max(from));
        if found.map(|s| s.to - s.from) > largest.map(|s| s.to - s.from) {
            largest = found;
        }
        from = from.max(next);
    }
    largest
}

/// What to change in the table to make room for skyarch at `place`.
pub fn plan(table: &Table, place: &Place, number: Option<u32>) -> Result<Change, String> {
    let ours = unfinished(table);
    let (stretch, delete) = match place {
        Place::Disk => return Err("The whole drive needs no plan".into()),
        Place::Free => (free(table), ours.iter().map(|entry| entry.number).collect()),
        Place::Partition(name) => {
            let chosen = table.entries.iter().find(|e| Some(e.number) == number);
            let chosen =
                chosen.ok_or_else(|| format!("The partition {name} isn't there any more"))?;
            // What a try of ours left goes too, or there would be two of it.
            let mut delete: Vec<u32> = ours.iter().map(|entry| entry.number).collect();
            delete.push(chosen.number);
            (Stretch::of(table, chosen.start, chosen.end()), delete)
        }
    };
    let stretch = stretch
        .filter(|stretch| stretch.bytes(table) >= LEAST)
        .ok_or("There isn't enough room for skyarch there")?;
    // The same again after a try that was cut off, so that the firmware's list of systems gets no second one.
    let uuid = match ours.first() {
        Some(boot) => boot.uuid.clone(),
        None => {
            let new = fs::read_to_string("/proc/sys/kernel/random/uuid");
            new.map_err(|e| e.to_string())?.trim().to_owned()
        }
    };
    let boot = BOOT / table.sector;
    let new = |start, size, kind, uuid, name| New {
        start,
        size,
        kind,
        uuid,
        name,
    };
    let rest = stretch.to - stretch.from - boot;
    Ok(Change {
        delete,
        add: vec![
            new(stretch.from, boot, ESP, uuid.clone(), UNFINISHED[0]),
            new(
                stretch.from + boot,
                rest,
                ROOT,
                other_uuid(&uuid),
                UNFINISHED[1],
            ),
        ],
        rename: Vec::new(),
    })
}

/// The partitions that were made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    pub boot: Entry,
    pub root: Entry,
    /// The names of all others on the drive, which stay as they are.
    pub others: Vec<String>,
    table: Table,
    /// The drive's first sector.
    first: Vec<u8>,
}

impl Made {
    fn of(disk: &str, table: Table, first: Vec<u8>) -> Result<Made, String> {
        let [boot, root] = &unfinished(&table)[..] else {
            return Err("The new partitions aren't there".into());
        };
        let others = table.entries.iter().filter(|e| e != boot && e != root);
        Ok(Made {
            boot: (*boot).clone(),
            root: (*root).clone(),
            others: others.map(|entry| part_name(disk, entry.number)).collect(),
            table: table.clone(),
            first,
        })
    }

    pub fn sector(&self) -> u64 {
        self.table.sector
    }

    /// The partitions of the drive that aren't ours.
    pub fn neighbours(&self) -> impl Iterator<Item = &Entry> {
        let ours = [self.boot.number, self.root.number];
        (self.table.entries.iter()).filter(move |entry| !ours.contains(&entry.number))
    }
}

/// `nvme0n1p5`, `sda5`: the kernel puts a p after a digit.
pub fn part_name(disk: &str, number: u32) -> String {
    let p = if disk.ends_with(|c: char| c.is_ascii_digit()) {
        "p"
    } else {
        ""
    };
    format!("{disk}{p}{number}")
}

/// Writes our two partitions into the drive's list, and waits for the kernel to have them. The list as it was
/// is kept in `run`.
pub fn make(disk: &Disk, place: &Place, run: &Path) -> Result<Made, String> {
    let node = disks::node(&disk.name);
    let before = disk
        .table
        .as_ref()
        .ok_or("The drive's partitions weren't read")?;
    let number = disk.partition(place).map(|part| part.number);
    let change = plan(before, place, number)?;
    let saved = table::dump(&node, before.sector)?;
    fs::write(run.join(BEFORE), &saved).map_err(|e| format!("{}: {e}", run.display()))?;
    // The journal too: the folder goes with the service.
    eprintln!(
        "The partitions of {} before:\n{}",
        disk.name,
        String::from_utf8_lossy(&saved)
    );

    let first = table::first_sector(&node).map_err(|e| format!("{}: {e}", disk.name))?;
    let made = Made::of(
        &disk.name,
        table::change(&node, before, &change, run)?,
        first,
    )?;
    // What looks at new partitions (udev) has them open for a moment.
    finish::patiently(|| {
        finish::run(Command::new("blockdev").arg("--rereadpt").arg(&node))?;
        settle()?;
        let sys = Path::new("/sys/block").join(&disk.name);
        let has = |entry: &Entry| {
            let dir = sys.join(part_name(&disk.name, entry.number));
            disks::extent(&dir) == Some((entry.start * before.sector, entry.size * before.sector))
        };
        if has(&made.boot) && has(&made.root) {
            Ok(())
        } else {
            Err("The new partitions didn't appear".into())
        }
    })?;
    Ok(made)
}

/// The file with the drive's list as it was, in the service's folder and on the partition to start from.
pub const BEFORE: &str = "partitions-before.txt";

fn settle() -> Result<(), String> {
    finish::run(Command::new("udevadm").args(["settle", "--timeout=30"]))
}

/// The file systems on our two partitions, as `archinstall` 4.5 makes them on a whole drive
/// (lib/disk/device_handler.py, lib/disk/luks.py): it takes them ready made here.
pub fn format(
    disk: &Disk,
    made: &Made,
    passphrase: Option<&str>,
    run: &Path,
) -> Result<(), String> {
    let node = |entry: &Entry| disks::node(&part_name(&disk.name, entry.number));
    let (boot, root) = (node(&made.boot), node(&made.root));
    // What was there before in this place would be found in it.
    finish::run(Command::new("wipefs").arg("--all").args([&boot, &root]))?;
    finish::run(Command::new("mkfs.fat").args(["-F", "32"]).arg(&boot))?;
    let place = run.join("new");
    fs::create_dir_all(&place).map_err(|e| format!("{}: {e}", place.display()))?;
    mounted(&boot, &place, "vfat", "sync", || {
        fs::copy(run.join(BEFORE), place.join(BEFORE))
            .map(|_| ())
            .map_err(|e| format!("Keeping the list of partitions: {e}"))
    })?;

    let system = match passphrase {
        None => root,
        Some(passphrase) => {
            finish::run_with(
                Command::new("cryptsetup")
                    .args(["--batch-mode", "--type", "luks2", "--pbkdf", "argon2id"])
                    .args([
                        "--hash",
                        "sha512",
                        "--key-size",
                        "512",
                        "--iter-time",
                        "10000",
                    ])
                    .args(["--use-urandom", "luksFormat"])
                    .arg(&root),
                passphrase.as_bytes(),
            )?;
            settle()?;
            finish::run_with(
                Command::new("cryptsetup")
                    .args(["open", "--type", "luks2"])
                    .arg(&root)
                    .arg(OPEN_AS),
                passphrase.as_bytes(),
            )?;
            PathBuf::from("/dev/mapper").join(OPEN_AS)
        }
    };
    finish::run(Command::new("mkfs.btrfs").arg("-f").arg(&system))?;
    mounted(&system, &place, "btrfs", "compress=zstd", || {
        for (name, _) in SUBVOLUMES {
            let mut create = Command::new("btrfs");
            finish::run(create.args(["subvolume", "create"]).arg(place.join(name)))?;
        }
        Ok(())
    })?;
    if passphrase.is_some() {
        // archinstall opens it itself.
        finish::patiently(|| finish::run(Command::new("cryptsetup").args(["close", OPEN_AS])))?;
    }
    // archinstall mounts them without saying what they are, and asks lsblk: both read udev's list, which has to know.
    finish::run(
        Command::new("udevadm")
            .args(["trigger", "--action=change", "--settle"])
            .args([node(&made.boot), node(&made.root)]),
    )
}

const OPEN_AS: &str = "root";

/// btrfs's parts and where they belong, also on a whole drive.
pub const SUBVOLUMES: [(&str, &str); 4] = [
    ("@", "/"),
    ("@home", "/home"),
    ("@log", "/var/log"),
    ("@pkg", "/var/cache/pacman/pkg"),
];

/// `kind` is always said: `mount` (util-linux 2.42) takes it from udev's list, which right after `mkfs` still has the
/// partition without one, and then tries whatever kinds the kernel has loaded.
fn mounted(
    device: &Path,
    at: &Path,
    kind: &str,
    options: &str,
    work: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let mut mount = Command::new("mount");
    finish::run(mount.args(["-t", kind, "-o", options]).arg(device).arg(at))?;
    let done = work();
    let closed = finish::patiently(|| finish::run(Command::new("umount").arg(at)));
    done.and(closed)
}

/// After the system is there: gives our partitions their names for good. Until then another try may take them.
/// Says so when anything else in the drive's list has changed since [`make`].
pub fn finished(disk: &Disk, made: &Made, run: &Path) -> Result<(), String> {
    let rename = Change {
        rename: vec![
            (made.boot.number, FINISHED[0]),
            (made.root.number, FINISHED[1]),
        ],
        ..Change::default()
    };
    let node = disks::node(&disk.name);
    // archinstall writes the list once more as it is, and the first sector as its library thinks right.
    let first = table::first_sector(&node).map_err(|e| format!("{}: {e}", disk.name))?;
    if first != made.first {
        let bytes = made.first.clone();
        table::write(&node, &[Piece { at: 0, bytes }])
            .map_err(|e| format!("{}: {e}", disk.name))?;
    }
    table::change(&node, &made.table, &rename, run).map(|_| ())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::fs::{File, OpenOptions};
    use std::io::Write;
    use std::os::unix::fs::FileExt;
    use std::process::Stdio;

    use rustix::fs::SeekFrom;

    use crate::table::Piece;

    const GIB: u64 = 1 << 30;

    /// The two partitions, as if made on a disk.
    pub fn made() -> Made {
        let entry = |number, start, size, kind: &str, uuid: &str, name: &str| Entry {
            number,
            start,
            size,
            kind: kind.into(),
            uuid: uuid.into(),
            name: name.into(),
            attrs: String::new(),
        };
        let uuid = "204eb8c0-14ef-4a1b-a9c1-d43602696138";
        let table = Table {
            first: 34,
            last: 200 * GIB / 512,
            sector: 512,
            room: 128,
            entries: vec![
                entry(
                    1,
                    2048,
                    204_800,
                    ESP,
                    "11111111-0000-0000-0000-000000000000",
                    "",
                ),
                entry(5, 409_600, BOOT / 512, ESP, uuid, UNFINISHED[0]),
                entry(
                    6,
                    409_600 + BOOT / 512,
                    99_614_720,
                    ROOT,
                    &other_uuid(uuid),
                    UNFINISHED[1],
                ),
            ],
        };
        Made::of("nvme0n1", table, Vec::new()).unwrap()
    }

    /// A drive in a file, which only takes the room of what was written.
    struct Drive {
        folder: PathBuf,
        sector: u64,
    }

    impl Drop for Drive {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.folder);
        }
    }

    /// Lines for sfdisk, with sizes in MiB so that they fit both sector sizes.
    const WINDOWS: &str = "\
        size=100MiB, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B, name=\"EFI system partition\", attrs=\"GUID:63\"\n\
        size=16MiB, type=E3C9E316-0B5C-4DB8-817D-F92DF00215AE, name=\"Microsoft reserved partition\", attrs=\"GUID:63\"\n\
        size=40GiB, type=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7, name=\"Basic data partition\"\n";
    const LINUX: &str = "\
        size=512MiB, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B\n\
        size=30GiB, type=0FC63DAF-8483-4772-8E79-3D69D8477DE4, name=\"root\"\n\
        size=4GiB, type=0657FD6D-A4AB-43C4-84E5-0933C84B4F4F, attrs=\"GUID:59\"\n\
        size=30GiB, type=0FC63DAF-8483-4772-8E79-3D69D8477DE4, name=\"spare\"\n";

    impl Drive {
        /// 100 GiB with these partitions, and with `last` MiB for Windows' repair files at its end.
        fn new(name: &str, sector: u64, parts: &str, last: u64) -> Drive {
            let folder =
                std::env::temp_dir().join(format!("skyarch-space-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            let drive = Drive { folder, sector };
            let size = 100 * GIB;
            File::create(drive.path()).unwrap().set_len(size).unwrap();
            let mut script = format!("label: gpt\n{parts}");
            if last > 0 {
                let start = (size / MIB - 1 - last) * (MIB / sector);
                script += &format!(
                    "start={start}, size={last}MiB, type={REPAIR}, attrs=\"RequiredPartition GUID:63\"\n"
                );
            }
            let mut sfdisk = Command::new("sfdisk")
                .args(["-q", "--sector-size", &sector.to_string()])
                .arg(drive.path())
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            sfdisk
                .stdin
                .take()
                .unwrap()
                .write_all(script.as_bytes())
                .unwrap();
            assert!(sfdisk.wait().unwrap().success());
            // A start code, and the old kind of table as Windows writes it.
            let file = drive.file();
            file.write_all_at(&[0xaa; 446], 0).unwrap();
            file.write_all_at(
                &[
                    0, 0, 2, 0, 0xee, 0xff, 0xff, 0xff, 1, 0, 0, 0, 0xff, 0xff, 0xff, 0xff,
                ],
                446,
            )
            .unwrap();
            // Something at the start, in the middle and at the very end of each partition.
            for entry in drive.table().entries {
                let (start, end) = (entry.start * sector, entry.end() * sector);
                for at in [start, (start + end) / 2, end - 8192] {
                    file.write_all_at(&[entry.number as u8; 8192], at).unwrap();
                }
            }
            drive
        }

        fn path(&self) -> PathBuf {
            self.folder.join("drive.img")
        }

        fn file(&self) -> File {
            (OpenOptions::new().read(true).write(true))
                .open(self.path())
                .unwrap()
        }

        fn table(&self) -> Table {
            table::read(&self.path(), self.sector).unwrap()
        }

        fn disk(&self) -> Disk {
            let mut disk = crate::answers::tests::disk();
            disk.name = "sda".into();
            disk.sector = self.sector;
            disk
        }

        /// A sum of everything on the drive between its tables that is outside of `except`, by its place.
        fn sums(&self, except: &[(u64, u64)]) -> BTreeMap<u64, u64> {
            let file = self.file();
            let size = file.metadata().unwrap().len();
            let mut sums = BTreeMap::new();
            let mut at = MIB;
            while let Ok(data) = rustix::fs::seek(&file, SeekFrom::Data(at)) {
                let hole = rustix::fs::seek(&file, SeekFrom::Hole(data)).unwrap();
                for block in (data / 4096)..hole.div_ceil(4096) {
                    let place = block * 4096;
                    let is_ours = except
                        .iter()
                        .any(|(from, to)| (*from..*to).contains(&place));
                    let mut bytes = [0; 4096];
                    if is_ours || place + 4096 > size - MIB {
                        continue;
                    }
                    file.read_exact_at(&mut bytes, place).unwrap();
                    if bytes != [0; 4096] {
                        let mut hash = DefaultHasher::new();
                        bytes.hash(&mut hash);
                        sums.insert(place, hash.finish());
                    }
                }
                at = hole;
            }
            sums
        }

        /// The first and the last MiB.
        fn ends(&self) -> [Vec<u8>; 2] {
            let file = self.file();
            let size = file.metadata().unwrap().len();
            [0, size - MIB].map(|at| {
                let mut bytes = vec![0; MIB as usize];
                file.read_exact_at(&mut bytes, at).unwrap();
                bytes
            })
        }

        /// What an install writes between its partitions' first and last byte.
        fn fill(&self, made: &Made) {
            for entry in [&made.boot, &made.root] {
                let (start, end) = (entry.start * self.sector, entry.end() * self.sector);
                for at in [start, end - 4096] {
                    self.file().write_all_at(&[0xee; 4096], at).unwrap();
                }
            }
        }
    }

    fn change_for(table: &Table, place: &Place, number: Option<u32>) -> Change {
        plan(table, place, number).unwrap()
    }

    /// Goes through an install on a drive in a file and cuts it off after each write, and in the middle of
    /// one; then tries again from there. Nothing of others ever changes.
    fn cut_everywhere(drive: &Drive, place: &Place, number: Option<u32>) {
        let before = drive.table();
        let ends = drive.ends();
        let change = change_for(&before, place, number);
        let chosen = number.and_then(|n| before.entries.iter().find(|e| e.number == n).cloned());
        let from = change.add[0].start * drive.sector;
        let to = (change.add[1].start + change.add[1].size) * drive.sector;
        if let Some(chosen) = &chosen {
            assert!(from >= chosen.start * drive.sector && to <= chosen.end() * drive.sector);
        }
        // In a second try it's all that is free, which the place of the chosen partition is a part of by then.
        let mut ours = vec![(from, to)];
        if number.is_some() {
            let mut end = MIB;
            for entry in before.entries.iter().filter(|e| Some(e.number) != number) {
                ours.push((end, entry.start * drive.sector));
                end = entry.end() * drive.sector;
            }
            ours.push((end, 100 * GIB));
        }
        let sums = drive.sums(&ours);
        assert!(
            sums.len() >= 3 * (before.entries.len() - 1),
            "{}",
            sums.len()
        );
        let others: Vec<Entry> = (before.entries.iter())
            .filter(|entry| Some(entry.number) != number)
            .cloned()
            .collect();
        let of_others = |table: &Table| -> Vec<Entry> {
            let is_other = |entry: &&Entry| others.iter().any(|other| other.uuid == entry.uuid);
            table.entries.iter().filter(is_other).cloned().collect()
        };
        let unharmed = |when: &str| {
            let now = drive.table();
            assert_eq!(of_others(&now), others, "{when}");
            assert_eq!(drive.sums(&ours), sums, "{when}");
            // The start code and the old kind of table.
            assert_eq!(drive.ends()[0][..512], ends[0][..512], "{when}");
            now
        };

        let (pieces, _) = table::prepare(&drive.path(), &before, &change, &drive.folder).unwrap();
        assert_eq!(pieces.len(), 2);
        // Small, whole blocks, and only where the tables are.
        for piece in &pieces {
            assert!(piece.bytes.len() <= 20480 && piece.at % 512 == 0);
            let end = piece.at + piece.bytes.len() as u64;
            assert!(
                end <= before.first * drive.sector || piece.at >= (before.last + 1) * drive.sector
            );
        }
        // The main table in one block, which a drive writes whole or not at all. With sectors of 4 KiB its header
        // is a sector of its own, so there it's two in one write.
        let main = if drive.sector == 512 {
            (0, 4096)
        } else {
            (4096, 8192)
        };
        assert_eq!((pieces[1].at, pieces[1].bytes.len()), main);
        let half = |piece: &Piece| Piece {
            at: piece.at,
            bytes: piece.bytes[..piece.bytes.len() / 2].to_vec(),
        };
        let cuts: [(&str, Vec<Piece>); 4] = [
            ("before the first write", vec![]),
            ("in the middle of the first", vec![half(&pieces[0])]),
            ("after the first", vec![pieces[0].clone()]),
            ("after the second", pieces.clone()),
        ];
        for (when, written) in cuts {
            let back = [(0, &ends[0]), (100 * GIB - MIB, &ends[1])].map(|(at, bytes)| Piece {
                at,
                bytes: bytes.clone(),
            });
            table::write(&drive.path(), &back).unwrap();
            table::write(&drive.path(), &written).unwrap();
            let now = unharmed(when);
            let is_there = written.len() == 2;
            assert_eq!(
                unfinished(&now).len(),
                if is_there { 2 } else { 0 },
                "{when}"
            );

            // Tried again: what was chosen may be gone by now, and is free space then.
            let (place, number) = match place {
                Place::Partition(_) if is_there => (&Place::Free, None),
                place => (place, number),
            };
            let again = change_for(&now, place, number);
            if is_there {
                assert_eq!(again.add[0].uuid, change.add[0].uuid);
                if chosen.is_none() {
                    assert_eq!(again.add[0], change.add[0], "in the same place");
                }
            }
            let table = table::change(&drive.path(), &now, &again, &drive.folder).unwrap();
            let made = Made::of("sda", table, Vec::new()).unwrap();
            drive.fill(&made);
            assert_eq!(made.neighbours().count(), others.len());
            unharmed(when);

            // The last write, cut off too.
            let rename = Change {
                rename: vec![
                    (made.boot.number, FINISHED[0]),
                    (made.root.number, FINISHED[1]),
                ],
                ..Change::default()
            };
            let (names, _) =
                table::prepare(&drive.path(), &made.table, &rename, &drive.folder).unwrap();
            table::write(&drive.path(), &names[..1]).unwrap();
            assert_eq!(unfinished(&unharmed(when)).len(), 2);
            table::change(&drive.path(), &made.table, &rename, &drive.folder).unwrap();
            let end = unharmed(when);
            assert!(
                unfinished(&end).is_empty(),
                "a finished skyarch is never taken for free space"
            );
            assert_eq!(end.entries.len(), others.len() + 2);

            // Taking skyarch away again gives the table there was, to the byte.
            if chosen.is_none() {
                let away = Change {
                    delete: vec![made.boot.number, made.root.number],
                    ..Change::default()
                };
                table::change(&drive.path(), &end, &away, &drive.folder).unwrap();
                assert_eq!(drive.ends(), ends, "{when}");
            }
        }
    }

    #[test]
    fn beside_windows_nothing_of_it_changes() {
        for sector in [512, 4096] {
            let drive = Drive::new(&format!("windows{sector}"), sector, WINDOWS, 700);
            cut_everywhere(&drive, &Place::Free, None);
        }
    }

    #[test]
    fn beside_a_linux_nothing_of_it_changes() {
        for sector in [512, 4096] {
            let drive = Drive::new(&format!("linux{sector}"), sector, LINUX, 0);
            cut_everywhere(&drive, &Place::Free, None);
        }
    }

    #[test]
    fn in_place_of_a_partition_only_that_one_goes() {
        for sector in [512, 4096] {
            let drive = Drive::new(&format!("spare{sector}"), sector, LINUX, 0);
            cut_everywhere(&drive, &Place::Partition("sda4".into()), Some(4));
            // Between two others.
            let drive = Drive::new(&format!("middle{sector}"), sector, LINUX, 0);
            cut_everywhere(&drive, &Place::Partition("sda2".into()), Some(2));
            let drive = Drive::new(&format!("with-windows{sector}"), sector, WINDOWS, 700);
            cut_everywhere(&drive, &Place::Partition("sda3".into()), Some(3));
        }
    }

    /// archinstall has libparted write the list again as it is. Where parted is, it shows what that changes.
    #[test]
    fn libparted_writes_the_same_list() {
        let drive = Drive::new("parted", 512, WINDOWS, 700);
        let before = drive.table();
        let change = change_for(&before, &Place::Free, None);
        let table = table::change(&drive.path(), &before, &change, &drive.folder).unwrap();
        let ends = drive.ends();
        let written = Command::new("parted")
            .args([
                "-s",
                drive.path().to_str().unwrap(),
                "set",
                "1",
                "esp",
                "on",
            ])
            .status();
        if !written.is_ok_and(|status| status.success()) {
            eprintln!("skipped: no parted here");
            return;
        }
        let now = drive.ends();
        assert_eq!(now[0][512..], ends[0][512..]);
        assert_eq!(now[1], ends[1]);
        assert_eq!(drive.table(), table);
    }

    #[test]
    fn a_list_that_changed_meanwhile_is_not_written() {
        let drive = Drive::new("changed", 512, LINUX, 0);
        let shown = drive.table();
        let change = change_for(&shown, &Place::Free, None);
        let label = Command::new("sfdisk")
            .args(["-q", "--part-label"])
            .arg(drive.path())
            .args(["2", "another"])
            .status();
        assert!(label.unwrap().success());
        let ends = drive.ends();
        let error = table::change(&drive.path(), &shown, &change, &drive.folder).unwrap_err();
        assert!(error.contains("changed since you chose"), "{error}");
        assert_eq!(drive.ends(), ends);
    }

    /// A disk as the kernel has it, from the table of a drive in a file.
    fn seen(drive: &Drive, fs: &[&str]) -> Disk {
        let mut disk = drive.disk();
        for (entry, fs) in drive.table().entries.iter().zip(fs) {
            disk.partitions.push(disks::Partition {
                name: part_name("sda", entry.number),
                size: entry.size * drive.sector,
                fs: (*fs).into(),
                label: String::new(),
                what: "",
                starts_windows: false,
                room: Room::default(),
                number: entry.number,
                start: entry.start * drive.sector,
            });
        }
        disk
    }

    fn looked(drive: &Drive, fs: &[&str], top: &[&str]) -> Disk {
        let mut disk = seen(drive, fs);
        look_at(
            &mut disk,
            table::read(&drive.path(), drive.sector),
            |_| Ok(top.iter().map(|name| (*name).to_owned()).collect()),
            |entry| fat::has(&drive.path(), entry.start * drive.sector, others::WINDOWS),
        );
        disk
    }

    #[test]
    fn windows_and_what_it_needs_are_never_offered() {
        let drive = Drive::new("offer", 512, WINDOWS, 700);
        let disk = looked(
            &drive,
            &["vfat", "", "ntfs", "ntfs"],
            &["$MFT", "Users", "WINDOWS"],
        );
        let what: Vec<&str> = disk.partitions.iter().map(|part| part.what).collect();
        assert_eq!(what, ["start", "reserved", "windows", "repair"]);
        for part in &disk.partitions {
            assert!(!part.room.usable && !part.room.why.is_empty(), "{part:?}");
        }
        assert!(disk.free.usable, "{:?}", disk.free);
        assert_eq!(disk.free.size / GIB, 59);
        assert!(!disk.layout.is_empty());

        // The same partition with only files on it is offered, and locked or unreadable it isn't.
        let files = looked(&drive, &["vfat", "", "ntfs", "ntfs"], &["$MFT", "Photos"]);
        assert!(files.partitions[2].room.usable && files.partitions[2].what == "files");
        let locked = looked(&drive, &["vfat", "", "BitLocker", "ntfs"], &[]);
        assert!(!locked.partitions[2].room.usable && locked.partitions[2].what == "locked");
        let mut unread = seen(&drive, &["vfat", "", "ntfs", "ntfs"]);
        look_at(
            &mut unread,
            table::read(&drive.path(), 512),
            |_| Err(std::io::Error::other("made up")),
            |_| Ok(false),
        );
        assert!(!unread.partitions[2].room.usable);
    }

    /// The partition Windows starts from is on this drive and Windows on another, or the other way round.
    #[test]
    fn windows_starts_from_where_its_start_program_is() {
        const APART: &str = "\
            size=1GiB, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B\n\
            size=40GiB, type=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7\n";
        let starts = |disk: &Disk| -> Vec<bool> {
            (disk.partitions.iter())
                .map(|part| part.starts_windows)
                .collect()
        };
        let drive = Drive::new("apart", 512, APART, 0);
        let fs = ["vfat", "ntfs"];
        let start = drive.table().entries[0].start * 512;
        let put = |system: &fat::tests::Image| {
            let bytes = std::fs::read(&system.0).unwrap();
            // The images have it at 1 MiB.
            drive
                .file()
                .write_all_at(&bytes[MIB as usize..], start)
                .unwrap();
        };
        put(&fat::tests::windows("apart", 5));
        let games = looked(&drive, &fs, &["$MFT", "Games"]);
        assert_eq!(starts(&games), [true, false]);
        assert!(games.free.usable);
        let json = serde_json::to_value(&games).unwrap();
        assert_eq!(json["partitions"][0]["starts_windows"], true);

        // Windows here has its start program elsewhere, and there is none to offer.
        put(&fat::tests::windows("apart-empty", 0));
        assert_eq!(starts(&looked(&drive, &fs, &["Windows"])), [false, false]);

        // It can't be read: then Windows beside it is the best guess there is.
        drive.file().write_all_at(&[0; 512], start).unwrap();
        assert_eq!(starts(&looked(&drive, &fs, &["Windows"])), [true, false]);
        assert_eq!(starts(&looked(&drive, &fs, &["Games"])), [false, false]);
    }

    #[test]
    fn a_linux_partition_is_offered_for_what_it_is() {
        let drive = Drive::new("spares", 512, LINUX, 0);
        let disk = looked(&drive, &["vfat", "ext4", "swap", "LVM2_member"], &[]);
        let told: Vec<(&str, bool)> = disk
            .partitions
            .iter()
            .map(|part| (part.what, part.room.usable))
            .collect();
        assert_eq!(
            told,
            [
                ("start", false),
                ("linux", true),
                ("swap", false),
                ("set", false)
            ]
        );
        assert!(disk.partitions[2].room.why.contains("too small"));
        let empty = looked(&drive, &["vfat", "ext4", "swap", ""], &[]);
        assert!(empty.partitions[3].room.usable && empty.partitions[3].what == "empty");
        // Of a system we don't know, and one the kernel sees otherwise.
        let mut other = drive.table();
        other.entries[3].kind = "7C3457EF-0000-11AA-AA11-00306543ECAC".into();
        let mut disk = seen(&drive, &["vfat", "ext4", "swap", "apfs"]);
        look_at(&mut disk, Ok(other), |_| Ok(Vec::new()), |_| Ok(false));
        assert_eq!(disk.partitions[3].what, "other");
        let mut disk = seen(&drive, &["vfat", "ext4", "swap", ""]);
        disk.partitions[1].size += 512;
        look_at(
            &mut disk,
            Ok(drive.table()),
            |_| Ok(Vec::new()),
            |_| Ok(false),
        );
        assert!(!disk.free.usable && disk.free.why.contains("Restart"));
        assert!(disk.partitions.iter().all(|part| !part.room.usable));
    }

    #[test]
    fn where_it_cant_be_right_the_reason_is_said() {
        let full = Drive::new("full", 512, &format!("{WINDOWS}size=40GiB\n"), 700);
        let disk = looked(&full, &["vfat", "", "ntfs", "", "ntfs"], &["Windows"]);
        assert!(
            !disk.free.usable && disk.free.why.contains("has 19 GiB"),
            "{:?}",
            disk.free
        );
        assert!(disk.partitions[3].room.usable);

        // Exactly what Windows gives for 24576 MB, wherever that begins.
        let sector = 512;
        let mut table = full.table();
        table.entries.truncate(3);
        table.last = table.entries[2].end() + 24 * GIB / sector - 1;
        assert!(free(&table).unwrap().bytes(&table) >= LEAST);
        table.last -= 3 * MIB / sector;
        assert!(free(&table).unwrap().bytes(&table) < LEAST);
        assert!(plan(&table, &Place::Free, None).is_err());

        let room = Drive::new("room", 512, "size=1GiB\nsize=1GiB\n", 0);
        let mut table = room.table();
        table.room = 3;
        let mut disk = seen(&room, &["", ""]);
        look_at(&mut disk, Ok(table), |_| Ok(Vec::new()), |_| Ok(false));
        assert!(disk.free.why.contains("full"));

        for (unread, words) in [
            (Unread::Missing, "all of it"),
            (Unread::Old, "MBR"),
            (Unread::Damaged(String::new()), "damaged"),
        ] {
            let mut disk = room.disk();
            look_at(&mut disk, Err(unread), |_| Ok(Vec::new()), |_| Ok(false));
            assert!(
                !disk.free.usable && disk.free.why.contains(words),
                "{:?}",
                disk.free
            );
        }
    }

    #[test]
    fn only_a_sound_list_is_read() {
        let drive = Drive::new("sound", 512, WINDOWS, 700);
        let read = || table::read(&drive.path(), 512);
        let good = drive.table();
        let size = 100 * GIB;
        let poke = |at: u64, bytes: &[u8]| {
            let mut was = vec![0; bytes.len()];
            drive.file().read_exact_at(&mut was, at).unwrap();
            drive.file().write_all_at(bytes, at).unwrap();
            was
        };
        // The copy at the end is damaged: everybody reads the main one.
        let was = poke(size - 512, b"XX");
        assert_eq!(read().as_ref(), Ok(&good));
        poke(size - 512, &was);
        // The main one is.
        let was = poke(512, b"XX");
        assert!(matches!(read(), Err(Unread::Damaged(_))));
        poke(512, &was);
        // One of both kinds.
        let was = poke(446 + 16 + 4, &[7]);
        assert_eq!(read(), Err(Unread::Old));
        poke(446 + 16 + 4, &was);
        assert_eq!(read().as_ref(), Ok(&good));
        // Copied to a larger drive.
        drive.file().set_len(size + GIB).unwrap();
        assert!(matches!(read(), Err(Unread::Damaged(_))));
        drive.file().set_len(0).unwrap();
        drive.file().set_len(size).unwrap();
        assert_eq!(read(), Err(Unread::Missing));
    }

    #[test]
    fn only_our_own_leftovers_are_taken_for_ours() {
        let good = made().table;
        assert_eq!(unfinished(&good).len(), 2);
        let changes: [&dyn Fn(&mut Table); 6] = [
            &|t| t.entries[2].name = "skyarch system".into(),
            &|t| t.entries[2].uuid = "00000000-0000-0000-0000-000000000000".into(),
            &|t| t.entries[2].start += 2048,
            &|t| t.entries[1].size -= 2048,
            &|t| t.entries[1].kind = FILES.into(),
            &|t| t.entries[0].name = UNFINISHED[0].into(),
        ];
        for change in changes {
            let mut table = good.clone();
            change(&mut table);
            assert!(unfinished(&table).is_empty(), "{table:?}");
        }
        assert_ne!(other_uuid("204e"), "204e");
        assert_eq!(other_uuid(&other_uuid("204e")), "204e");
        assert_eq!(part_name("nvme0n1", 5), "nvme0n1p5");
        assert_eq!(part_name("sda", 5), "sda5");
    }
}
