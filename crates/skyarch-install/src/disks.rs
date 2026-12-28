//! The disks of this computer, read from sysfs and udev's database.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::space::{Place, Room};
use crate::table::Table;

/// Less than this doesn't hold a system with one local model.
pub const SMALLEST: u64 = 24 << 30;

pub const MIB: u64 = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Disk {
    /// The kernel's name, as in `/dev/nvme0n1`.
    pub name: String,
    /// Tells this disk from another one that gets the same name later.
    pub id: String,
    pub model: String,
    /// In bytes.
    pub size: u64,
    pub removable: bool,
    pub usable: bool,
    /// Why it isn't usable, in words.
    pub why: String,
    /// What is directly on the disk, without partitions: a file system, or encryption
    /// (`crypto_LUKS`), LVM (`LVM2_member`) or RAID (`linux_raid_member`), in udev's words.
    pub fs: String,
    pub label: String,
    pub partitions: Vec<Partition>,
    /// The largest free stretch, and whether skyarch can go there (`space.rs`).
    pub free: Room,
    /// Stands for the list of partitions as it was read, to tell whether it is still the one shown.
    pub layout: String,
    #[serde(skip)]
    pub table: Option<Table>,
    /// Logical sector size, for the partition table.
    #[serde(skip)]
    pub sector: u64,
    /// The kernel's count of disks when this one appeared (`diskseq`), 0 if unknown.
    #[serde(skip)]
    pub seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Partition {
    pub name: String,
    pub size: u64,
    pub fs: String,
    pub label: String,
    /// What it is for (`space.rs`): `windows`, `start`, `reserved`, `repair`, `locked`, `linux`, `swap`, `files`,
    /// `empty`, `set`, `other` or `unfinished`. Empty when the drive's table can't be used.
    pub what: &'static str,
    /// Whether Windows' start program is on it. Windows itself may be on another drive.
    pub starts_windows: bool,
    /// Whether skyarch can go in its place.
    pub room: Room,
    #[serde(skip)]
    pub number: u32,
    /// In bytes.
    #[serde(skip)]
    pub start: u64,
}

impl Disk {
    /// The partition that was chosen, if one was.
    pub fn partition(&self, place: &Place) -> Option<&Partition> {
        let Place::Partition(name) = place else {
            return None;
        };
        self.partitions.iter().find(|part| part.name == *name)
    }
}

/// Where the facts are read: the running system, or a made-up one in tests.
pub struct Sources<'a> {
    pub sys_block: &'a Path,
    pub udev_data: &'a Path,
    pub mountinfo: String,
    pub swaps: String,
}

impl Sources<'_> {
    pub fn system() -> Sources<'static> {
        Sources {
            sys_block: Path::new("/sys/block"),
            udev_data: Path::new("/run/udev/data"),
            // Of this thread: the install has mounts of its own (device.rs).
            mountinfo: fs::read_to_string("/proc/thread-self/mountinfo").unwrap_or_default(),
            swaps: fs::read_to_string("/proc/swaps").unwrap_or_default(),
        }
    }
}

/// Every disk, largest first.
pub fn list(from: &Sources) -> std::io::Result<Vec<Disk>> {
    let mut disks = Vec::new();
    for entry in fs::read_dir(from.sys_block)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if is_disk(&name) && !is_hidden(&entry.path()) {
            disks.extend(read(&name, &entry.path(), from));
        }
    }
    disks.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
    Ok(disks)
}

/// Whether a block device is a disk of its own: not one made from others, in memory or optical,
/// and not a boot area of an eMMC.
fn is_disk(name: &str) -> bool {
    const OTHERS: [&str; 9] = ["loop", "ram", "zram", "dm-", "md", "sr", "fd", "nbd", "mtd"];
    let emmc_area = name.starts_with("mmcblk") && (name.contains("boot") || name.contains("rpmb"));
    !emmc_area && !OTHERS.iter().any(|kind| name.starts_with(kind))
}

