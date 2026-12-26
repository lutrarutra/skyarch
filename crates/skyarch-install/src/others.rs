//! The other systems in skyarch's start menu.
//!
//! systemd-boot finds Windows only on the partition it was started from itself, and skyarch has one of its own
//! (`space.rs`). Its `efi-next-boot` line (263) looks there only, too. So an entry starts skyarch's own kernel
//! with one more word, and a hook in the initramfs has the firmware start the other system next, before any
//! passphrase is asked for (config/installer/start/hook). Windows is then started by the firmware as ever, and
//! doesn't miss the state its BitLocker key is bound to, as it would when another start program calls it.

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crate::space::ESP;
use crate::table::Entry;

/// A system the firmware can start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct System {
    title: String,
    /// The partition's UUID, and the file on it that starts the system.
    uuid: String,
    file: String,
}

const WINDOWS: &str = "/EFI/Microsoft/Boot/bootmgfw.efi";

/// The systems on these partitions, as the firmware lists them in `variables`.
pub fn systems<'a>(
    variables: &Path,
    neighbours: impl Iterator<Item = &'a Entry>,
    has_windows: bool,
) -> Vec<System> {
    let neighbours: Vec<&Entry> = neighbours.collect();
    let mut names: Vec<_> = fs::read_dir(variables)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|file| is_boot_option(&file.file_name().to_string_lossy()))
        .map(|file| file.path())
        .collect();
    names.sort();
    let mut systems: Vec<System> = Vec::new();
    for system in names
        .iter()
        .filter_map(|path| option(&fs::read(path).ok()?))
    {
        let is_here = neighbours.iter().any(|entry| entry.uuid == system.uuid);
        let is_new = (systems.iter()).all(|s| (&s.uuid, &s.file) != (&system.uuid, &system.file));
        if is_here && is_new {
            systems.push(system);
        }
    }
    // Some firmware forgets what it can start.
    if has_windows && !systems.iter().any(|system| system.title == "Windows") {
        let start = neighbours.iter().find(|entry| entry.kind == ESP);
        systems.extend(start.map(|entry| System {
            title: "Windows".into(),
            uuid: entry.uuid.clone(),
            file: WINDOWS.into(),
        }));
    }
    systems
}

/// `Boot0001-8be4df61-93ca-11d2-aa0d-00e098032b8c`.
fn is_boot_option(name: &str) -> bool {
    let number = name
        .strip_prefix("Boot")
        .and_then(|rest| rest.strip_suffix("-8be4df61-93ca-11d2-aa0d-00e098032b8c"));
    number.is_some_and(|n| n.len() == 4 && n.chars().all(|c| c.is_ascii_hexdigit()))
}

