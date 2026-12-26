//! Whether this computer has a graphics card of NVIDIA's, and what is to be done about its driver (docs/nvidia.md).
//! Only files are read. The installer, the daemon and the windows all ask here.

use std::fs;
use std::path::{Path, PathBuf};

/// What skyarch adds to NVIDIA's driver: the way back, and nouveau where the driver doesn't start.
pub const OURS: &str = "skyarch-nvidia";
/// The part of the driver that isn't the kernel's. It keeps nouveau from loading, so it goes with the rest.
const PROGRAMS: &str = "nvidia-utils";
/// Of [`OURS`]: there while it is installed.
pub const STARTER: &str = "/usr/lib/skyarch/nvidia-start";

/// The first card that Arch's driver is for, by its number on the PCI bus. NVIDIA numbers them as they come: in the list of
/// its driver 620.85.02 all 299 numbers it is for are from 1E02 on (Turing: GeForce GTX 16 and RTX 20), and all 879 of
/// older cards are up to 1DF6. The modules themselves say that they take any card, so they can't be asked.
const FIRST: u16 = 0x1e00;

/// The kernels of Arch that have the driver ready made, and in which package.
const KERNELS: [(&str, &str); 2] = [("linux", "nvidia-open"), ("linux-lts", "nvidia-open-lts")];

/// How it is with the driver here.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum State {
    /// There is no NVIDIA card, or somebody saw to its driver themselves: there is nothing to say.
    #[default]
    Nothing,
    /// Arch has no driver for this card any more. It works with nouveau, which is part of the system.
    TooOld,
    /// The kernel isn't one that Arch has the driver ready for.
    OtherKernel,
    /// There is a driver, and these packages bring it.
    Missing(Vec<String>),
    /// It is installed but isn't used: the computer wasn't restarted since, or was started without it.
    Unused,
    /// It is installed and used.
    Used,
}

/// This computer.
pub fn state() -> State {
    look(Path::new("/"), cfg!(target_arch = "x86_64"))
}

/// Whether an install of skyarch on this computer gets the driver: the kernel is the installer's to choose.
pub fn has_card() -> Card {
    card(Path::new("/"), cfg!(target_arch = "x86_64"))
}