fn read(name: &str, dir: &Path, from: &Sources) -> Option<Disk> {
    let size = number(&dir.join("size"))? * 512;
    if size == 0 {
        return None; // a card reader without a card
    }
    let device = text(&dir.join("dev"));
    let udev = properties(from.udev_data, &device);
    let model = [
        text(&dir.join("device/model")),
        text(&dir.join("device/name")),
    ]
    .into_iter()
    .find(|model| !model.is_empty())
    .unwrap_or_else(|| "Disk".into());

    let mut partitions = Vec::new();
    let mut devices = vec![(name.to_owned(), device)];
    let mut open = holds_others(dir);
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        let Ok(part) = entry.file_name().into_string() else {
            continue;
        };
        if !path.join("partition").exists() {
            continue;
        }
        let device = text(&path.join("dev"));
        let udev = properties(from.udev_data, &device);
        let get = |key: &str| udev.get(key).cloned().unwrap_or_default();
        let (start, size) = extent(&path).unwrap_or_default();
        partitions.push(Partition {
            start,
            size,
            number: number(&path.join("partition"))
                .and_then(|n| n.try_into().ok())
                .unwrap_or(0),
            what: "",
            starts_windows: false,
            room: Room::default(),
            fs: get("ID_FS_TYPE"),
            label: get("ID_FS_LABEL"),
            name: part.clone(),
        });
        open |= holds_others(&path);
        devices.push((part, device));
    }
    // As the kernel numbers them: nvme0n1p2 before nvme0n1p10.
    partitions.sort_by_key(|p| (p.name.len(), p.name.clone()));

    let get = |key: &str| udev.get(key).cloned().unwrap_or_default();
    let (fs, label) = (get("ID_FS_TYPE"), get("ID_FS_LABEL"));
    // On a stick the medium's file system is on the disk itself and on its first partition.
    let medium = is_medium(&fs, &label) || partitions.iter().any(|p| is_medium(&p.fs, &p.label));

    let why = if runs_from(&devices, &from.mountinfo) {
        "skyarch is running from it"
    } else if medium {
        "It is a medium to install skyarch from"
    } else if open || in_use(&devices, from) {
        "It is in use"
    } else if number(&dir.join("ro")) == Some(1) {
        "It can't be written to"
    } else if size < SMALLEST {
        "It is too small: skyarch needs 24 GiB"
    } else {
        ""
    };
    let serial = ["ID_SERIAL", "ID_WWN", "ID_PATH"]
        .iter()
        .find_map(|key| udev.get(*key))
        .cloned()
        .unwrap_or_default();
    let seq = number(&dir.join("diskseq")).unwrap_or(0);
    Some(Disk {
        // The kernel counts every disk that appears (diskseq), so another disk plugged in under the
        // same name has another number even when neither has a serial.
        id: format!("{seq}:{size}:{serial}"),
        seq,
        model,
        size,
        removable: number(&dir.join("removable")) == Some(1)
            || udev.get("ID_BUS").is_some_and(|bus| bus == "usb"),
        usable: why.is_empty(),
        why: why.into(),
        fs,
        label,
        partitions,
        free: Room::default(),
        layout: String::new(),
        table: None,
        sector: number(&dir.join("queue/logical_block_size")).unwrap_or(512),
        name: name.into(),
    })
}

/// Where a partition begins and how long it is, in bytes. sysfs counts in 512, whatever the drive has.
pub fn extent(dir: &Path) -> Option<(u64, u64)> {
    Some((
        number(&dir.join("start"))? * 512,
        number(&dir.join("size"))? * 512,
    ))
}

/// Whether it is skyarch's own medium, by the label iso/profiledef.sh gives it. When the system was
/// copied to memory (`copytoram`) nothing is mounted from the stick, but it is still what the person
/// installs from.
fn is_medium(fs: &str, label: &str) -> bool {
    fs == "iso9660" && label.starts_with("SKYARCH_")
}

/// Whether a volume is open on it (encryption, LVM, RAID).
fn holds_others(dir: &Path) -> bool {
    fs::read_dir(dir.join("holders")).is_ok_and(|mut holders| holders.next().is_some())
}

