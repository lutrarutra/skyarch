//! Running `archinstall`: its configuration, its credentials, and what it says on the way.
//!
//! The formats were read in the source of 4.5. It reads a configuration (`--config`) and apart from
//! it the credentials (`--creds`), and with `--silent` asks nothing.

use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process};
use serde::Serialize;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::answers::Answers;
use crate::disks::{self, Disk, MIB};
use crate::job::{Reporter, Stage};
use crate::medium::Medium;
use crate::space::{self, BOOT, Made, SUBVOLUMES};
use crate::{container, finish, shown};

const PROGRAM: &str = "/usr/bin/archinstall";

/// The configuration, without any secret.
///
/// The disk gets a boot partition and one btrfs partition with the subvolumes `archinstall` itself
/// proposes, inside LUKS if asked. Everything else a skyarch system has comes with the package
/// skyarch-desktop.
///
/// Beside others the partitions are `made` already, with their file systems, and `archinstall` is told that they
/// exist (`existing`): it opens and mounts them, and formats nothing (4.5, lib/disk/filesystem.py). It writes the
/// drive's list again all the same, as it read it (`DeviceHandler.partition`: `disk.commit()`).
pub fn config(
    answers: &Answers,
    disk: &Disk,
    made: Option<&Made>,
    keymap: &str,
    vmware: bool,
) -> Value {
    let size = |bytes: u64| {
        json!({"value": bytes, "unit": "B",
               "sector_size": {"value": disk.sector, "unit": "B"}})
    };
    // The last MiB of a whole drive is the backup partition table's.
    let whole = (disk.size / MIB - 1) * MIB;
    let (status, boot, root) = match made {
        None => (
            "create",
            (MIB, BOOT, None),
            (MIB + BOOT, whole - MIB - BOOT, None),
        ),
        Some(made) => {
            let of = |entry: &crate::table::Entry| {
                let name = space::part_name(&disk.name, entry.number);
                (
                    entry.start * made.sector(),
                    entry.size * made.sector(),
                    Some(disks::node(&name)),
                )
            };
            ("existing", of(&made.boot), of(&made.root))
        }
    };
    let subvolumes = SUBVOLUMES.map(|(name, at)| json!({"name": name, "mountpoint": at}));
    // archinstall uses these ids only to find the partitions again within this file.
    const BOOT_ID: &str = "8d0c7f0e-6f0b-4b52-9d6e-6b2f0a4c1d01";
    const ROOT_ID: &str = "8d0c7f0e-6f0b-4b52-9d6e-6b2f0a4c1d02";

    let mut disk_config = json!({
        "config_type": "default_layout",
        "device_modifications": [{
            "device": disks::node(&disk.name),
            "wipe": made.is_none(),
            "partitions": [
                {
                    "obj_id": BOOT_ID, "status": status, "type": "primary",
                    "start": size(boot.0), "size": size(boot.1),
                    "fs_type": "fat32", "mountpoint": "/boot", "mount_options": [],
                    "flags": ["boot", "esp"], "btrfs": [], "dev_path": boot.2,
                },
                {
                    "obj_id": ROOT_ID, "status": status, "type": "primary",
                    "start": size(root.0), "size": size(root.1),
                    "fs_type": "btrfs", "mountpoint": null, "mount_options": ["compress=zstd"],
                    "flags": [], "dev_path": root.2, "btrfs": subvolumes,
                },
            ],
        }],
    });
    if answers.encrypt {
        disk_config["disk_encryption"] =
            json!({"encryption_type": "luks", "partitions": [ROOT_ID], "lvm_volumes": []});
    }

    let mut packages = vec!["skyarch-desktop", "skyarch-plymouth", "gnome-text-editor"];
    if vmware {
        packages.push("skyarch-hw-vmware");
    }
    json!({
        "disk_config": disk_config,
        "bootloader_config": {"bootloader": "Systemd-boot", "uki": false, "removable": false},
        "kernels": ["linux"],
        "swap": {"enabled": true, "algorithm": "zstd"},
        "hostname": answers.host,
        "locale_config": {
            "kb_layout": keymap, "sys_lang": answers.locale, "sys_enc": "UTF-8",
        },
        "timezone": answers.timezone,
        "ntp": true,
        "network_config": {"type": "nm"},
        "packages": packages,
    })
}

#[derive(Serialize)]
struct Credentials<'a> {
    users: [User<'a>; 1],
    #[serde(skip_serializing_if = "Option::is_none")]
    encryption_password: Option<&'a str>,
}

