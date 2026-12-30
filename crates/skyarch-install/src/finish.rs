//! After `archinstall`: is the new system there, and what `archinstall` doesn't carry over.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use rustix::mount::{UnmountFlags, unmount};

use crate::answers::Answers;
use crate::container;
use crate::disks::{self, Disk, Sources};
use crate::firmware;
use crate::job::{Reporter, Stage, TARGET};
use crate::medium::Medium;
use crate::nvidia;
use crate::others;
use crate::space::Made;
use crate::table::Entry;

/// `made` are the partitions beside what else is on the drive; None on a whole one.
pub fn finish(
    answers: &Answers,
    disk: &Disk,
    made: Option<&Made>,
    reporter: &Reporter,
) -> Result<(), String> {
    reporter.stage(Stage::Finishing);
    let target = Path::new(TARGET);
    // archinstall's exit status is 0 also when it did nothing.
    if !disks::mounted_from(disk, &format!("{TARGET}/boot"), &Sources::system()) {
        return Err(format!(
            "archinstall ended without installing on {}",
            disk.name
        ));
    }
    if let Some(missing) = missing(target, &answers.user) {
        return Err(format!("The new system isn't complete: {missing}"));
    }
    let step = |what: &str, result: io::Result<()>| result.map_err(|e| format!("{what}: {e}"));
    step("The boot menu", finish_boot_entries(target, made))?;
    // Without it the system is whole all the same.
    if let Err(e) = nvidia::finish(target) {
        reporter.line(&format!("The way back from NVIDIA's driver: {e}"));
    }
    if let Some(made) = made {
        let starts_windows = |entry: &Entry| {
            (disk.partitions.iter()).any(|part| part.number == entry.number && part.starts_windows)
        };
        let systems = others::systems(
            Path::new(firmware::VARIABLES),
            made.neighbours(),
            starts_windows,
        );
        step(
            "The other systems in the boot menu",
            others::add(target, &systems),
        )?;
        reporter.progress.get().menu = systems.into_iter().map(|system| system.title).collect();
    }
    step("The keyboard layout", copy_keyboard(Path::new("/"), target))?;
    step("The networks", copy_networks(Path::new("/"), target))?;
    build_initramfs(target)
}

/// What a finished system has and this one lacks.
fn missing(target: &Path, user: &str) -> Option<&'static str> {
    let has_entry = |dir: &str, test: &dyn Fn(&str) -> bool| {
        fs::read_dir(target.join(dir)).is_ok_and(|entries| {
            entries
                .flatten()
                .any(|entry| entry.file_name().to_str().is_some_and(test))
        })
    };
    let has_line = |file: &str, test: &dyn Fn(&str) -> bool| {
        fs::read_to_string(target.join(file)).is_ok_and(|text| text.lines().any(test))
    };
    if !has_entry("var/lib/pacman/local", &|name| {
        name.starts_with("skyarch-desktop-")
    }) {
        Some("the package skyarch-desktop")
    } else if !has_line("etc/passwd", &|line| line.split(':').next() == Some(user)) {
        Some("the user")
    } else if !has_line("etc/shadow", &|line| {
        // Without a password (!, * or nothing) nobody could log in: root is locked too.
        let mut fields = line.split(':');
        fields.next() == Some(user) && fields.next().is_some_and(|hash| hash.starts_with('$'))
    }) {
        Some("the user's password")
    } else if !has_line("etc/fstab", &|line| {
        !line.starts_with('#') && line.split_whitespace().nth(1) == Some("/")
    }) {
        Some("the list of file systems (fstab)")
    } else if !has_entry("boot/loader/entries", &|name| name.ends_with(".conf")) {
        Some("the boot menu's entry")
    } else if !has_entry("boot", &|name| name.starts_with("initramfs-")) {
        Some("the initramfs")
    } else if !has_entry("boot/EFI/BOOT", &|name| {
        // What firmware starts that has forgotten its list.
        name.eq_ignore_ascii_case("BOOTX64.EFI")
    }) {
        Some("the start program")
    } else {
        None
    }
}

