//! Made-up disks and an install that does nothing, for building the window without a medium.

use std::time::Duration;

use crate::disks::{Disk, Partition};
use crate::job::{Reporter, Stage, Stopped};

pub fn disks() -> Vec<Disk> {
    let part = |name: &str, size, fs: &str, label: &str| Partition {
        name: name.into(),
        size,
        fs: fs.into(),
        label: label.into(),
    };
    let disk = |name: &str, model: &str, size, why: &str, partitions| Disk {
        name: name.into(),
        id: format!("pretend:{size}:{name}"),
        model: model.into(),
        size,
        removable: name == "sdb",
        usable: why.is_empty(),
        why: why.into(),
        fs: String::new(),
        label: String::new(),
        partitions,
        sector: 512,
        seq: 1,
    };
    // Used whole, without partitions: not an empty disk.
    let mut whole = disk("sdd", "Made-up backup disk", 1_000_204_886_016, "", vec![]);
    whole.fs = "crypto_LUKS".into();
    vec![
        disk(
            "nvme0n1",
            "Made-up SSD 990",
            2_000_398_934_016,
            "",
            vec![
                part("nvme0n1p1", 272_629_760, "vfat", "SYSTEM"),
                part("nvme0n1p2", 1_999_286_304_768, "ntfs", "Windows"),
                part("nvme0n1p3", 838_860_800, "ntfs", "Recovery"),
            ],
        ),
        whole,
        disk("sda", "Made-up empty disk", 500_107_862_016, "", vec![]),
        disk(
            "sdb",
            "Made-up USB stick",
            30_752_636_928,
            "skyarch is running from it",
            vec![part("sdb1", 3_221_225_472, "iso9660", "SKYARCH_202612")],
        ),
        disk(
            "sdc",
            "Made-up small disk",
            16_013_942_784,
            "It is too small: skyarch needs 24 GiB",
            vec![],
        ),
    ]
}

/// Goes through the stages in about half a minute.
pub fn install(disk: &Disk, fail: bool, reporter: &Reporter) -> Result<(), Stopped> {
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
    Ok(())
}
