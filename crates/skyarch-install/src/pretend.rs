//! Made-up disks and an install that does nothing, for building the window without a medium.

use std::time::Duration;

use crate::answers::Answers;
use crate::disks::{Disk, MIB, Partition};
use crate::job::{Reporter, Stage, Stopped};
use crate::space::{self, ESP, FILES, Place, REPAIR, RESERVED, Room};
use crate::table::{Entry, Table, Unread};

pub fn disks() -> Vec<Disk> {
    let disk = |name: &str, model: &str, size, why: &str| Disk {
        name: name.into(),
        id: format!("pretend:{size}:{name}"),
        model: model.into(),
        size,
        removable: name == "sdb",
        usable: why.is_empty(),
        why: why.into(),
        fs: String::new(),
        label: String::new(),
        partitions: Vec::new(),
        free: Room::default(),
        layout: String::new(),
        table: None,
        sector: 512,
        seq: 1,
    };
    let mut windows = disk("nvme0n1", "Made-up SSD 990", 2_000_398_934_016, "");
    partition(
        &mut windows,
        &[
            (100, ESP, "vfat", "SYSTEM"),
            (16, RESERVED, "", ""),
            (1_200_000, FILES, "ntfs", "Windows"),
            (300_000, FILES, "ntfs", "Photos"),
        ],
        // Windows keeps its repair files at the end.
        Some((700, REPAIR, "ntfs", "Recovery")),
    );
    // Used whole, without partitions: not an empty disk.
    let mut whole = disk("sdd", "Made-up backup disk", 1_000_204_886_016, "");
    whole.fs = "crypto_LUKS".into();
    let mut stick = disk(
        "sdb",
        "Made-up USB stick",
        30_752_636_928,
        "skyarch is running from it",
    );
    partition(
        &mut stick,
        &[(3072, FILES, "iso9660", "SKYARCH_202612")],
        None,
    );
    let mut all = vec![
        windows,
        whole,
        disk("sda", "Made-up empty disk", 500_107_862_016, ""),
        stick,
        disk(
            "sdc",
            "Made-up small disk",
            16_013_942_784,
            "It is too small: skyarch needs 24 GiB",
        ),
    ];
    for disk in all.iter_mut().filter(|disk| disk.usable) {
        let table = disk.table.take().ok_or(Unread::Missing);
        let labels = disk.partitions.clone();
        let top_folder = |name: &str| {
            let named = |label: &str| labels.iter().any(|p| p.name == name && p.label == label);
            let folder = if named("Windows") {
                "Windows"
            } else {
                "Pictures"
            };
            Ok(vec![folder.into()])
        };
        space::look_at(disk, table, top_folder, |_| Ok(true));
    }
    all
}

/// A partition's MiB, what it is for, its file system and label.
type Made<'a> = (u64, &'a str, &'a str, &'a str);

/// Partitions from the start of a made-up disk, and one at its end.
fn partition(disk: &mut Disk, parts: &[Made], last: Option<Made>) {
    let sectors = MIB / disk.sector;
    let end = disk.size / MIB - 1;
    let mut from = 1;
    let mut entries = Vec::new();
    for (part, is_last) in (parts.iter().map(|part| (*part, false))).chain(last.map(|p| (p, true)))
    {
        let (size, kind, fs, label) = part;
        let start = if is_last { end - size } else { from };
        let number = disk.partitions.len() as u32 + 1;
        entries.push(Entry {
            number,
            start: start * sectors,
            size: size * sectors,
            kind: kind.into(),
            uuid: format!("00000000-0000-0000-0000-{number:012}"),
            name: String::new(),
            attrs: String::new(),
        });
        disk.partitions.push(Partition {
            name: space::part_name(&disk.name, number),
            size: size * MIB,
            fs: fs.into(),
            label: label.into(),
            what: "",
            starts_windows: false,
            room: Room::default(),
            number,
            start: start * MIB,
        });
        from = start + size;
    }
    disk.table = Some(Table {
        first: 34,
        last: disk.size / disk.sector - 34,
        sector: disk.sector,
        room: 128,
        entries,
    });
}

/// Goes through the stages in about half a minute.
pub fn install(
    answers: &Answers,
    disk: &Disk,
    fail: bool,
    reporter: &Reporter,
) -> Result<(), Stopped> {
    let stages: [(Stage, u64, &[&str]); 6] = [
        (
            Stage::Checking,
            4,
            &["Waiting for the clock to be set from the network"],
        ),
        (
            Stage::Disk,
            3,
            &["Starting device modifications in 5...4...3...2...1"],
        ),
        (
            Stage::Base,
            8,
            &[
                "Starting installation...",
                "Installing packages: ['base', 'sudo', 'linux-firmware', 'mkinitcpio', 'linux']",
                "Setting up swap on zram",
            ],
        ),
        (
            Stage::Desktop,
            10,
            &[
                "Installing packages: ['skyarch-desktop', 'gnome-text-editor']",
                "downloading firefox...",
                "downloading ttc-iosevka...",
                "installing skyarch-desktop...",
            ],
        ),
        (
            Stage::Settings,
            3,
            &["Activating systemd-timesyncd for time synchronization"],
        ),
        (Stage::Finishing, 2, &["Copying the networks"]),
    ];
    for (stage, seconds, lines) in stages {
        if stage == Stage::Disk {
            reporter.commit()?;
        }
        reporter.stage(stage);
        // The test goes through it in a third of a second.
        let time = if cfg!(test) {
            Duration::from_millis(seconds * 10)
        } else {
            Duration::from_secs(seconds)
        };
        let each = time / u32::try_from(lines.len()).unwrap_or(1);
        for line in lines {
            reporter.line(line);
            reporter.pause(each)?;
        }
        if fail && stage == Stage::Desktop {
            return Err(Stopped::Failed(format!(
                "archinstall failed.\nerror: failed retrieving file 'firefox.pkg.tar.zst'\n\
                 (made up: nothing was written to {})",
                disk.name
            )));
        }
    }
    if answers.place != Place::Disk && disk.partitions.iter().any(|part| part.starts_windows) {
        reporter.progress.get().menu = vec!["Windows".into()];
    }
    Ok(())
}