/// `archinstall` calls its boot entry "Arch Linux (linux)", which isn't this system's name. The start-up
/// picture is shown for "splash", and "quiet" keeps the kernel's lines from under it.
///
/// Beside others there is more: `archinstall` doesn't know the UUID of a partition it didn't make, and writes
/// "None". And systemd would take others' partitions into use by itself, such as a swap partition, in which another
/// Linux may be asleep (systemd-gpt-auto-generator(8)).
fn finish_boot_entries(target: &Path, made: Option<&Made>) -> io::Result<()> {
    for entry in fs::read_dir(target.join("boot/loader/entries"))? {
        let path = entry?.path();
        let text = fs::read_to_string(&path)?;
        let mut new = String::new();
        for line in text
            .replace("title\tArch Linux (", "title\tskyarch (")
            .lines()
        {
            new += line;
            if line.split_whitespace().next() == Some("options") {
                if let Some(made) = made {
                    new = new.replace("PARTUUID=None", &format!("PARTUUID={}", made.root.uuid));
                }
                let beside = made.map(|_| "systemd.gpt_auto=0");
                for word in ["quiet", "splash"].into_iter().chain(beside) {
                    if !line.split_whitespace().any(|is| is == word) {
                        new = new + " " + word;
                    }
                }
            }
            new.push('\n');
        }
        if new != text {
            fs::write(&path, new)?;
        }
    }
    Ok(())
}

/// Once more, after the layout is there: the passphrase is typed on the keyboard that the initramfs knows,
/// and `archinstall` built it with the console's keymap only.
fn build_initramfs(target: &Path) -> Result<(), String> {
    run(Command::new("arch-chroot")
        .arg(target)
        .args(["mkinitcpio", "-P"]))
    .map_err(|e| format!("The initramfs: {e}"))
}

/// The layout with its variant, as Hyprland reads it. `archinstall` writes the console's part of
/// vconsole.conf only.
fn copy_keyboard(live: &Path, target: &Path) -> io::Result<()> {
    let is_xkb = |line: &&str| line.starts_with("XKB");
    let from = fs::read_to_string(live.join("etc/vconsole.conf"))?;
    let path = target.join("etc/vconsole.conf");
    let old = fs::read_to_string(&path)?;
    let mut new: Vec<&str> = old.lines().filter(|line| !is_xkb(line)).collect();
    new.extend(from.lines().filter(is_xkb));
    fs::write(path, new.join("\n") + "\n")
}

/// NetworkManager's connections made on the medium, with their passwords: readable by root only,
/// as it keeps them.
fn copy_networks(live: &Path, target: &Path) -> io::Result<()> {
    const DIR: &str = "etc/NetworkManager/system-connections";
    let entries = match fs::read_dir(live.join(DIR)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(target.join(DIR))?;
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let content = zeroize::Zeroizing::new(fs::read(entry.path())?);
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(target.join(DIR).join(entry.file_name()))?
            .write_all(&content)?;
    }
    Ok(())
}

/// The file in the service's folder in /run that names the disk while an install may have it open.
const OPEN: &str = "disk";

/// Notes that the disk is being installed on, for [`close_after`]: its name, and the kernel's number for
/// it, since the name can be another disk's by then. Written aside first, so it is whole or not there.
pub fn note(run: &Path, disk: &Disk) -> io::Result<()> {
    let aside = run.join("disk.new");
    fs::write(&aside, format!("{}\n{}\n", disk.name, disk.seq))?;
    fs::rename(aside, run.join(OPEN))
}

/// Unmounts everything of the new system and closes the disk's encryption, which `archinstall` leaves
/// open. Only for the install's thread, whose mounts are its own (`device::own_mounts`).
pub fn release(_: Medium, run: &Path, disk: &Disk) -> Result<(), String> {
    let mut left = Vec::new();
    for place in disks::mounted_below(Path::new(TARGET), &Sources::system().mountinfo) {
        let done = patiently(|| {
            unmount(&place, UnmountFlags::NOFOLLOW)
                .map_err(|e| format!("{} can't be unmounted: {e}", place.display()))
        });
        left.extend(done.err());
    }
    left.extend(close(&disk.name).err());
    if left.is_empty() {
        forget(run)
    } else {
        Err(left.join("; "))
    }
}