#[derive(Serialize)]
struct User<'a> {
    username: &'a str,
    enc_password: &'a str,
    sudo: bool,
    groups: [&'a str; 1],
}

/// The credentials: the password's hash, and the disk's passphrase as it is, since `cryptsetup`
/// needs it. Written straight into a buffer that is wiped, and large enough from the start: one that
/// grows leaves copies behind.
pub fn credentials(
    answers: &Answers,
    hash: &str,
    passphrase: &str,
) -> Result<Zeroizing<Vec<u8>>, String> {
    let all = Credentials {
        users: [User {
            username: &answers.user,
            enc_password: hash,
            sudo: true,
            // Administrators to polkit too.
            groups: ["wheel"],
        }],
        encryption_password: answers.encrypt.then_some(passphrase),
    };
    // JSON writes a byte as six at most (\u001f).
    const NAMES: usize = 256;
    let longest = NAMES + 6 * (answers.user.len() + hash.len() + passphrase.len());
    let mut json = Zeroizing::new(Vec::with_capacity(longest));
    serde_json::to_writer(&mut *json, &all).map_err(|e| e.to_string())?;
    Ok(json)
}

/// `archinstall`, which never outlives this, whatever way the install ends: nothing may still write to a
/// disk that is said to have failed, or that is released.
struct Running {
    child: Child,
    /// For its container; None in a test.
    medium: Option<Medium>,
}

impl Drop for Running {
    fn drop(&mut self) {
        // Does nothing if it has ended.
        let _ = self.child.kill();
        let _ = self.child.wait();
        // Twice: a systemd-nspawn that was just starting may register its container after the first.
        self.end_container();
        end_the_rest();
        self.end_container();
    }
}

impl Running {
    fn end_container(&self) {
        if let Some(Err(e)) = self.medium.map(container::end) {
            eprintln!("skyarch-installd: {e}");
        }
    }
}

