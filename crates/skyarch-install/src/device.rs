//! Making sure that the disk that was chosen is the one that is erased, and the only one touched.

// One ioctl that has no wrapper anywhere, and unshare(2): the two calls below, and nothing else.
#![allow(unsafe_code)]

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use rustix::io::Errno;
use rustix::ioctl::{Getter, ioctl, opcode};
use rustix::mount::{MountPropagationFlags, mount_bind, mount_change};
use rustix::thread::{UnshareFlags, unshare_unsafe};

use crate::disks::{self, Disk};

/// The chosen disk, open for reading.
///
/// **While this exists, no other disk can get its name.** A disk that is pulled out loses its node in
/// `/dev`, but the kernel gives its number back only once nobody has it open any more: the drivers
/// do that in the last step of the disk's release (`disk_release` → `free_disk`: sd, virtio-blk,
/// mmc, nvme with its namespace and controller). So `/dev/sdb` is this disk or nothing.
#[derive(Debug)]
pub struct Held(#[expect(dead_code, reason = "open is all it has to be")] File);

/// Opens the disk under its name, and checks that it is the one that was chosen and that nobody uses
/// it.
pub fn hold(disk: &Disk) -> Result<Held, String> {
    hold_at(&disks::node(&disk.name), disk)
}

fn hold_at(node: &Path, disk: &Disk) -> Result<Held, String> {
    let name = &disk.name;
    // Not O_EXCL: archinstall's tools want to be the only ones that have it.
    let file = File::open(node).map_err(|e| format!("{name} can't be opened: {e}"))?;
    let number = number(&file).map_err(|e| format!("{name} isn't a disk: {e}"))?;
    if number != disk.seq {
        return Err(format!("{name} is another disk now than the one you chose"));
    }
    // For a moment as the only one. The kernel refuses it when the disk or a part of it is mounted or
    // in a volume, also where the list of mounts doesn't show it.
    let alone = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_EXCL)
        .open(node);
    match alone {
        Ok(_) => Ok(Held(file)),
        Err(e) if e.kind() == io::ErrorKind::ResourceBusy => Err(format!("{name} is in use")),
        Err(e) => Err(format!("{name} can't be opened: {e}")),
    }
}

/// The number the kernel gave the disk when it appeared (`diskseq`), never given twice.
fn number(disk: &File) -> Result<u64, Errno> {
    // linux/fs.h: #define BLKGETDISKSEQ _IOR(0x12,128,__u64)
    const BLKGETDISKSEQ: rustix::ioctl::Opcode = opcode::read::<u64>(0x12, 128);
    // SAFETY: the opcode is the one of linux/fs.h, and the kernel writes a u64 for it.
    unsafe { ioctl(disk, Getter::<BLKGETDISKSEQ, u64>::new()) }
}

/// systemd's block device that nothing is behind, made at every start for `InaccessiblePaths=`.
const NOTHING: &str = "/run/systemd/inaccessible/blk";

/// Gives this thread, and the programs it starts, mounts of their own: what they mount nobody else
/// sees, and it is gone when the last of them ends. What others mount still arrives.
pub fn own_mounts() -> io::Result<()> {
    // SAFETY: unsafe only for the table of open files, which stays shared.
    unsafe { unshare_unsafe(UnshareFlags::NEWNS) }?;
    let from_others_only = MountPropagationFlags::DOWNSTREAM | MountPropagationFlags::REC;
    Ok(mount_change("/", from_others_only)?)
}

/// Covers every other disk for this thread and the programs it starts: they can't open it.
///
/// `archinstall` looks at every disk when it starts, and mounts each btrfs partition it finds to list its
/// subvolumes, for writing. That changes the disk, which a system hibernated on it doesn't survive, and one
/// that can't be mounted ends the install. `systemd` covers paths for a service in the same way.
/// Needs [`own_mounts`].
pub fn cover_others(disk: &Disk) -> Result<(), String> {
    // A node that can't be asked about counts as one.
    let has_node = |name: &str| disks::node(name).try_exists().unwrap_or(true);
    let others = disks::others(Path::new("/sys/block"), &disk.name, has_node)
        .map_err(|e| format!("Reading the disks: {e}"))?;
    for name in others {
        cover(&[disks::node(&name)], Path::new(NOTHING))
            .map_err(|e| pulled(&name, Path::new("/sys/class/block")).unwrap_or(e))?;
    }
    Ok(())
}

