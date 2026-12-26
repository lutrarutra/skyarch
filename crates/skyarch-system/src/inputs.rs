//! The keyboards and pointers that the kernel has, to know whether one is left when another goes.

use std::fs;
use std::path::Path;

/// The kernel's list, one folder each (`input5`), with what each can do.
const INPUTS: &str = "/sys/class/input";
/// How the kernel numbers Bluetooth among the ways that devices are connected (`BUS_BLUETOOTH`).
const BLUETOOTH: &str = "0005";

/// Which of the devices go.
#[derive(Debug, Clone, Copy)]
pub enum Going<'a> {
    /// The one with this Bluetooth address.
    One(&'a str),
    AllBluetooth,
}

/// What nothing is left of when some go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Lost {
    pub keyboard: bool,
    pub pointer: bool,
}

impl Lost {
    /// `keyboard`, `mouse or touchpad`, or both; none when there is another of each.
    pub fn words(self) -> Option<&'static str> {
        match (self.keyboard, self.pointer) {
            (true, true) => Some("keyboard, mouse or touchpad"),
            (true, false) => Some("keyboard"),
            (false, true) => Some("mouse or touchpad"),
            (false, false) => None,
        }
    }
}

/// What this computer would lack without those that go, and has now.
pub fn lost(going: Going<'_>) -> Lost {
    lost_in(Path::new(INPUTS), going)
}

fn lost_in(inputs: &Path, going: Going<'_>) -> Lost {
    let (mut goes, mut stays) = (Lost::default(), Lost::default());
    for input in fs::read_dir(inputs).into_iter().flatten().flatten() {
        let read = |name: &str| {
            let text = fs::read_to_string(input.path().join(name)).unwrap_or_default();
            text.trim().to_owned()
        };
        let gone = match going {
            Going::One(address) => read("uniq").eq_ignore_ascii_case(address),
            Going::AllBluetooth => read("id/bustype") == BLUETOOTH,
        };
        let side = if gone { &mut goes } else { &mut stays };
        let keys = read("capabilities/key");
        // Q to P: a power button and a headset have keys too, but no letters.
        side.keyboard |= (16..=25).all(|key| has(&keys, key));
        // A left button, and both ways to move: by steps, or to a place, as a touchpad does.
        const LEFT: usize = 0x110;
        let moves = |name| {
            let axes = read(name);
            has(&axes, 0) && has(&axes, 1)
        };
        side.pointer |=
            has(&keys, LEFT) && (moves("capabilities/rel") || moves("capabilities/abs"));
    }
    Lost {
        keyboard: goes.keyboard && !stays.keyboard,
        pointer: goes.pointer && !stays.pointer,
    }
}

/// Whether bit `n` is set in the kernel's words: hexadecimal, of 64 bits each, the last first.
fn has(words: &str, n: usize) -> bool {
    let word = words.rsplit(' ').nth(n / 64);
    let word = word.and_then(|word| u64::from_str_radix(word, 16).ok());
    word.is_some_and(|word| word >> (n % 64) & 1 == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_keyboard_and_mouse_are_known() {
        let folder = std::env::temp_dir().join(format!("skyarch-inputs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        // As the kernel writes them.
        let add = |name: &str, bus: &str, uniq: &str, key: &str, rel: &str| {
            let input = folder.join(name);
            fs::create_dir_all(input.join("id")).unwrap();
            fs::create_dir_all(input.join("capabilities")).unwrap();
            for (file, text) in [
                ("id/bustype", bus),
                ("uniq", uniq),
                ("capabilities/key", key),
                ("capabilities/rel", rel),
                ("capabilities/abs", "0"),
            ] {
                fs::write(input.join(file), format!("{text}\n")).unwrap();
            }
        };
        let keyboard = "1000000000007 ff9f207ac14057ff febeffdfffefffff fffffffffffffffe";
        let mouse = "1f0000 0 0 0 0";
        add("input0", "0019", "", "10000000000000 0", "0");
        add("input1", "0005", "aa:bb:cc:00:00:01", keyboard, "0");
        add("input2", "0005", "aa:bb:cc:00:00:02", mouse, "903");
        let lost = |going| lost_in(&folder, going);
        let keys = Going::One("AA:BB:CC:00:00:01");
        // A power button is no other keyboard.
        assert_eq!(lost(keys).words(), Some("keyboard"));
        let mice = Going::One("AA:BB:CC:00:00:02");
        assert_eq!(lost(mice).words(), Some("mouse or touchpad"));
        let both = Some("keyboard, mouse or touchpad");
        assert_eq!(lost(Going::AllBluetooth).words(), both);
        // Headphones.
        assert_eq!(lost(Going::One("AA:BB:CC:00:00:03")).words(), None);
        add("input3", "0011", "", keyboard, "0");
        assert_eq!(lost(keys).words(), None);
        assert_eq!(lost(Going::AllBluetooth).words(), Some("mouse or touchpad"));
        fs::remove_dir_all(folder).unwrap();
    }
}
