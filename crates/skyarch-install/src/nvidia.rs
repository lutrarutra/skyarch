//! NVIDIA's driver for the new system, on a computer with a card that Arch has it for (docs/nvidia.md). It comes from
//! Arch's mirrors with all else, so the driver and the kernel are of the same day.

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};
use skyarch_nvidia::Card;

use crate::answers::Answers;
use crate::finish;

/// Of the package skyarch-nvidia, in the new system.
const WAY_BACK: &str = "/usr/lib/skyarch/nvidia-way-back";

/// Whether it is installed: the person switched it on, and the card is really there.
pub fn wanted(answers: &Answers) -> bool {
    answers.nvidia && skyarch_nvidia::has_card() == Card::New
}

/// Adds its packages to `archinstall`'s configuration, for the kernels that this names.
pub fn add(config: &mut Value) {
    let kernels: Vec<String> = config["kernels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|kernel| kernel.as_str().map(str::to_owned))
        .collect();
    let packages = skyarch_nvidia::packages(kernels.iter().map(String::as_str));
    if let Some(all) = config["packages"].as_array_mut() {
        all.extend(packages.into_iter().flatten().map(|name| json!(name)));
    }
}

/// Once the boot menu is there: an entry in it that starts without the driver. The usual entry starts in text then: the
/// start-up picture is known to stay black with this driver on some computers.
pub fn finish(target: &Path) -> Result<(), String> {
    if !target.join(WAY_BACK.trim_start_matches('/')).exists() {
        return Ok(());
    }
    without_picture(&target.join("boot/loader/entries")).map_err(|e| e.to_string())?;
    finish::run(Command::new("arch-chroot").arg(target).arg(WAY_BACK))
}

fn without_picture(entries: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(entries)? {
        let path = entry?.path();
        let text = fs::read_to_string(&path)?;
        let new = text.replace(" splash", "");
        if new != text {
            fs::write(&path, new)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::answers::tests::{answers, disk};
    use crate::archinstall;

    #[test]
    fn its_packages_are_those_for_the_kernel() {
        let plain = archinstall::config(&answers(), &disk(), None, "us", false);
        let mut with = plain.clone();
        add(&mut with);
        let names = |config: &Value| config["packages"].as_array().unwrap().clone();
        assert!(!plain.to_string().contains("nvidia"));
        let added = names(&with).split_off(names(&plain).len());
        assert_eq!(added, ["skyarch-nvidia", "nvidia-utils", "nvidia-open"]);
    }

    #[test]
    fn who_said_no_or_has_no_card_gets_none() {
        // A window that knows nothing of it doesn't say it.
        assert!(!answers().nvidia);
        assert!(!wanted(&answers()));
    }

    #[test]
    fn the_usual_entry_starts_in_text() {
        let entries = std::env::temp_dir().join(format!("skyarch-nvi-{}", std::process::id()));
        fs::create_dir_all(&entries).unwrap();
        let entry = entries.join("a_linux.conf");
        fs::write(&entry, "options root=UUID=1 rw quiet splash\n").unwrap();
        without_picture(&entries).unwrap();
        let text = fs::read_to_string(&entry).unwrap();
        assert_eq!(text, "options root=UUID=1 rw quiet\n");
        fs::remove_dir_all(&entries).unwrap();
        // Without the driver nothing is touched, and nothing is run.
        assert_eq!(finish(Path::new("/no such system")), Ok(()));
    }
}