/// Closes the encryption after the service stopped in the middle of an install (`ExecStopPost=`). The
/// install's mounts went with its last process, so what is mounted at /mnt now is somebody else's.
pub fn close_after(medium: Medium, run: &Path) -> Result<(), String> {
    close_noted(run, Path::new("/sys/block"), |disk| {
        // systemd ended what was in the service's group; the container has mounts of the disk too.
        if let Err(e) = container::end(medium) {
            eprintln!("skyarch-installd: {e}");
        }
        close(disk)
    })
}

fn close_noted(
    run: &Path,
    sys_block: &Path,
    close: impl FnOnce(&str) -> Result<(), String>,
) -> Result<(), String> {
    let note = match fs::read_to_string(run.join(OPEN)) {
        Ok(note) => note,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("{}: {e}", run.display())),
    };
    let mut lines = note.lines();
    let name = lines.next().unwrap_or_default();
    let seq = lines.next().and_then(|seq| seq.parse().ok()).unwrap_or(0);
    // Without a name it would be every disk's volumes, and with a path another place's.
    if name.is_empty() || name.starts_with('.') || name.contains('/') || seq == 0 {
        return Err(format!("the note of the open disk isn't one: {note:?}"));
    }
    if disks::seq(sys_block, name) == Some(seq) {
        close(name)?;
    } else {
        eprintln!("skyarch-installd: {name} is gone or another disk now, so nothing is closed");
    }
    forget(run)
}

fn close(disk: &str) -> Result<(), String> {
    let mut left = Vec::new();
    for volume in disks::volumes_on(Path::new("/sys/block"), disk) {
        let closed = patiently(|| run(Command::new("cryptsetup").args(["close", &volume])));
        left.extend(closed.err());
    }
    if left.is_empty() {
        Ok(())
    } else {
        Err(left.join("; "))
    }
}

fn forget(run: &Path) -> Result<(), String> {
    match fs::remove_file(run.join(OPEN)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(format!("{}: {e}", run.display())),
        _ => Ok(()),
    }
}

/// Tries for some seconds: what looks at a new volume or file system (udev) has it open for a moment.
pub fn patiently(mut step: impl FnMut() -> Result<(), String>) -> Result<(), String> {
    for _ in 0..10 {
        if step().is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(if cfg!(test) { 1 } else { 500 }));
    }
    step()
}