/// A device's node. sysfs can't have a `/` in a name and writes `!`: `cciss!c0d0` is /dev/cciss/c0d0.
pub fn node(name: &str) -> PathBuf {
    Path::new("/dev").join(name.replace('!', "/"))
}

/// The kernel's count of disks when this one appeared, if it is there.
pub fn seq(sys_block: &Path, disk: &str) -> Option<u64> {
    number(&sys_block.join(disk).join("diskseq"))
}

/// One path of several to an NVMe disk: the kernel hides it, and gives only the disk a node.
fn is_hidden(dir: &Path) -> bool {
    number(&dir.join("hidden")) == Some(1)
}

/// The open volumes on a disk, as `/dev/mapper` names.
pub fn volumes_on(sys_block: &Path, disk: &str) -> Vec<String> {
    if disk.is_empty() {
        return Vec::new(); // it would be those of every disk
    }
    let dir = sys_block.join(disk);
    let mut names = Vec::new();
    let parts = fs::read_dir(&dir).into_iter().flatten().flatten();
    for place in parts.map(|e| e.path()).chain([dir.clone()]) {
        for holder in fs::read_dir(place.join("holders"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = text(&sys_block.join(holder.file_name()).join("dm/name"));
            if !name.is_empty() && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// The live medium, as archiso mounts it.
fn runs_from(devices: &[(String, String)], mountinfo: &str) -> bool {
    mounts(mountinfo)
        .filter(|mount| mount.at.starts_with("/run/archiso/"))
        .any(|mount| mount.is_one_of(devices))
}

fn in_use(devices: &[(String, String)], from: &Sources) -> bool {
    let swap = from.swaps.lines().skip(1).any(|line| {
        let file = line.split_whitespace().next().unwrap_or_default();
        devices
            .iter()
            .any(|(name, _)| Path::new(file) == node(name))
    });
    swap || mounts(&from.mountinfo).any(|mount| mount.is_one_of(devices))
}

struct Mount<'a> {
    device: &'a str,
    at: &'a str,
    source: &'a str,
}

impl Mount<'_> {
    /// By number, or by name: btrfs mounts have a number of their own.
    fn is_one_of(&self, devices: &[(String, String)]) -> bool {
        devices
            .iter()
            .any(|(name, device)| self.device == device || Path::new(self.source) == node(name))
    }
}

/// `/proc/self/mountinfo` (proc_pid_mountinfo(5)).
fn mounts(mountinfo: &str) -> impl Iterator<Item = Mount<'_>> {
    mountinfo.lines().filter_map(|line| {
        let (before, after) = line.split_once(" - ")?;
        let mut before = before.split(' ').skip(2);
        Some(Mount {
            device: before.next()?,
            at: before.nth(1)?,
            source: after.split(' ').nth(1)?,
        })
    })
}

/// What is mounted at `top` and below, in the order to unmount it: the deepest first, and of several
/// at one place the last one first.
pub fn mounted_below(top: &Path, mountinfo: &str) -> Vec<PathBuf> {
    let mut places: Vec<PathBuf> = mounts(mountinfo)
        .map(|mount| PathBuf::from(unescape(mount.at)))
        .filter(|place| place.starts_with(top))
        .collect();
    places.reverse();
    places.sort_by_key(|place| std::cmp::Reverse(place.components().count()));
    places
}

/// The kernel writes space, tab, newline and backslash in a path as `\\` and three octal digits.
fn unescape(path: &str) -> String {
    [
        ("\\040", " "),
        ("\\011", "\t"),
        ("\\012", "\n"),
        ("\\134", "\\"),
    ]
    .iter()
    .fold(path.to_owned(), |path, (code, c)| path.replace(code, c))
}

/// Whether something from this disk is mounted at `at`.
pub fn mounted_from(disk: &Disk, at: &str, from: &Sources) -> bool {
    let device = |path: std::path::PathBuf| text(&path.join("dev"));
    let dir = from.sys_block.join(&disk.name);
    let devices: Vec<(String, String)> = disk_parts(&dir)
        .into_iter()
        .map(|part| (part.clone(), device(dir.join(part))))
        .collect();
    mounts(&from.mountinfo)
        .filter(|mount| mount.at == at)
        .any(|mount| mount.is_one_of(&devices))
}

/// Every block device that isn't this disk or a part of it, except those in memory and files (the
/// medium's own system is one): other disks, their partitions, and the volumes made from them.
pub fn others(
    sys_block: &Path,
    disk: &str,
    has_node: impl Fn(&str) -> bool,
) -> std::io::Result<Vec<String>> {
    let mut others = Vec::new();
    for entry in fs::read_dir(sys_block)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name == disk
            || ["loop", "ram", "zram"]
                .iter()
                .any(|kind| name.starts_with(kind))
            || (is_hidden(&entry.path()) && !has_node(&name))
        {
            continue;
        }
        others.extend(disk_parts(&entry.path()));
        others.push(name);
    }
    Ok(others)
}