/// Covers partitions of the chosen disk itself: those of others beside ours.
pub fn cover_parts(names: &[String]) -> Result<(), String> {
    let nodes: Vec<PathBuf> = names.iter().map(|name| disks::node(name)).collect();
    cover(&nodes, Path::new(NOTHING))
}

/// What to say when the disk isn't there any more.
fn pulled(name: &str, known: &Path) -> Option<String> {
    let gone = !known.join(name).exists();
    gone.then(|| format!("The disk {name} was taken out just now. Nothing was touched: try again"))
}

fn cover(nodes: &[PathBuf], with: &Path) -> Result<(), String> {
    for node in nodes {
        let failed = |e| format!("{} can't be kept out of it: {e}", node.display());
        // This fails without a node too: then nobody knows by what name the disk can be opened.
        mount_bind(with, node).map_err(|e| failed(e.into()))?;
        if File::open(node).is_ok() {
            return Err(failed(io::Error::other("it still opens")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::answers::tests::disk;
    use std::process::Command;

    const INNER: &str = "device::tests::covering_from_inside";

    /// In a user namespace, where mounting needs no root, with files in place of disks: the test runs
    /// itself again in there.
    #[test]
    fn covered_nodes_open_for_nobody_inside_and_everybody_outside() {
        let inside = |program: &str, args: &[&str]| {
            Command::new("unshare")
                .args(["--user", "--map-root-user", "--mount", program])
                .args(args)
                .output()
        };
        if !inside("true", &[]).is_ok_and(|out| out.status.success()) {
            eprintln!("skipped: no user namespaces here");
            return;
        }
        let this = std::env::current_exe().unwrap();
        let out = inside(this.to_str().unwrap(), &["--ignored", "--exact", INNER]).unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && text.contains("1 passed"), "{text}");
    }

    #[test]
    #[ignore = "run by the one above"]
    fn covering_from_inside() {
        let dir = std::env::temp_dir().join(format!("skyarch-cover-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let node = |name: &str| dir.join(name);
        for name in ["ours", "other", "other1"] {
            std::fs::write(node(name), "x").unwrap();
        }
        // A socket can't be opened, not even by root, like the block device in its place.
        let _nothing = std::os::unix::net::UnixListener::bind(node("nothing")).unwrap();
        std::thread::scope(|scope| {
            let thread = scope.spawn(|| {
                own_mounts().unwrap();
                cover(&[node("other"), node("other1")], &node("nothing")).unwrap();
                assert!(cover(&[node("without a node")], &node("nothing")).is_err());
                assert!(File::open(node("ours")).is_ok());
                let program = |name: &str| Command::new("cat").arg(node(name)).output().unwrap();
                assert!(program("ours").status.success());
                for name in ["other", "other1"] {
                    assert!(File::open(node(name)).is_err());
                    assert!(!program(name).status.success(), "a program neither");
                }
                assert!(cover(&[node("ours")], &node("other2")).is_err());
                std::fs::write(node("open"), "x").unwrap();
                let error = cover(&[node("ours")], &node("open")).unwrap_err();
                assert!(error.contains("still opens"), "{error}");
            });
            thread.join().unwrap();
        });
        assert!(File::open(node("other")).is_ok(), "only that thread");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_disk_taken_out_meanwhile_is_called_that() {
        assert_eq!(pulled("", Path::new("/")), None);
        let why = pulled("no such disk", Path::new("/sys/class/block")).unwrap();
        assert!(why.contains("taken out"), "{why}");
    }

    /// The part that needs a disk is on the list for the virtual machine (docs/installing.md).
    #[test]
    fn what_isnt_the_disk_isnt_held() {
        let error = hold_at(Path::new("/dev/null"), &disk()).unwrap_err();
        assert!(error.contains("isn't a disk"), "{error}");
        let error = hold_at(Path::new("/dev/no such disk"), &disk()).unwrap_err();
        assert!(error.contains("can't be opened"), "{error}");
        let opcode: rustix::ioctl::Opcode = opcode::read::<u64>(0x12, 128);
        assert_eq!(u64::from(opcode), 0x8008_1280);
    }
}