pub fn run(command: &mut Command) -> Result<(), String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let output = command.output().map_err(|e| format!("{name}: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    Err(format!("{name}: {}", error.trim()))
}

/// The same, with something to read: a passphrase, which is in no argument and no file.
pub fn run_with(command: &mut Command, input: &[u8]) -> Result<(), String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let failed = |e: io::Error| format!("{name}: {e}");
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    if let Some(mut stdin) = child.stdin.take() {
        // If it is gone already, its output says why.
        let _ = stdin.write_all(input);
    }
    let output = child.wait_with_output().map_err(failed)?;
    if output.status.success() {
        return Ok(());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    Err(format!("{name}: {}", error.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Dir {
            let dir =
                std::env::temp_dir().join(format!("skyarch-finish-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Dir(dir)
        }

        fn put(&self, path: &str, content: &str) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }

        fn get(&self, path: &str) -> String {
            fs::read_to_string(self.0.join(path)).unwrap()
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_incomplete_system_is_noticed() {
        let dir = Dir::new("missing");
        let steps = [
            (
                "var/lib/pacman/local/skyarch-desktop-1-1/desc",
                "",
                "skyarch-desktop",
            ),
            ("etc/passwd", "root:x:0:0\nada:x:1000:1000\n", "user"),
            (
                "etc/shadow",
                "root:$y$x:1::::::\nada:$y$x:1::::::\n",
                "password",
            ),
            ("etc/fstab", "# / x\nUUID=1 / btrfs rw 0 0\n", "fstab"),
            ("boot/loader/entries/a_linux.conf", "", "entry"),
            ("boot/initramfs-linux.img", "", "initramfs"),
            ("boot/EFI/BOOT/BOOTX64.EFI", "", "start program"),
        ];
        for (path, content, lacks) in steps {
            let missing = missing(&dir.0, "ada").unwrap();
            assert!(missing.contains(lacks), "{missing} / {lacks}");
            dir.put(path, content);
        }
        assert_eq!(missing(&dir.0, "ada"), None);
        assert_eq!(missing(&dir.0, "ad"), Some("the user"));
        for locked in ["!", "*", "", "!$y$x"] {
            dir.put(
                "etc/shadow",
                &format!("root:$y$x:1\nada:{locked}:1::::::\n"),
            );
            assert_eq!(missing(&dir.0, "ada"), Some("the user's password"));
        }
    }

    #[test]
    fn a_stopped_install_closes_the_disk_it_was_on_and_no_other() {
        let run = Dir::new("note");
        run.put("sys/sda/diskseq", "7\n");
        let closed = std::cell::RefCell::new(Vec::new());
        let after = || {
            close_noted(&run.0, &run.0.join("sys"), |disk| {
                closed.borrow_mut().push(disk.to_owned());
                Ok(())
            })
        };
        assert_eq!(after(), Ok(()), "nothing was begun");
        let mut disk = crate::answers::tests::disk();
        disk.name = "sda".into();
        disk.seq = 7;
        note(&run.0, &disk).unwrap();
        assert_eq!(after(), Ok(()));
        assert!(!run.0.join(OPEN).exists(), "only once");
        assert_eq!(closed.borrow_mut().drain(..).collect::<Vec<_>>(), ["sda"]);

        disk.seq = 6; // pulled out, and another one got the name
        note(&run.0, &disk).unwrap();
        assert_eq!(after(), Ok(()));
        for bad in [
            "",
            "\n7\n",
            "sda",
            "sda\n",
            "sda\nx\n",
            "sda\n0\n",
            "../sda\n7\n",
            ".\n7\n",
        ] {
            run.put(OPEN, bad);
            assert!(after().is_err(), "{bad:?}");
        }
        assert!(closed.borrow().is_empty());
    }

    #[test]
    fn what_is_busy_for_a_moment_is_tried_again() {
        let mut tries = 0;
        let busy_at_first = patiently(|| {
            tries += 1;
            if tries < 3 {
                Err("busy".into())
            } else {
                Ok(())
            }
        });
        assert_eq!(busy_at_first, Ok(()));
        assert_eq!(patiently(|| Err("busy".into())), Err("busy".into()));
    }

    #[test]
    fn what_archinstall_leaves_out_is_carried_over() {
        let (live, target) = (Dir::new("live"), Dir::new("target"));
        live.put(
            "etc/vconsole.conf",
            "KEYMAP=de\nXKBLAYOUT=de\nXKBVARIANT=nodeadkeys\n",
        );
        target.put(
            "etc/vconsole.conf",
            "KEYMAP=de\nFONT=default8x16\nXKBLAYOUT=us\n",
        );
        copy_keyboard(&live.0, &target.0).unwrap();
        assert_eq!(
            target.get("etc/vconsole.conf"),
            "KEYMAP=de\nFONT=default8x16\nXKBLAYOUT=de\nXKBVARIANT=nodeadkeys\n"
        );

        let home = "etc/NetworkManager/system-connections/home.nmconnection";
        copy_networks(&live.0, &target.0).unwrap(); // none made
        live.put(home, "psk=secret");
        copy_networks(&live.0, &target.0).unwrap();
        assert_eq!(target.get(home), "psk=secret");
        let mode = fs::metadata(target.0.join(home))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);

        let entry = "boot/loader/entries/2026_linux.conf";
        target.put(entry, "title\tArch Linux (linux)\noptions root=UUID=1 rw\n");
        // Twice changes nothing more.
        for _ in 0..2 {
            finish_boot_entries(&target.0, None).unwrap();
            assert_eq!(
                target.get(entry),
                "title\tskyarch (linux)\noptions root=UUID=1 rw quiet splash\n"
            );
        }

        // Beside others: the partition archinstall didn't make, and theirs aren't taken into use.
        target.put(
            entry,
            "options cryptdevice=PARTUUID=None:root root=/dev/mapper/root rw\n",
        );
        let made = crate::space::tests::made();
        for _ in 0..2 {
            finish_boot_entries(&target.0, Some(&made)).unwrap();
            assert_eq!(
                target.get(entry),
                format!(
                    "options cryptdevice=PARTUUID={}:root root=/dev/mapper/root rw quiet splash \
                     systemd.gpt_auto=0\n",
                    made.root.uuid
                )
            );
        }
    }
}
