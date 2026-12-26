//! What `archinstall` sees of a drive that others' systems are on: only the two partitions made for skyarch.
//!
//! When it starts it mounts every btrfs partition that `lsblk` lists, for writing, to look for subvolumes, and one
//! that can't be mounted ends the install (4.5, lib/disk/device_handler.py: `load_devices`, `get_btrfs_info`).
//! So this program stands in for `lsblk` on its PATH, and leaves the other partitions out of the answer. It
//! passes over what `lsblk` doesn't list. They can't be opened by their names either (`device::cover_parts`).

use std::os::unix::fs::symlink;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use serde_json::Value;

/// The names to leave out, with a space between.
pub const HIDDEN: &str = "SKYARCH_HIDDEN";
const REAL: &str = "/usr/bin/lsblk";

/// Makes the folder for `archinstall`'s PATH.
pub fn stand_in(run: &Path) -> std::io::Result<PathBuf> {
    let folder = run.join("bin");
    std::fs::create_dir_all(&folder)?;
    let link = folder.join("lsblk");
    let _ = std::fs::remove_file(&link);
    symlink(std::env::current_exe()?, link)?;
    Ok(folder)
}

/// As `lsblk`: the same answer without the hidden partitions, where it is JSON.
pub fn lsblk() -> ExitCode {
    let mut command = Command::new(REAL);
    command.args(std::env::args_os().skip(1));
    let is_json = std::env::args().any(|arg| arg == "--json" || arg == "-J");
    if !is_json {
        eprintln!("lsblk: {}", command.exec());
        return ExitCode::FAILURE;
    }
    let output = match command.output() {
        Ok(output) => output,
        Err(e) => {
            eprintln!("lsblk: {e}");
            return ExitCode::FAILURE;
        }
    };
    eprint!("{}", String::from_utf8_lossy(&output.stderr));
    let hidden = std::env::var(HIDDEN).unwrap_or_default();
    let hidden: Vec<&str> = hidden.split_whitespace().collect();
    match serde_json::from_slice::<Value>(&output.stdout) {
        Ok(mut all) => {
            leave_out(&mut all, &hidden);
            println!("{all}");
        }
        // Rather nothing than what it shouldn't see.
        Err(e) if output.status.success() => {
            eprintln!("lsblk: {e}");
            return ExitCode::FAILURE;
        }
        Err(_) => {}
    }
    let code = output.status.code().and_then(|code| code.try_into().ok());
    ExitCode::from(code.unwrap_or(1u8))
}

fn leave_out(all: &mut Value, hidden: &[&str]) {
    match all {
        Value::Array(list) => {
            list.retain(|one| {
                let name = one.get("name").and_then(Value::as_str).unwrap_or_default();
                !hidden.contains(&name.trim_start_matches("/dev/"))
            });
            list.iter_mut().for_each(|one| leave_out(one, hidden));
        }
        Value::Object(fields) => fields
            .values_mut()
            .for_each(|field| leave_out(field, hidden)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn others_partitions_are_left_out() {
        let mut all = json!({"blockdevices": [
            {"name": "sda", "size": 5, "children": [
                {"name": "sda1", "fstype": "btrfs", "mountpoints": [null]},
                {"name": "sda11", "fstype": "btrfs"},
                {"name": "sda2", "children": [{"name": "root"}]}]},
            {"name": "/dev/sda1"}]});
        leave_out(&mut all, &["sda1"]);
        let expected = json!({"blockdevices": [
            {"name": "sda", "size": 5, "children": [
                {"name": "sda11", "fstype": "btrfs"},
                {"name": "sda2", "children": [{"name": "root"}]}]}]});
        assert_eq!(all, expected);
    }

    /// This computer's own, which has at least one partition where this runs on more than a container.
    #[test]
    fn the_real_one_answers_as_expected() {
        let Ok(output) = Command::new(REAL)
            .args(["--json", "--output", "NAME"])
            .output()
        else {
            return;
        };
        let Ok(mut all) = serde_json::from_slice::<Value>(&output.stdout) else {
            return;
        };
        let before = all.to_string();
        leave_out(&mut all, &["no such partition"]);
        assert_eq!(all.to_string(), before);
    }
}