/// A boot option of the firmware (UEFI 2.10, 3.1.3 `EFI_LOAD_OPTION`) that starts a file on a partition. After
/// the 4 bytes with the variable's attributes that efivarfs puts before each.
fn option(bytes: &[u8]) -> Option<System> {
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
    let file = file?;
    // It goes onto the kernel's line.
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "/._-".contains(c);
    if !is_active || !file.starts_with('/') || !file.chars().all(is_plain) {
        return None;
    }
    let title = if file.eq_ignore_ascii_case(WINDOWS) {
        "Windows".into()
    } else {
        let title: String = title.chars().filter(|c| !c.is_control()).take(60).collect();
        if title.trim().is_empty() {
            "Other system".into()
        } else {
            title.trim().to_owned()
        }
    };
    Some(System {
        title,
        uuid: uuid?,
        file,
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

/// Puts them into the new system's start menu, and the hook that starts them into its initramfs, which has to be
/// built after this.
pub fn add(target: &Path, systems: &[System]) -> io::Result<()> {
    let boot = target.join("boot");
    if systems.is_empty() {
        return Ok(());
    }
    // Takes the kernel and its initramfs from skyarch's own entry.
    let own = fs::read_dir(boot.join("loader/entries"))?
        .flatten()
        .find_map(|entry| fs::read_to_string(entry.path()).ok())
        .ok_or_else(|| io::Error::other("skyarch's own entry isn't there"))?;
    let files: String = own
        .lines()
        .filter(|line| matches!(line.split_whitespace().next(), Some("linux" | "initrd")))
        .map(|line| format!("{line}\n"))
        .collect();
    for (n, system) in systems.iter().enumerate() {
        // systemd-boot lists later names first, and skyarch's begins with the year.
        let entry = boot.join(format!("loader/entries/00-other-{}.conf", n + 1));
        fs::write(
            entry,
            format!(
                "# Has the firmware start another system of this computer next, and restarts.\n\
                 title\t{}\n{files}options\tquiet skyarch.start={}:{}\n",
                system.title, system.uuid, system.file
            ),
        )?;
    }
    for (path, content, mode) in [
        (
            "etc/initcpio/hooks/skyarch-start",
            include_str!("../../../config/installer/start/hook"),
            0o644,
        ),
        (
            "etc/initcpio/install/skyarch-start",
            include_str!("../../../config/installer/start/install"),
            0o644,
        ),
        (
            "etc/mkinitcpio.conf.d/skyarch-start.conf",
            include_str!("../../../config/installer/start/mkinitcpio.conf"),
            0o644,
        ),
    ] {
        let path = target.join(path);
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::write(&path, content)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(mode))?;
    }
    // bootctl's 3 seconds are short for a choice.
    let conf = boot.join("loader/loader.conf");
    let text = fs::read_to_string(&conf)?;
    let is_timeout = |line: &&str| line.trim_start_matches('#').starts_with("timeout");
    let mut lines: Vec<&str> = text.lines().filter(|line| !is_timeout(line)).collect();
    lines.push("timeout 5");
    fs::write(conf, lines.join("\n") + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    const GLOBAL: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";

    fn wide(text: &str) -> Vec<u8> {
        (text.encode_utf16().chain([0]))
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    /// As firmware stores it; the partition's UUID is all `digit`.
    fn stored(title: &str, digit: u8, file: &str) -> Vec<u8> {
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

    fn entry(digit: char, kind: &str) -> Entry {
        let x = |n| digit.to_string().repeat(n);
        Entry {
            number: 1,
            start: 0,
            size: 0,
            kind: kind.into(),
            uuid: format!("{}-{}-{}-{}-{}", x(8), x(4), x(4), x(4), x(12)),
            name: String::new(),
            attrs: String::new(),
        }
    }

    struct Dir(PathBuf);

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn dir(name: &str) -> Dir {
        let dir =
            std::env::temp_dir().join(format!("skyarch-others-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    #[test]
    fn the_firmwares_systems_on_the_drive_are_found() {
        let dir = dir("firmware");
        let put = |number: &str, bytes: &[u8]| {
            fs::write(dir.0.join(format!("Boot{number}-{GLOBAL}")), bytes).unwrap();
        };
        put(
            "0000",
            &stored(
                "Windows Boot Manager",
                1,
                r"\EFI\MICROSOFT\BOOT\BOOTMGFW.EFI",
            ),
        );
        put("0001", &stored("Fedora", 2, r"\EFI\fedora\shimx64.efi"));
        put(
            "0002",
            &stored("Fedora again", 2, r"\EFI\fedora\shimx64.efi"),
        );
        put(
            "0003",
            &stored("An old skyarch", 9, r"\EFI\systemd\systemd-bootx64.efi"),
        );
        put("0004", &stored("With words", 2, r"\EFI\a b x=y\boot.efi"));
        put("0005", &stored("Cut", 2, r"\EFI\cut.efi")[..60]);
        put("Order", &[7, 0, 0, 0, 0, 0]);
        let parts = [entry('1', ESP), entry('2', ESP)];
        let found = systems(&dir.0, parts.iter(), true);
        let titles: Vec<&str> = found.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["Windows", "Fedora"]);
        assert_eq!(found[0].uuid, "11111111-1111-1111-1111-111111111111");
        assert_eq!(found[1].file, "/EFI/fedora/shimx64.efi");

        // The firmware knows nothing: Windows is where it always is.
        let forgot = systems(Path::new("/no such folder"), parts.iter(), true);
        assert_eq!(forgot.len(), 1);
        assert_eq!(forgot[0].file, WINDOWS);
        assert!(systems(Path::new("/no such folder"), parts.iter(), false).is_empty());
    }

    #[test]
    fn the_menu_gets_an_entry_for_each() {
        let target = dir("menu");
        let put = |path: &str, text: &str| {
            let path = target.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        put(
            "boot/loader/entries/2026-12-26_20-00-00_linux.conf",
            "title\tskyarch (linux)\nlinux\t/vmlinuz-linux\ninitrd\t/initramfs-linux.img\noptions root=x splash\n",
        );
        put(
            "boot/loader/loader.conf",
            "default 2026-12-26_20-00-00_linux.conf\ntimeout 3\n#console-mode keep\n",
        );
        let windows = System {
            title: "Windows".into(),
            uuid: "1-2".into(),
            file: WINDOWS.into(),
        };
        add(&target.0, &[windows]).unwrap();
        let read = |path: &str| fs::read_to_string(target.0.join(path)).unwrap();
        let entry = read("boot/loader/entries/00-other-1.conf");
        assert!(
            entry.contains("title\tWindows\nlinux\t/vmlinuz-linux\ninitrd\t/initramfs-linux.img\n")
        );
        assert!(
            entry.ends_with("options\tquiet skyarch.start=1-2:/EFI/Microsoft/Boot/bootmgfw.efi\n")
        );
        assert_eq!(
            read("boot/loader/loader.conf"),
            "default 2026-12-26_20-00-00_linux.conf\n#console-mode keep\ntimeout 5\n"
        );
        // As mkinitcpio reads its configuration.
        let conf = target.0.join("etc/mkinitcpio.conf.d/skyarch-start.conf");
        let hooks = |hooks: &str| {
            let script = format!("HOOKS=({hooks}); . \"$0\"; . \"$0\"; echo \"${{HOOKS[*]}}\"");
            let out = Command::new("bash")
                .arg("-c")
                .arg(script)
                .arg(&conf)
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        assert_eq!(
            hooks("base udev block encrypt"),
            "base udev skyarch-start block encrypt"
        );
        assert_eq!(hooks("base systemd block"), "base systemd block");
    }

    /// The hook's words with what efibootmgr 18 prints, and as older ones do.
    #[test]
    fn the_hook_finds_the_firmwares_number() {
        let list = "BootCurrent: 0003\nBootOrder: 0003,0000\n\
            Boot0000* Windows Boot Manager\tHD(1,GPT,11111111-aaaa,0x800,0x32000)/\\EFI\\Microsoft\\Boot\\bootmgfw.efi57494e\n\
            Boot000A* Fedora\tHD(1,GPT,2222-bbbb,0x800,0x32000)/File(\\EFI\\fedora\\shimx64.efi)\n\
            Boot0003* Linux Boot Manager\tHD(5,GPT,3333,0x1,0x2)/\\EFI\\systemd\\systemd-bootx64.efi\n";
        let hook = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../config/installer/start/hook"
        );
        let number = |uuid: &str, file: &str| {
            let mut child = Command::new("sh")
                .args([
                    "-c",
                    ". \"$0\"; skyarch_number \"$1\" \"$2\"",
                    hook,
                    uuid,
                    file,
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            io::Write::write_all(&mut child.stdin.take().unwrap(), list.as_bytes()).unwrap();
            let out = child.wait_with_output().unwrap();
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        assert_eq!(number("11111111-AAAA", WINDOWS), "0000");
        assert_eq!(number("2222-bbbb", "/EFI/fedora/shimx64.efi"), "000A");
        assert_eq!(number("2222-bbbb", WINDOWS), "");
    }
}