/// The packages of the driver for `kernels`; None where one of them has none ready.
pub fn packages<'a>(kernels: impl IntoIterator<Item = &'a str>) -> Option<Vec<String>> {
    let mut all = vec![OURS.to_owned(), PROGRAMS.to_owned()];
    for kernel in kernels {
        let (_, package) = KERNELS.iter().find(|(name, _)| *name == kernel)?;
        all.push((*package).to_owned());
    }
    (all.len() > 2).then_some(all)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Card {
    #[default]
    None,
    /// Arch has no driver for it any more.
    Old,
    New,
}

/// A graphics chip of NVIDIA's, and what drives it now.
struct Chip {
    number: u16,
    driver: Option<String>,
}

/// Those that a driver could be for: not one that is handed to a virtual machine.
fn chips(root: &Path, pc: bool) -> Vec<Chip> {
    if !pc {
        return Vec::new();
    }
    let devices = fs::read_dir(root.join("sys/bus/pci/devices"));
    let devices = devices.into_iter().flatten().flatten();
    let chip = |device: PathBuf| {
        let says = |file: &str| {
            let text = fs::read_to_string(device.join(file)).ok()?;
            u32::from_str_radix(text.trim().strip_prefix("0x")?, 16).ok()
        };
        // A display or 3D controller, as the driver's modules have it: its sound is a device of its own.
        let shows = matches!(says("class")? >> 8, 0x0300 | 0x0302);
        let driver = fs::read_link(device.join("driver")).ok();
        let driver = driver.and_then(|to| Some(to.file_name()?.to_str()?.to_owned()));
        let ours = says("vendor")? == 0x10de && shows && driver.as_deref() != Some("vfio-pci");
        ours.then_some(Chip {
            number: says("device")?.try_into().ok()?,
            driver,
        })
    };
    devices.filter_map(|device| chip(device.path())).collect()
}

fn card(root: &Path, pc: bool) -> Card {
    let new = |chip: &Chip| match chip.number >= FIRST {
        true => Card::New,
        false => Card::Old,
    };
    chips(root, pc).iter().map(new).max().unwrap_or_default()
}

fn look(root: &Path, pc: bool) -> State {
    let used = chips(root, pc)
        .iter()
        .any(|chip| chip.driver.as_deref() == Some("nvidia"));
    let installed = root.join(STARTER.trim_start_matches('/')).exists();
    match (card(root, pc), installed, used) {
        (Card::None, ..) | (_, false, true) => State::Nothing,
        (_, true, true) => State::Used,
        (_, true, false) => State::Unused,
        (Card::Old, ..) => State::TooOld,
        (Card::New, ..) => {
            let kernels = kernels(root);
            let packages = packages(kernels.iter().map(String::as_str));
            packages.map_or(State::OtherKernel, State::Missing)
        }
    }
}

/// The packages of all kernels that are installed: any of them may be started next.
fn kernels(root: &Path) -> Vec<String> {
    let all = fs::read_dir(root.join("usr/lib/modules"));
    let all = all.into_iter().flatten().flatten();
    let mut names: Vec<String> = all
        .filter_map(|kernel| fs::read_to_string(kernel.path().join("pkgbase")).ok())
        .map(|name| name.trim().to_owned())
        .collect();
    names.sort();
    names.dedup();
    names
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    /// A made-up computer.
    struct Pc(PathBuf);

    const VGA: &str = "0x030000";
    const THREE_D: &str = "0x030200";

    impl Pc {
        fn new(name: &str) -> Pc {
            let root =
                std::env::temp_dir().join(format!("skyarch-nv-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            Pc(root).kernel("linux")
        }

        fn chip(self, vendor: &str, device: &str, class: &str, driver: &str) -> Pc {
            let devices = self.0.join("sys/bus/pci/devices");
            let count = fs::read_dir(&devices).map_or(0, Iterator::count);
            let device_folder = devices.join(format!("0000:0{count}:00.0"));
            fs::create_dir_all(&device_folder).unwrap();
            for (file, text) in [("vendor", vendor), ("device", device), ("class", class)] {
                fs::write(device_folder.join(file), format!("{text}\n")).unwrap();
            }
            if !driver.is_empty() {
                let to = format!("../../../../bus/pci/drivers/{driver}");
                symlink(to, device_folder.join("driver")).unwrap();
            }
            self
        }

        fn kernel(self, package: &str) -> Pc {
            let folder = self.0.join(format!("usr/lib/modules/7.3-{package}"));
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("pkgbase"), format!("{package}\n")).unwrap();
            self
        }

        fn installed(self) -> Pc {
            fs::create_dir_all(self.0.join("usr/lib/skyarch")).unwrap();
            fs::write(self.0.join(&STARTER[1..]), "").unwrap();
            self
        }

        fn is(&self) -> (Card, State) {
            (card(&self.0, true), look(&self.0, true))
        }
    }

    impl Drop for Pc {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn missing(modules: &[&str]) -> State {
        let all = ["skyarch-nvidia", "nvidia-utils"].iter().chain(modules);
        State::Missing(all.map(|name| (*name).to_owned()).collect())
    }

    #[test]
    fn a_new_card_gets_the_driver() {
        // A GeForce RTX 4070, with its sound; the very first and last numbers of NVIDIA's list too.
        for number in ["0x2786", "0x1e02", "0x31c3"] {
            let pc = Pc::new("new").chip("0x10de", number, VGA, "nouveau").chip(
                "0x10de",
                "0x22bc",
                "0x040300",
                "snd_hda_intel",
            );
            assert_eq!(pc.is(), (Card::New, missing(&["nvidia-open"])), "{number}");
        }
    }

    #[test]
    fn an_old_card_keeps_nouveau() {
        // A GeForce GTX 1080, and the last number before the new ones.
        for number in ["0x1b80", "0x1df6"] {
            let pc = Pc::new("old").chip("0x10de", number, VGA, "nouveau");
            assert_eq!(pc.is(), (Card::Old, State::TooOld), "{number}");
        }
        let both = Pc::new("both")
            .chip("0x10de", "0x1b80", VGA, "nouveau")
            .chip("0x10de", "0x2786", VGA, "nouveau");
        assert_eq!(both.is().0, Card::New);
    }

    #[test]
    fn a_laptop_with_two_chips_has_one_too() {
        // Intel's shows the picture, NVIDIA's has no socket of its own.
        let pc = Pc::new("laptop")
            .chip("0x8086", "0x46a6", VGA, "i915")
            .chip("0x10de", "0x25a2", THREE_D, "");
        assert_eq!(pc.is(), (Card::New, missing(&["nvidia-open"])));
    }

    #[test]
    fn others_see_nothing_of_it() {
        let none = (Card::None, State::Nothing);
        assert_eq!(Pc::new("empty").is(), none);
        let amd = Pc::new("amd").chip("0x1002", "0x744c", VGA, "amdgpu");
        assert_eq!(amd.is(), none);
        // Only the sound of a card, or a card that a virtual machine has.
        let sound = Pc::new("sound").chip("0x10de", "0x22bc", "0x040300", "snd_hda_intel");
        assert_eq!(sound.is(), none);
        let given = Pc::new("given").chip("0x10de", "0x2786", VGA, "vfio-pci");
        assert_eq!(given.is(), none);
        // Not on a Mac or another aarch64 computer, whatever is in it.
        let pc = Pc::new("mac").chip("0x10de", "0x2786", VGA, "nouveau");
        assert_eq!(card(&pc.0, false), Card::None);
        assert_eq!(look(&pc.0, false), State::Nothing);
    }

    #[test]
    fn who_has_a_driver_isnt_asked() {
        let own = Pc::new("own").chip("0x10de", "0x1b80", VGA, "nvidia");
        assert_eq!(own.is().1, State::Nothing);
        let ours = Pc::new("ours").chip("0x10de", "0x2786", VGA, "nvidia");
        assert_eq!(ours.installed().is().1, State::Used);
        let without = Pc::new("without").chip("0x10de", "0x2786", VGA, "nouveau");
        assert_eq!(without.installed().is().1, State::Unused);
    }

    #[test]
    fn every_kernel_gets_its_own() {
        let card = |name| Pc::new(name).chip("0x10de", "0x2786", VGA, "nouveau");
        let two = card("two").kernel("linux-lts").is().1;
        assert_eq!(two, missing(&["nvidia-open", "nvidia-open-lts"]));
        assert_eq!(card("zen").kernel("linux-zen").is().1, State::OtherKernel);
        assert_eq!(packages([]), None);
    }
}