fn disk_parts(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().join("partition").exists())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect()
}

fn text(path: &Path) -> String {
    fs::read_to_string(path)
        .map(|text| text.trim().to_owned())
        .unwrap_or_default()
}

fn number(path: &Path) -> Option<u64> {
    text(path).parse().ok()
}

/// udev's properties of a block device, from its database (`E:KEY=value` lines).
fn properties(data: &Path, device: &str) -> HashMap<String, String> {
    fs::read_to_string(data.join(format!("b{device}")))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.strip_prefix("E:")?.split_once('='))
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up sysfs and udev database, removed when dropped.
    struct Machine(PathBuf);

    impl Machine {
        fn new(name: &str) -> Machine {
            let dir =
                std::env::temp_dir().join(format!("skyarch-disks-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("block")).unwrap();
            fs::create_dir_all(dir.join("udev")).unwrap();
            Machine(dir)
        }

        fn put(&self, path: &str, content: &str) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }

        fn disk(&self, name: &str, dev: &str, bytes: u64) {
            self.put(&format!("block/{name}/size"), &(bytes / 512).to_string());
            self.put(&format!("block/{name}/dev"), dev);
            self.put(&format!("block/{name}/diskseq"), "7\n");
            self.put(&format!("block/{name}/device/model"), "Made up  \n");
        }

        fn part(&self, disk: &str, name: &str, dev: &str) {
            self.put(&format!("block/{disk}/{name}/partition"), "1");
            self.put(&format!("block/{disk}/{name}/start"), "2048");
            self.put(&format!("block/{disk}/{name}/size"), "2048");
            self.put(&format!("block/{disk}/{name}/dev"), dev);
        }

        fn list(&self, mountinfo: &str, swaps: &str) -> Vec<Disk> {
            list(&Sources {
                sys_block: &self.0.join("block"),
                udev_data: &self.0.join("udev"),
                mountinfo: mountinfo.into(),
                swaps: swaps.into(),
            })
            .unwrap()
        }
    }

    impl Drop for Machine {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn disks_come_with_what_is_on_them() {
        let m = Machine::new("list");
        m.disk("sda", "8:0", 40 << 30);
        m.disk("nvme0n1", "259:0", 500 << 30);
        for part in [1, 2, 10] {
            m.part(
                "nvme0n1",
                &format!("nvme0n1p{part}"),
                &format!("259:{part}"),
            );
        }
        m.put(
            "udev/b259:2",
            "I:1\nE:ID_FS_TYPE=ntfs\nE:ID_FS_LABEL=Windows\n",
        );
        m.put("udev/b259:0", "E:ID_SERIAL=S123\n");
        for other in ["loop0", "zram0", "dm-0", "sr0", "mmcblk0boot0"] {
            m.disk(other, "1:0", 40 << 30);
        }
        let disks = m.list("", "");
        let names: Vec<&str> = disks.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["nvme0n1", "sda"]);
        let nvme = &disks[0];
        assert!(nvme.usable);
        assert_eq!(nvme.model, "Made up");
        assert_eq!(nvme.id, format!("7:{}:S123", 500u64 << 30));
        let parts: Vec<&str> = nvme.partitions.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(parts, ["nvme0n1p1", "nvme0n1p2", "nvme0n1p10"]);
        assert_eq!(nvme.partitions[1].fs, "ntfs");
        assert_eq!(nvme.partitions[1].label, "Windows");
        assert_eq!((nvme.fs.as_str(), nvme.label.as_str()), ("", ""));
    }

    #[test]
    fn the_medium_is_known_also_when_nothing_is_mounted_from_it() {
        let m = Machine::new("medium");
        m.disk("sda", "8:0", 60 << 30);
        m.part("sda", "sda1", "8:1");
        m.disk("sdb", "8:16", 50 << 30);
        m.disk("sdc", "8:32", 40 << 30);
        let of = |label: &str| format!("E:ID_FS_TYPE=iso9660\nE:ID_FS_LABEL={label}\n");
        m.put("udev/b8:1", &of("SKYARCH_202612"));
        m.put("udev/b8:16", &of("SKYARCH_202612"));
        m.put("udev/b8:32", &of("OTHER_202612"));
        let disks = m.list("", "");
        for medium in &disks[..2] {
            assert_eq!(medium.why, "It is a medium to install skyarch from");
        }
        assert!(disks[2].usable, "any other stick can be erased");
        // Whoever changes the label has to change it here too.
        let profile = concat!(env!("CARGO_MANIFEST_DIR"), "/../../iso/profiledef.sh");
        let profile = fs::read_to_string(profile).unwrap();
        assert!(profile.contains("iso_label=\"SKYARCH_"), "{profile}");
    }

    #[test]
    fn a_disk_used_whole_isnt_shown_as_empty() {
        let m = Machine::new("whole");
        m.disk("sda", "8:0", 40 << 30);
        m.put("udev/b8:0", "E:ID_FS_TYPE=crypto_LUKS\n");
        m.disk("sdb", "8:16", 30 << 30);
        m.put("udev/b8:16", "E:ID_FS_TYPE=ext4\nE:ID_FS_LABEL=Photos\n");
        let disks = m.list("", "");
        assert_eq!(disks[0].fs, "crypto_LUKS");
        assert_eq!(
            (disks[1].fs.as_str(), disks[1].label.as_str()),
            ("ext4", "Photos")
        );
        assert!(disks.iter().all(|d| d.usable && d.partitions.is_empty()));
    }

    #[test]
    fn a_disk_that_is_needed_or_wont_do_isnt_usable() {
        let m = Machine::new("usable");
        for (name, dev) in [
            ("sda", "8:0"),
            ("sdb", "8:16"),
            ("sdc", "8:32"),
            ("sdd", "8:48"),
        ] {
            m.disk(name, dev, 40 << 30);
            m.part(name, &format!("{name}1"), &dev.replace(":", ":1"));
        }
        m.disk("sde", "8:64", 8 << 30);
        m.disk("sdf", "8:80", 40 << 30);
        m.put("block/sdf/ro", "1\n");
        m.disk("sdg", "8:96", 40 << 30);
        m.part("sdg", "sdg1", "8:97");
        m.put("block/sdg/sdg1/holders/dm-0", "");
        m.put("block/dm-0/dm/name", "root\n");
        m.disk("sdh", "8:112", 40 << 30);
        let mountinfo = "\
30 1 8:10 / /run/archiso/bootmnt ro,relatime shared:1 - iso9660 /dev/sda1 ro
31 1 0:40 /@ /home/x rw,relatime shared:2 - btrfs /dev/sdb1 rw,subvol=/@
32 1 8:32 / /media rw,relatime - vfat /dev/something rw
";
        let swaps = "Filename Type Size Used Priority\n/dev/sdd1 partition 1 0 -2\n";
        let why: HashMap<String, String> = m
            .list(mountinfo, swaps)
            .into_iter()
            .inspect(|d| assert_eq!(d.usable, d.why.is_empty()))
            .map(|d| (d.name, d.why))
            .collect();
        assert_eq!(why["sda"], "skyarch is running from it");
        for name in ["sdb", "sdc", "sdd", "sdg"] {
            assert_eq!(why[name], "It is in use", "{name}");
        }
        assert!(why["sde"].contains("too small"));
        assert!(why["sdf"].contains("written"));
        assert_eq!(why["sdh"], "");
        assert_eq!(volumes_on(&m.0.join("block"), "sdg"), ["root"]);
        assert!(volumes_on(&m.0.join("block"), "").is_empty());
    }

    #[test]
    fn the_others_are_everything_but_the_chosen_disk() {
        let m = Machine::new("others");
        for (disk, dev) in [("sda", "8:0"), ("sdb", "8:16"), ("nvme0n1", "259:0")] {
            m.disk(disk, dev, 40 << 30);
        }
        m.part("sda", "sda1", "8:1");
        m.part("sdb", "sdb1", "8:17");
        m.part("nvme0n1", "nvme0n1p1", "259:1");
        for other in ["loop0", "zram0", "dm-0", "md127"] {
            m.disk(other, "1:0", 40 << 30);
        }
        m.disk("nvme0c0n1", "259:9", 40 << 30);
        m.put("block/nvme0c0n1/hidden", "1\n");
        assert_eq!(m.list("", "").len(), 3, "one path to a disk isn't a disk");
        assert_eq!(node("cciss!c0d0p1"), Path::new("/dev/cciss/c0d0p1"));
        let has = others(&m.0.join("block"), "sdb", |_| true).unwrap();
        assert!(has.contains(&"nvme0c0n1".into()), "it can be opened");
        let mut names = others(&m.0.join("block"), "sdb", |_| false).unwrap();
        names.sort();
        assert_eq!(
            names,
            ["dm-0", "md127", "nvme0n1", "nvme0n1p1", "sda", "sda1"]
        );
    }

    #[test]
    fn mounts_are_undone_from_the_deepest_up() {
        let mountinfo = "\
30 1 0:40 /@ /mnt rw,relatime shared:1 - btrfs /dev/sda2 rw
31 30 8:1 / /mnt/boot rw - vfat /dev/sda1 rw
32 30 0:40 /@log /mnt/var/log rw - btrfs /dev/sda2 rw
33 30 0:5 / /mnt/dev rw - devtmpfs dev rw
34 33 0:6 / /mnt/dev/pts rw - devpts devpts rw
35 30 0:7 / /mnt/with\\040space rw - tmpfs x rw
36 30 0:8 / /mnt/dev rw - tmpfs y rw
37 1 0:9 / /mnt2 rw - tmpfs z rw
";
        let places = mounted_below(Path::new("/mnt"), mountinfo);
        let places: Vec<&str> = places.iter().filter_map(|p| p.to_str()).collect();
        assert_eq!(
            places,
            [
                "/mnt/dev/pts",
                "/mnt/var/log",
                "/mnt/dev",
                "/mnt/with space",
                "/mnt/dev",
                "/mnt/boot",
                "/mnt"
            ]
        );
    }

    #[test]
    fn what_is_mounted_is_told_by_disk() {
        let m = Machine::new("mounted");
        m.disk("sda", "8:0", 40 << 30);
        m.part("sda", "sda1", "8:1");
        m.disk("sdb", "8:16", 40 << 30);
        let disks = m.list("", "");
        let from = Sources {
            sys_block: &m.0.join("block"),
            udev_data: &m.0.join("udev"),
            mountinfo: "30 1 8:1 / /mnt/boot rw - vfat /dev/sda1 rw\n".into(),
            swaps: String::new(),
        };
        let disk = |name: &str| disks.iter().find(|d| d.name == name).unwrap();
        assert!(mounted_from(disk("sda"), "/mnt/boot", &from));
        assert!(!mounted_from(disk("sda"), "/mnt", &from));
        assert!(!mounted_from(disk("sdb"), "/mnt/boot", &from));
    }
}
