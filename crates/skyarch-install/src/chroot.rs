//! `arch-chroot` as `archinstall` gets it.
//!
//! `archinstall` 4.5 calls `arch-chroot -S`, which has systemd run the program, by `systemd-run`. The new system is
//! mounted for the install alone (`device::own_mounts`), so systemd finds an empty folder there. What it runs is
//! also outside this service's group, and would go on after the service was stopped. Without `-S`,
//! `arch-chroot` runs the program itself, in the install's own mounts, as `finish` does it too. So a script stands in
//! for it on `archinstall`'s PATH, and leaves out the option.

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const REAL: &str = "/usr/bin/arch-chroot";

/// Makes the folder for `archinstall`'s PATH, in the service's own in /run.
pub fn stand_in(run: &Path) -> io::Result<PathBuf> {
    stand_in_for(REAL, run)
}

fn stand_in_for(real: &str, run: &Path) -> io::Result<PathBuf> {
    let folder = run.join("bin");
    std::fs::create_dir_all(&folder)?;
    let script = folder.join("arch-chroot");
    std::fs::write(
        &script,
        format!("#!/bin/sh\n[ \"$1\" != -S ] || shift\nexec {real} \"$@\"\n"),
    )?;
    std::fs::set_permissions(&script, PermissionsExt::from_mode(0o755))?;
    Ok(folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// With `printf` in place of the real one: what it would be given.
    #[test]
    fn systemd_isnt_asked_to_run_what_is_for_the_new_system() {
        let run = std::env::temp_dir().join(format!("skyarch-chroot-{}", std::process::id()));
        // Twice, as after an install that failed.
        for _ in 0..2 {
            stand_in_for("printf '<%s>'", &run).unwrap();
        }
        let folder = run.join("bin");
        let given = |args: &str| {
            let out = Command::new("/bin/sh")
                .args(["-c", &format!("arch-chroot {args}")])
                .env("PATH", format!("{}:/usr/bin", folder.display()))
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        assert_eq!(given("-S /mnt bootctl install"), "</mnt><bootctl><install>");
        assert_eq!(
            given("-S /mnt useradd -S 'a b' ''"),
            "</mnt><useradd><-S><a b><>"
        );
        assert_eq!(given("/mnt mkinitcpio -P"), "</mnt><mkinitcpio><-P>");
        std::fs::remove_dir_all(&run).unwrap();
    }
}