/// Ends what `archinstall` started (pacman, say), which is in sessions of its own. systemd keeps them in
/// the service's group, and there is nothing else in it but this process. Its container isn't there.
fn end_the_rest() {
    let groups = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    let Some(list) = processes_of_the_service(&groups) else {
        return;
    };
    let own = std::process::id().cast_signed();
    for _ in 0..100 {
        let list = std::fs::read_to_string(&list).unwrap_or_default();
        let others: Vec<i32> = list
            .lines()
            .filter_map(|pid| pid.parse().ok())
            .filter(|pid| *pid != own)
            .collect();
        if others.is_empty() {
            return;
        }
        for pid in others.into_iter().filter_map(Pid::from_raw) {
            let _ = kill_process(pid, Signal::KILL);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    eprintln!("skyarch-installd: something archinstall started doesn't end");
}

/// The list of the service's processes, if this is the service: in any other group there are programs
/// that aren't ours to end.
fn processes_of_the_service(groups: &str) -> Option<PathBuf> {
    let group = groups.lines().find_map(|line| line.strip_prefix("0::/"))?;
    let ours = Path::new(group).file_name()? == "skyarch-installd.service";
    ours.then(|| Path::new("/sys/fs/cgroup").join(group).join("cgroup.procs"))
}

/// The keys of an encrypted partition that is replaced go before it does.
pub fn forget_keys(_: Medium, name: &str, fs: &str) {
    if fs == "crypto_LUKS" {
        // One with a damaged header has no keys left to erase.
        let mut erase = Command::new("cryptsetup");
        if let Err(e) = finish::run(erase.args(["--batch-mode", "erase"]).arg(disks::node(name))) {
            eprintln!("{name}: {e}");
        }
    }
}

/// Clears what the disk is known by, before `archinstall` looks at it: it would mount an old btrfs
/// partition, and one that can't be mounted would end the install. The keys of an encrypted one go
/// first, as `archinstall` does it with those it finds.
pub fn clear(medium: Medium, disk: &Disk) -> Result<(), String> {
    let whole = (&disk.name, &disk.fs);
    let parts = disk.partitions.iter().map(|part| (&part.name, &part.fs));
    let all: Vec<_> = parts.chain([whole]).collect();
    for (name, fs) in &all {
        forget_keys(medium, name, fs);
    }
    // The partitions, and last the table that names them.
    let mut wipe = Command::new("wipefs");
    finish::run(
        wipe.arg("--all")
            .args(all.iter().map(|(name, _)| disks::node(name))),
    )
    .map_err(|e| format!("{} can't be written to: {e}", disk.name))
}

/// What a line of `archinstall` says about how far it is.
fn stage(line: &str) -> Option<Stage> {
    if line.starts_with("Starting device modifications") {
        Some(Stage::Disk)
    } else if line.starts_with("Starting installation") {
        Some(Stage::Base)
    } else if line.starts_with("Installing packages:") && line.contains("skyarch-desktop") {
        Some(Stage::Desktop)
    } else if line.starts_with("Activating systemd-timesyncd") {
        Some(Stage::Settings)
    } else {
        None
    }
}

/// Runs it to the end. Its exit status says little (0 also when it did nothing), so the caller
/// checks the result. The credentials are wiped as soon as it has them.
///
/// `hide` are the names of the partitions it must not see, and the folder with what hides them (`shown.rs`).
pub fn run(
    medium: Medium,
    config: &Path,
    hide: Option<(&Path, &[String])>,
    credentials: Zeroizing<Vec<u8>>,
    reporter: &Reporter,
) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("archinstall: {e}");
    let stand_ins = crate::chroot::stand_in(config.parent().ok_or("no folder")?).map_err(failed)?;
    let (output, into) = std::io::pipe().map_err(failed)?;
    let mut command = Command::new(PROGRAM);
    if let Some((folder, names)) = hide {
        command
            .env("PATH", format!("{}:/usr/bin", folder.display()))
            .env(shown::HIDDEN, names.join(" "));
    }
    let child = command
        .arg("--config")
        .arg(config)
        // Its standard input, a pipe: read once, and nobody can read it again.
        .args(["--creds", "/dev/stdin", "--silent"])
        // The version is the medium's; the network was checked. The clock too, with an end to the
        // waiting, which archinstall's own has not.
        .args(["--skip-version-check", "--skip-wifi-check", "--skip-ntp"])
        .env("PYTHONUNBUFFERED", "1")
        .env("HOME", "/root")
        .env("TERM", "dumb")
        .env("PATH", format!("{}:/usr/bin", stand_ins.display()))
        // stage() reads what it says.
        .env("LANG", "C.UTF-8")
        .env_remove("LC_ALL")
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(into.try_clone().map_err(failed)?)
        .stderr(into)
        .spawn()
        .map_err(failed)?;
    let mut running = Running {
        child,
        medium: Some(medium),
    };
    let child = &mut running.child;
    let mut stdin = child.stdin.take().ok_or("archinstall has no stdin")?;
    // Smaller than a pipe holds, so this can't wait for archinstall. If it is gone already, its
    // output says why.
    let _ = stdin.write_all(&credentials);
    drop((stdin, credentials));

    let mut last = std::collections::VecDeque::new();
    follow(output, Duration::from_secs(5), |heard| match heard {
        Heard::Line(line) => {
            if let Some(stage) = stage(&line) {
                reporter.stage(stage);
            }
            // It says so with the last stage still to come.
            if !line.contains("You may reboot when ready") {
                reporter.line(&line);
            }
            last.push_back(line);
            if last.len() > 40 {
                last.pop_front();
            }
            true
        }
        // No limit: a slow mirror can take long, and stopping in the middle helps nobody.
        Heard::Nothing(time) => {
            if let Some(line) = silence(time) {
                reporter.line(&line);
            }
            // Something it started may keep the pipe open after it has ended.
            matches!(child.try_wait(), Ok(None))
        }
    })
    .map_err(failed)?;
    let status = child.wait().map_err(failed)?;
    if !status.success() {
        return Err(what_failed(last.make_contiguous()));
    }
    Ok(())
}

/// What to tell the person, from the last lines `archinstall` said. The window has the lines themselves under *Details*.
fn what_failed(last: &[String]) -> String {
    let says = |words: &[&str]| {
        last.iter()
            .any(|line| words.iter().any(|word| line.contains(word)))
    };
    let what = if says(&["Pacstrap failed", "Could not sync"]) {
        "The packages couldn't be downloaded or installed. Check the network and try again."
    } else if says(&["'bootctl'"]) {
        "The boot loader couldn't be put on the disk, so skyarch can't start from it."
    } else {
        "skyarch couldn't be installed."
    };
    // `device::cover_others`
    format!("{what} No other drive was changed. What the installer said is under Details.")
}

enum Heard {
    Line(String),
    /// Nothing for this long.
    Nothing(Duration),
}

/// Reads lines until the end, or until `heard` says to stop. Tells about silence at every `look`.
fn follow(
    mut output: impl Read + AsFd,
    look: Duration,
    mut heard: impl FnMut(Heard) -> bool,
) -> io::Result<()> {
    let timeout = Timespec::try_from(look).map_err(io::Error::other)?;
    let mut since = Instant::now();
    let mut rest = Vec::new();
    let mut part = vec![0; 8192];
    loop {
        let mut fds = [PollFd::new(&output, PollFlags::IN)];
        match poll(&mut fds, Some(&timeout)) {
            Ok(0) => {
                if !heard(Heard::Nothing(since.elapsed())) {
                    return Ok(());
                }
                continue;
            }
            Ok(_) => {}
            Err(Errno::INTR) => continue,
            Err(e) => return Err(e.into()),
        }
        let n = output.read(&mut part)?;
        since = Instant::now();
        rest.extend_from_slice(&part[..n]);
        // At the end, what has no newline is a line too.
        let whole = match n {
            0 => rest.len(),
            _ => rest
                .iter()
                .rposition(|b| *b == b'\n')
                .map_or(0, |at| at + 1),
        };
        for line in rest[..whole].split(|b| *b == b'\n') {
            let line = plain(&String::from_utf8_lossy(line));
            if !line.is_empty() && !heard(Heard::Line(line)) {
                return Ok(());
            }
        }
        rest.drain(..whole);
        if n == 0 {
            return Ok(());
        }
    }
}

/// What to say about a silence, looked at every 5 seconds: once a minute.
fn silence(time: Duration) -> Option<String> {
    let seconds = time.as_secs();
    let minutes = seconds / 60;
    let now = minutes > 0 && seconds % 60 < 5;
    now.then(|| match minutes {
        1 => "Nothing new from archinstall for a minute".into(),
        _ => format!("Nothing new from archinstall for {minutes} minutes"),
    })
}

/// A line without colours, and with only what a progress line says last.
fn plain(line: &str) -> String {
    let line = line.trim_end_matches('\r');
    let line = line.rsplit('\r').next().unwrap_or(line);
    let mut text = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // CSI: ESC [ … a final byte from @ to ~.
            if chars.next_if_eq(&'[').is_some() {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
        } else if !c.is_control() || c == '\t' {
            text.push(c);
        }
    }
    text.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::answers::tests::{answers, disk};

    fn bytes(size: &Value) -> u64 {
        assert_eq!(size["unit"], "B");
        size["value"].as_u64().unwrap()
    }

    /// The rules archinstall 4.5 checks (DiskLayoutConfiguration.parse_arg).
    #[test]
    fn partitions_are_aligned_and_leave_room_for_the_backup_table() {
        for size in [24 << 30, (500 << 30) + 512 * 77, 2_000_398_934_016] {
            let mut disk = disk();
            disk.size = size;
            let config = config(&answers(), &disk, None, "de", false);
            let device = &config["disk_config"]["device_modifications"][0];
            assert_eq!(device["device"], "/dev/nvme0n1");
            let mut end = MIB;
            for part in device["partitions"].as_array().unwrap() {
                let (start, size) = (bytes(&part["start"]), bytes(&part["size"]));
                assert_eq!(start, end, "no gap, no overlap");
                assert_eq!((start % MIB, size % MIB), (0, 0));
                end = start + size;
            }
            assert!(end <= size - MIB);
            assert!(end > size - 3 * MIB, "the rest of the disk is used");
        }
    }

    /// Nothing is created or wiped, and only our two partitions are named.
    #[test]
    fn beside_others_the_partitions_are_there_already() {
        let made = space::tests::made();
        let beside = config(&answers(), &disk(), Some(&made), "de", false);
        let device = &beside["disk_config"]["device_modifications"][0];
        assert_eq!(device["wipe"], false);
        let parts = device["partitions"].as_array().unwrap();
        assert_eq!(parts.len(), 2);
        for (part, (node, entry)) in parts.iter().zip([
            ("/dev/nvme0n1p5", &made.boot),
            ("/dev/nvme0n1p6", &made.root),
        ]) {
            assert_eq!(part["status"], "existing");
            assert_eq!(part["dev_path"], node);
            assert_eq!(bytes(&part["start"]), entry.start * 512);
            assert_eq!(bytes(&part["size"]), entry.size * 512);
        }
        // The rest is what a whole drive gets, encryption too.
        let whole = config(&answers(), &disk(), None, "de", false);
        assert_eq!(
            whole["disk_config"]["device_modifications"][0]["wipe"],
            true
        );
        for key in ["disk_encryption", "config_type"] {
            assert_eq!(beside["disk_config"][key], whole["disk_config"][key]);
        }
        let part = &whole["disk_config"]["device_modifications"][0]["partitions"][1];
        assert_eq!(
            (&part["btrfs"], &part["status"]),
            (&parts[1]["btrfs"], &json!("create"))
        );
        for key in ["packages", "bootloader_config", "kernels", "swap"] {
            assert_eq!(beside[key], whole[key]);
        }
    }

    #[test]
    fn no_secret_is_in_the_configuration() {
        let config = config(&answers(), &disk(), None, "de-latin1", false).to_string();
        for word in ["password", "passphrase", "ada", "creds"] {
            assert!(!config.contains(word), "{word}");
        }
        assert!(config.contains(r#""kb_layout":"de-latin1""#));
    }

    /// What archinstall 4.5 makes of `sys_lang` and `sys_enc` (Installer.set_locale): the line it switches on
    /// in locale.gen, with or without the suffix, and LANG.
    #[test]
    fn a_language_reaches_the_new_system_with_and_without_a_suffix() {
        let locale_gen = "#en_GB.UTF-8 UTF-8  \n#en_GB ISO-8859-1  \n#hi_IN UTF-8  \n\
                          #be_BY.UTF-8 UTF-8  \n#be_BY@latin UTF-8  \n";
        for (locale, line, lang) in [
            ("en_GB.UTF-8", "#en_GB.UTF-8 UTF-8", "en_GB.UTF-8"),
            // glibc's localedef makes hi_IN known as hi_IN.UTF-8 too.
            ("hi_IN", "#hi_IN UTF-8", "hi_IN.UTF-8"),
            ("be_BY@latin", "#be_BY@latin UTF-8", "be_BY.UTF-8@latin"),
        ] {
            let mut answers = answers();
            answers.locale = locale.into();
            let config = &config(&answers, &disk(), None, "us", false)["locale_config"];
            assert_eq!(config["sys_enc"], "UTF-8");
            let name = config["sys_lang"].as_str().unwrap();
            let (name, modifier) = match name.split_once('@') {
                Some((name, modifier)) => (name, format!("@{modifier}")),
                None => (name, String::new()),
            };
            let name = name.strip_suffix(".UTF-8").unwrap_or(name);
            let on = locale_gen.lines().map(str::trim_end).find(|line| {
                [".UTF-8", ""]
                    .iter()
                    .any(|suffix| *line == format!("#{name}{suffix}{modifier} UTF-8"))
            });
            assert_eq!(on, Some(line));
            assert_eq!(format!("{name}.UTF-8{modifier}"), lang);
        }
    }

    #[test]
    fn encryption_covers_the_system_partition_only() {
        let on = config(&answers(), &disk(), None, "us", false);
        let parts = &on["disk_config"]["device_modifications"][0]["partitions"];
        let encrypted = &on["disk_config"]["disk_encryption"]["partitions"];
        assert_eq!(encrypted, &json!([parts[1]["obj_id"]]));
        assert_eq!(
            parts[1]["btrfs"][0],
            json!({"name": "@", "mountpoint": "/"})
        );

        let mut open = answers();
        open.encrypt = false;
        let off = config(&open, &disk(), None, "us", false);
        assert!(off["disk_config"].get("disk_encryption").is_none());
        let creds = credentials(&open, "$y$x", "left over").unwrap();
        assert!(!String::from_utf8_lossy(&creds).contains("left over"));
        let creds = credentials(&answers(), "$y$x", "a \" b").unwrap();
        let creds: Value = serde_json::from_slice(&creds).unwrap();
        let expected = json!({
            "users": [{
                "username": "ada", "enc_password": "$y$x", "sudo": true, "groups": ["wheel"],
            }],
            "encryption_password": "a \" b",
        });
        assert_eq!(creds, expected);
    }

    #[test]
    fn the_credentials_never_move_to_a_larger_buffer() {
        for passphrase in ["", "short", &"\u{1}\"".repeat(2000)] {
            let user = "a".repeat(31);
            let mut answers = answers();
            answers.user = user.clone();
            let creds = credentials(&answers, "$y$x", passphrase).unwrap();
            let asked = 256 + 6 * (user.len() + 4 + passphrase.len());
            assert!(creds.len() <= asked);
            assert_eq!(creds.capacity(), asked);
        }
    }

    #[test]
    fn its_output_is_followed_through_silence() {
        let (reader, mut writer) = std::io::pipe().unwrap();
        let look = Duration::from_millis(20);
        let mut lines = Vec::new();
        let mut silent = 0;
        std::thread::scope(|scope| {
            scope.spawn(move || {
                writer.write_all(b"one\n\ntw").unwrap();
                std::thread::sleep(Duration::from_millis(100));
                writer.write_all(b"o\r\nthree").unwrap();
            });
            follow(reader, look, |heard| {
                match heard {
                    Heard::Line(line) => lines.push(line),
                    Heard::Nothing(_) => silent += 1,
                }
                true
            })
            .unwrap();
        });
        assert_eq!(lines, ["one", "two", "three"]);
        assert!(silent > 0);

        // archinstall is gone, but something it started has the pipe.
        let (reader, _writer) = std::io::pipe().unwrap();
        follow(reader, look, |_| false).unwrap();
    }

    #[test]
    fn it_never_outlives_the_install() {
        let start = || Running {
            child: Command::new("sleep").arg("600").spawn().unwrap(),
            medium: None,
        };
        let alive = |pid: u32| Path::new(&format!("/proc/{pid}")).exists();
        let early = start();
        let pid = early.child.id();
        assert!(alive(pid));
        drop(early);
        assert!(!alive(pid), "ended, and waited for");

        let pid = std::sync::atomic::AtomicU32::new(0);
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let running = start();
            pid.store(running.child.id(), std::sync::atomic::Ordering::Relaxed);
            panic!("made up, for the test");
        }));
        assert!(panicked.is_err());
        assert!(!alive(pid.into_inner()));
    }

    #[test]
    fn only_the_services_own_group_is_ended() {
        let list = processes_of_the_service;
        assert_eq!(
            list("0::/system.slice/skyarch-installd.service\n").unwrap(),
            Path::new("/sys/fs/cgroup/system.slice/skyarch-installd.service/cgroup.procs")
        );
        for other in [
            "",
            "0::/\n",
            "0::/user.slice/user-1000.slice/session-1.scope\n",
            "0::/system.slice/skyarch-installd.service/more\n",
            "0::/system.slice/not-skyarch-installd.service\n",
        ] {
            assert_eq!(list(other), None, "{other:?}");
        }
    }

    #[test]
    fn silence_is_mentioned_once_a_minute() {
        let said = |seconds| silence(Duration::from_secs(seconds));
        assert_eq!(said(55), None);
        assert!(said(60).unwrap().ends_with("a minute"));
        assert_eq!(said(65), None);
        assert!(said(183).unwrap().ends_with("3 minutes"));
    }

    #[test]
    fn vmware_gets_its_package() {
        let has = |vmware| {
            config(&answers(), &disk(), None, "us", vmware)["packages"]
                .as_array()
                .unwrap()
                .contains(&json!("skyarch-hw-vmware"))
        };
        assert!(has(true));
        assert!(!has(false));
    }

    /// Lines as archinstall 4.5 ends with them.
    #[test]
    fn a_failure_is_told_in_plain_words() {
        let told = |line: &str| {
            what_failed(&[
                line.into(),
                "Archinstall experienced the above error.".into(),
            ])
        };
        let boot = told(
            "archinstall.lib.exceptions.SysCallError: ['/usr/bin/arch-chroot', '-S', '/mnt', 'bootctl', \
             '--variables=no', 'install'] exited with abnormal exit code [203]: Running as unit",
        );
        assert!(boot.starts_with("The boot loader"), "{boot}");
        let packages =
            told("archinstall.lib.exceptions.RequirementError: Pacstrap failed. See /var/log");
        assert!(packages.contains("Check the network"), "{packages}");
        let other = told("KeyError: 'x'");
        assert!(other.starts_with("skyarch couldn't"), "{other}");
        for text in [boot, packages, other] {
            assert!(text.contains("No other drive was changed"));
            assert!(
                !text.contains("archinstall") && !text.contains('\n'),
                "{text}"
            );
        }
    }

    #[test]
    fn its_output_tells_the_stage() {
        assert_eq!(
            stage("Starting device modifications in "),
            Some(Stage::Disk)
        );
        assert_eq!(stage("Starting installation..."), Some(Stage::Base));
        assert_eq!(
            stage("Installing packages: ['skyarch-desktop', 'gnome-text-editor']"),
            Some(Stage::Desktop)
        );
        assert_eq!(stage("Installing packages: ['base']"), None);
        assert_eq!(plain("\u{1b}[1;32mStarting\u{1b}[0m it\r"), "Starting it");
        assert_eq!(plain("10%\r50%\r100%"), "100%");
    }
}
