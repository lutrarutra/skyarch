//! The two scripts of the package skyarch-nvidia, on made-up computers: which driver the start takes, and the way back
//! in the boot menu.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("skyarch-nvs-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Folder(path)
    }

    fn put(&self, path: &str, text: &str) -> PathBuf {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    fn runs(&self, path: &str, script: &str) {
        let path = self.put(path, script);
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Runs one of ours, and gives what it said.
    fn run(&self, script: &str, arguments: &[&str]) -> String {
        let ours = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/nvidia");
        let path = std::env::var("PATH").unwrap();
        let done = Command::new("sh")
            .arg(ours.join(script))
            .args(arguments)
            .env("PATH", format!("{}/bin:{path}", self.0.display()))
            .env("SKYARCH_SYS", self.0.join("sys"))
            .env("SKYARCH_ROOT", &self.0)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&done.stdout).into_owned();
        assert!(done.status.success(), "{said}{done:?}");
        said
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// What is loaded on a computer with these devices (vendor, class) when NVIDIA's driver takes the `takes` first of them.
fn loaded(name: &str, devices: &[(&str, &str)], takes: usize) -> String {
    let pc = Folder::new(name);
    let mut script = format!(
        "#!/bin/sh\necho \"$1\" >>'{0}/loaded'\n[ \"$1\" = nvidia_drm ] || exit 0\n",
        pc.0.display()
    );
    for (at, (vendor, class)) in devices.iter().enumerate() {
        let device = format!("sys/bus/pci/devices/0000:0{at}:00.0");
        pc.put(&format!("{device}/vendor"), &format!("{vendor}\n"));
        pc.put(&format!("{device}/class"), &format!("{class}\n"));
        if *vendor != "0x10de" {
            symlink("/", pc.0.join(&device).join("driver")).unwrap();
        } else if at < takes {
            script += &format!("ln -s / '{}/{device}/driver'\n", pc.0.display());
        }
    }
    script += if takes == 0 { "exit 1\n" } else { "exit 0\n" };
    pc.runs("bin/modprobe", &script);
    pc.runs("bin/udevadm", "#!/bin/sh\n");
    pc.run("nvidia-start", &[]);
    fs::read_to_string(pc.0.join("loaded")).unwrap()
}

#[test]
fn nouveau_takes_what_nvidias_driver_doesnt() {
    let card = ("0x10de", "0x030000");
    let sound = ("0x10de", "0x040300");
    assert_eq!(loaded("takes", &[card, sound], 1), "nvidia_drm\n");
    // Started without it, or a card that it dropped.
    let both = "nvidia_drm\nnouveau\n";
    assert_eq!(loaded("without", &[card, sound], 0), both);
    assert_eq!(loaded("one-of-two", &[card, card], 1), both);
    let laptop = [("0x8086", "0x030000"), ("0x10de", "0x030200")];
    assert_eq!(loaded("laptop", &laptop, 0), both);
    // The card was taken out.
    let amd = [("0x1002", "0x030000")];
    assert_eq!(loaded("gone", &amd, 0), "nvidia_drm\n");
}

const ENTRY: &str = "# Created by: archinstall\ntitle\tskyarch (linux)\nlinux\t/vmlinuz-linux\n\
                     initrd\t/initramfs-linux.img\noptions root=UUID=1 rw rootfstype=btrfs quiet splash\n";

#[test]
fn the_way_back_is_in_the_boot_menu() {
    let pc = Folder::new("menu");
    let folder = "boot/loader/entries";
    let own = pc.put(&format!("{folder}/2026-12-26_linux.conf"), ENTRY);
    let keyed = ENTRY.replace("linux\t/", "sort-key arch\nlinux\t/");
    pc.put(&format!("{folder}/arch.conf"), &keyed);
    pc.put(
        &format!("{folder}/windows.conf"),
        "title Windows\nefi /EFI/Microsoft/Boot/bootmgfw.efi\n",
    );
    // Beside skyarch, as the installer puts it there.
    pc.put(
        &format!("{folder}/other.conf"),
        "title\tWindows\nlinux\t/vmlinuz-linux\noptions\tquiet skyarch.start=1-2:/EFI/Microsoft/Boot/bootmgfw.efi\n",
    );
    let names = || {
        let all = fs::read_dir(pc.0.join(folder)).unwrap().flatten();
        let mut names: Vec<String> = all
            .map(|entry| entry.file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };
    // A second time, as with each update, changes nothing.
    for _ in 0..2 {
        pc.run("nvidia-way-back", &[]);
        assert_eq!(
            names(),
            [
                "-without-nvidia-2026-12-26_linux.conf",
                "-without-nvidia-arch.conf",
                "2026-12-26_linux.conf",
                "arch.conf",
                "other.conf",
                "windows.conf"
            ]
        );
        let back = |name| fs::read_to_string(pc.0.join(folder).join(name)).unwrap();
        let expected = "# Created by: archinstall\ntitle\tskyarch (linux), without NVIDIA's driver\n\
                        linux\t/vmlinuz-linux\ninitrd\t/initramfs-linux.img\n\
                        options root=UUID=1 rw rootfstype=btrfs module_blacklist=nvidia\n";
        assert_eq!(back("-without-nvidia-2026-12-26_linux.conf"), expected);
        assert_eq!(back("-without-nvidia-arch.conf"), expected);
    }
    assert_eq!(fs::read_to_string(own).unwrap(), ENTRY, "stays as it was");
    pc.run("nvidia-way-back", &["remove"]);
    assert_eq!(names().len(), 4);

    // Another boot loader, or none yet.
    Folder::new("no-menu").run("nvidia-way-back", &[]);
}

/// systemd-boot starts the first entry where its settings name none, and archinstall 4.5 names none. It sorts by name, the
/// newest first, as `systemd-analyze` compares versions.
#[test]
fn the_way_back_is_never_the_first_in_the_menu() {
    for name in [
        "2026-12-26_linux.conf",
        "arch.conf",
        "0.conf",
        "a",
        "skyarch.conf",
    ] {
        let done = Command::new("systemd-analyze")
            .args(["compare-versions", "--"])
            .args([&format!("-without-nvidia-{name}"), "lt", name])
            .status();
        match done {
            Ok(done) => assert!(done.success(), "{name}"),
            Err(_) => eprintln!("skipped: there is no systemd-analyze here"),
        }
    }
}
