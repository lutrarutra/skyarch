//! The last word before a disk is erased: Super+Y, held on a keyboard that is really there.
//!
//! Any program of the medium's user can call `Start`. The kernel's input devices are read here
//! directly, as root, so what a program tells the compositor doesn't count, and devices made by
//! software are left out.
//!
//! One way stays: the compositor has the devices open for writing, and what is written to one looks like a
//! key press. So a program that gets into the compositor itself could press the keys. The medium
//! refuses plugins for it (iso/airootfs, medium.lua), but any program of the same user can switch that
//! rule off while Hyprland runs. It stops an accident, not a program written for it.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use skyarch_wayland::{Layout, LayoutNames, keysym_for_char};

use crate::answers;
use crate::job::{Progress, Stopped};

/// How long the keys have to be held.
pub const HOLD: Duration = Duration::from_secs(2);
/// And within what time, or nothing happens.
pub const PATIENCE: Duration = Duration::from_secs(30);

/// How long keys don't count at first: the window has to be up, and a hold meant for something that was on the
/// screen before, such as the agent's approval card, has to end.
pub const SETTLE: Duration = Duration::from_secs(1);

/// How long one look at the keys takes at most.
const LOOK: Duration = Duration::from_millis(100);
/// How often to look for keyboards plugged in meanwhile.
const SEARCH: Duration = Duration::from_millis(500);

// linux/input-event-codes.h
const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const SYN_DROPPED: u16 = 3;
const KEY_Y: u16 = 21;
const SUPER: [u16; 2] = [125, 126];
/// linux/input.h: a device made by software that says so.
const BUS_VIRTUAL: u16 = 0x06;

/// The first key of an event is behind its time.
const TIME: usize = size_of::<libc::timeval>();
const EVENT: usize = TIME + 8;

/// What says since when the keys are down.
pub trait Hands {
    /// Since when both keys are down without a break. Takes up to [`LOOK`].
    fn down_since(&mut self) -> Option<Instant>;
    /// What to add when it didn't come to it.
    fn trouble(&self) -> &'static str {
        ""
    }
}

/// The times of a confirmation.
#[derive(Debug, Clone, Copy)]
pub struct Times {
    pub settle: Duration,
    pub hold: Duration,
    pub patience: Duration,
}

/// Waits until the keys were held for `hold`, and tells when they go down and up. They have to go down
/// after `settle`. Ends with [`Stopped::Unconfirmed`] after `patience` more.
pub fn wait(
    hands: &mut dyn Hands,
    progress: &Progress,
    times: Times,
    tell: impl Fn(bool),
) -> Result<(), Stopped> {
    let Times {
        settle,
        hold,
        patience,
    } = times;
    let began = Instant::now() + settle;
    // The keyboards are first opened after this, and tell only what is pressed from then on.
    while let Some(left) = began.checked_duration_since(Instant::now()) {
        if progress.cancelled() {
            return Err(Stopped::Cancelled);
        }
        std::thread::sleep(left.min(LOOK));
    }
    let until = began + patience;
    let mut told = false;
    loop {
        let since = hands.down_since().filter(|since| *since >= began);
        if progress.cancelled() {
            return Err(Stopped::Cancelled);
        }
        if since.is_some_and(|since| since.elapsed() >= hold) {
            return Ok(());
        }
        if since.is_some() != told {
            told = since.is_some();
            tell(told);
        }
        if Instant::now() >= until {
            return Err(Stopped::Unconfirmed(format!(
                "Super+Y wasn't held for {} seconds in time, so nothing was touched.{}",
                HOLD.as_secs(),
                hands.trouble()
            )));
        }
    }
}

/// The keys that type y, as evdev numbers them: on a German keyboard it is where others have Z. With
/// several layouts (`gr,us`) one can switch between them, so each one's key counts. Where none has a y
/// (only Greek, only Russian) it is the key that has it on the US one.
fn y_keys(keyboard: &answers::Keyboard) -> Vec<u16> {
    let mut variants = keyboard.variant.split(',');
    let mut keys = Vec::new();
    for layout in keyboard.layout.split(',') {
        let names = LayoutNames {
            layout: layout.into(),
            variant: variants.next().unwrap_or_default().into(),
            ..LayoutNames::default()
        };
        let place = match Layout::compile(&names) {
            Ok(layout) => keysym_for_char('y').and_then(|y| layout.position(y)),
            Err(e) => {
                eprintln!("skyarch-installd: {e}");
                None
            }
        };
        // XKB's numbers are evdev's plus 8.
        let key = place.and_then(|(code, _)| u16::try_from(code).ok()?.checked_sub(8));
        keys.extend(key.filter(|key| !keys.contains(key)));
    }
    if keys.is_empty() {
        keys.push(KEY_Y);
    }
    keys
}

/// The keys of one keyboard.
#[derive(Debug, Default)]
struct Keys {
    supers: [bool; 2],
    y: Option<u16>,
    since: Option<Instant>,
}

impl Keys {
    fn event(&mut self, y_keys: &[u16], kind: u16, code: u16, value: i32) {
        match (kind, value) {
            // Events were lost, perhaps a release: they have to be pressed again.
            (EV_SYN, _) if code == SYN_DROPPED => *self = Keys::default(),
            // 1 is a press and 0 a release; 2, repeating, says nothing about when it began.
            (EV_KEY, 0 | 1) => {
                let down = value == 1;
                if let Some(side) = SUPER.iter().position(|key| *key == code) {
                    self.supers[side] = down;
                } else if y_keys.contains(&code) {
                    if down {
                        self.y = Some(code);
                    } else if self.y == Some(code) {
                        self.y = None;
                    }
                }
                if !(self.y.is_some() && self.supers.contains(&true)) {
                    self.since = None;
                } else if self.since.is_none() {
                    self.since = Some(Instant::now());
                }
            }
            _ => {}
        }
    }
}

struct Keyboard {
    file: File,
    keys: Keys,
}

/// Every keyboard of this computer, also one plugged in during the wait.
pub struct Keyboards {
    /// `/sys/class/input`
    sys: PathBuf,
    /// `/dev/input`
    dev: PathBuf,
    y_keys: Vec<u16>,
    open: HashMap<String, Keyboard>,
    searched: Option<Instant>,
}

impl Keyboards {
    pub fn new(layout: &answers::Keyboard) -> Keyboards {
        Keyboards {
            sys: "/sys/class/input".into(),
            dev: "/dev/input".into(),
            y_keys: y_keys(layout),
            open: HashMap::new(),
            searched: None,
        }
    }

    fn search(&mut self) {
        for entry in fs::read_dir(&self.sys).into_iter().flatten().flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !name.starts_with("event")
                || self.open.contains_key(&name)
                || !is_real_keyboard(&entry.path(), &self.y_keys)
            {
                continue;
            }
            // What was pressed before this isn't told, so a key that is stuck doesn't count.
            let opened = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
                .open(self.dev.join(&name));
            match opened {
                Ok(file) => {
                    let keys = Keys::default();
                    self.open.insert(name, Keyboard { file, keys });
                }
                // Not there yet, or gone again: the next search will tell.
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => eprintln!("skyarch-installd: {name}: {e}"),
            }
        }
    }
}

impl Hands for Keyboards {
    fn down_since(&mut self) -> Option<Instant> {
        if self.searched.is_none_or(|at| at.elapsed() >= SEARCH) {
            self.search();
            self.searched = Some(Instant::now());
        }
        {
            let mut fds: Vec<PollFd> = self
                .open
                .values()
                .map(|keyboard| PollFd::new(&keyboard.file, PollFlags::IN))
                .collect();
            let time = Timespec {
                tv_sec: 0,
                tv_nsec: LOOK.subsec_nanos().into(),
            };
            // Interrupted or not, the reading below says what there is.
            let _ = poll(&mut fds, Some(&time));
        }
        let y_keys = &self.y_keys;
        self.open.retain(|_, keyboard| read(keyboard, y_keys));
        self.open.values().filter_map(|k| k.keys.since).min()
    }

    fn trouble(&self) -> &'static str {
        if self.open.is_empty() {
            " No keyboard was found."
        } else {
            ""
        }
    }
}

/// Takes in everything that was pressed and released. False when the keyboard is gone.
fn read(keyboard: &mut Keyboard, y_keys: &[u16]) -> bool {
    let mut events = [0; EVENT * 64];
    loop {
        // The kernel gives whole events only.
        match keyboard.file.read(&mut events) {
            Ok(0) => return false,
            Ok(n) => {
                for event in events[..n].as_chunks::<EVENT>().0 {
                    let half = |at: usize| u16::from_ne_bytes([event[at], event[at + 1]]);
                    let value = [
                        event[TIME + 4],
                        event[TIME + 5],
                        event[TIME + 6],
                        event[TIME + 7],
                    ];
                    let value = i32::from_ne_bytes(value);
                    keyboard
                        .keys
                        .event(y_keys, half(TIME), half(TIME + 2), value);
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => return true,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return false,
        }
    }
}

/// Whether an input device is hardware and has the keys. What can't be read counts as no.
///
/// A device made through uinput can claim any bus, but its place in sysfs is always below
/// `/devices/virtual/input`. Bluetooth keyboards are below `/devices/virtual/misc/uhid`, since
/// `bluetoothd` hands them to the kernel, and count.
fn is_real_keyboard(device: &Path, y_keys: &[u16]) -> bool {
    let Ok(place) = device.canonicalize() else {
        return false;
    };
    if place.to_string_lossy().contains("/devices/virtual/input/") {
        return false;
    }
    let text = |path: &str| fs::read_to_string(device.join(path)).unwrap_or_default();
    let Ok(bus) = u16::from_str_radix(text("device/id/bustype").trim(), 16) else {
        return false;
    };
    let keys = text("device/capabilities/key");
    let has = |key: u16| has_key(&keys, key);
    bus != BUS_VIRTUAL && y_keys.iter().any(|key| has(*key)) && SUPER.into_iter().any(has)
}

/// Whether a key is in sysfs's list of a device's keys: machine words in hex, highest first.
fn has_key(words: &str, key: u16) -> bool {
    let (word, bit) = (u32::from(key) / usize::BITS, u32::from(key) % usize::BITS);
    words
        .split_whitespace()
        .rev()
        .nth(word as usize)
        .and_then(|word| usize::from_str_radix(word, 16).ok())
        .is_some_and(|word| word >> bit & 1 == 1)
}

/// The keys of a pretended install, moved over D-Bus. The real service has none of this.
#[derive(Debug, Clone, Default)]
pub struct Pretended(Arc<Mutex<Option<Instant>>>);

impl Pretended {
    pub fn hold(&self, down: bool) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = down.then(Instant::now);
    }
}

impl Hands for Pretended {
    fn down_since(&mut self) -> Option<Instant> {
        std::thread::sleep(LOOK / 10);
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::fs::symlink;

    /// KEY_Y and both Super keys, as a real keyboard lists them.
    const ALL_KEYS: &str = "402000000 3803078f800d001 feffffdfffefffff fffffffffffffffe\n";
    const MOUSE_KEYS: &str = "1f0000 0 0 0 0\n";

    /// Made-up input devices: pipes, with their places in sysfs.
    struct Machine(PathBuf);

    impl Machine {
        fn new(name: &str) -> Machine {
            let dir =
                std::env::temp_dir().join(format!("skyarch-keys-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("class")).unwrap();
            fs::create_dir_all(dir.join("dev")).unwrap();
            Machine(dir)
        }

        /// Plugs one in; what is written to the answer is typed on it.
        fn plug(&self, event: &str, place: &str, bus: &str, keys: &str) -> File {
            let input = self.0.join("devices").join(place).join("input1");
            for (path, content) in [("id/bustype", bus), ("capabilities/key", keys)] {
                let path = input.join(path);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, content).unwrap();
            }
            fs::create_dir_all(input.join(event)).unwrap();
            symlink(&input, input.join(event).join("device")).unwrap();
            let node = self.0.join("dev").join(event);
            let made = std::process::Command::new("mkfifo").arg(&node).status();
            assert!(made.unwrap().success());
            symlink(input.join(event), self.0.join("class").join(event)).unwrap();
            OpenOptions::new()
                .read(true)
                .write(true)
                .open(node)
                .unwrap()
        }

        fn keyboards(&self) -> Keyboards {
            Keyboards {
                sys: self.0.join("class"),
                dev: self.0.join("dev"),
                y_keys: vec![KEY_Y],
                open: HashMap::new(),
                searched: None,
            }
        }
    }

    impl Drop for Machine {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn send(mut to: &File, kind: u16, code: u16, value: i32) {
        let mut event = vec![0; TIME];
        event.extend(kind.to_ne_bytes());
        event.extend(code.to_ne_bytes());
        event.extend(value.to_ne_bytes());
        to.write_all(&event).unwrap();
    }

    fn press(to: &File, code: u16, down: bool) {
        send(to, EV_KEY, code, i32::from(down));
        send(to, EV_SYN, 0, 0);
    }

    #[test]
    fn both_keys_have_to_be_down_on_one_keyboard() {
        let m = Machine::new("both");
        let one = m.plug("event0", "pci0/usb1", "0003\n", ALL_KEYS);
        let two = m.plug("event1", "platform/i8042", "0011\n", ALL_KEYS);
        let mut hands = m.keyboards();
        assert_eq!(hands.down_since(), None);
        press(&one, SUPER[0], true);
        press(&two, KEY_Y, true);
        assert_eq!(hands.down_since(), None, "one key on each");
        press(&one, KEY_Y, true);
        let since = hands.down_since().unwrap();
        send(&one, EV_KEY, KEY_Y, 2);
        assert_eq!(hands.down_since(), Some(since), "repeating changes nothing");
        // Let go and pressed again between two looks: the time starts over.
        press(&one, KEY_Y, false);
        press(&one, KEY_Y, true);
        assert!(hands.down_since().unwrap() > since);
        press(&one, SUPER[0], false);
        assert_eq!(hands.down_since(), None);
        press(&one, SUPER[1], true);
        assert!(hands.down_since().is_some(), "the right one does too");
        send(&one, EV_SYN, SYN_DROPPED, 0);
        assert_eq!(hands.down_since(), None, "a release may have been lost");
    }

    #[test]
    fn only_hardware_counts_also_when_plugged_in_later() {
        let m = Machine::new("hardware");
        let made = [
            m.plug("event0", "virtual/input", "0003\n", ALL_KEYS),
            m.plug("event1", "somewhere", "0006\n", ALL_KEYS),
            m.plug("event2", "pci0/usb1", "0003\n", MOUSE_KEYS),
            m.plug("event3", "pci0/usb2", "", ALL_KEYS),
        ];
        let mut hands = m.keyboards();
        assert_eq!(hands.down_since(), None);
        for device in &made {
            press(device, SUPER[0], true);
            press(device, KEY_Y, true);
        }
        assert_eq!(hands.down_since(), None);
        assert!(hands.trouble().contains("No keyboard"));

        let bluetooth = m.plug("event4", "virtual/misc/uhid", "0005\n", ALL_KEYS);
        std::thread::sleep(SEARCH);
        assert_eq!(hands.down_since(), None, "found now");
        assert_eq!(hands.trouble(), "");
        press(&bluetooth, SUPER[0], true);
        press(&bluetooth, KEY_Y, true);
        assert!(hands.down_since().is_some());
        // Unplugged with the keys down.
        drop(bluetooth);
        assert_eq!(hands.down_since(), None);
    }

    #[test]
    fn the_keys_are_the_ones_that_type_y() {
        let on = |layout: &str, variant: &str| {
            y_keys(&answers::Keyboard {
                layout: layout.into(),
                variant: variant.into(),
            })
        };
        const KEY_Z: u16 = 44;
        assert_eq!(on("us", ""), [KEY_Y]);
        for german in ["de", "at", "ch"] {
            assert_eq!(on(german, ""), [KEY_Z], "{german}");
        }
        assert_eq!(on("de", "nodeadkeys"), [KEY_Z]);
        const KEY_T: u16 = 20;
        assert_eq!(on("us", "dvorak"), [KEY_T]);
        assert_eq!(on("de,us", ""), [KEY_Z, KEY_Y], "whichever is switched to");
        assert_eq!(on("us,de", ",nodeadkeys"), [KEY_Y, KEY_Z]);
        assert_eq!(on("gr,us", ""), [KEY_Y]);
        assert_eq!(on("gr", ""), [KEY_Y], "it has no y");
        assert_eq!(on("no such layout", ""), [KEY_Y]);
    }

    #[test]
    fn keys_that_were_down_before_dont_count() {
        let ms = Duration::from_millis;
        let progress = Progress::default();
        progress.begin().unwrap();
        let times = |settle| Times {
            settle,
            hold: ms(10),
            patience: ms(300),
        };
        let mut hands = Pretended::default();
        hands.hold(true);
        let end = wait(&mut hands, &progress, times(ms(50)), |_| panic!("not told"));
        assert!(matches!(end, Err(Stopped::Unconfirmed(_))));

        // The same with keyboards: the approval of something else, still held.
        let m = Machine::new("before");
        let keyboard = m.plug("event0", "pci0/usb1", "0003\n", ALL_KEYS);
        press(&keyboard, SUPER[0], true);
        press(&keyboard, KEY_Y, true);
        // The kernel gives a reader only what comes after it opened the device; a pipe keeps it.
        let mut keep = vec![0; EVENT * 4];
        (&keyboard).read_exact(&mut keep).unwrap();
        send(&keyboard, EV_KEY, KEY_Y, 2);
        let end = wait(&mut m.keyboards(), &progress, times(ms(0)), |_| {
            panic!("not told")
        });
        assert!(matches!(end, Err(Stopped::Unconfirmed(_))));
    }

    #[test]
    fn holding_too_short_or_not_at_all_confirms_nothing() {
        let ms = Duration::from_millis;
        let progress = Progress::default();
        progress.begin().unwrap();
        let hands = Pretended::default();
        let told = Mutex::new(Vec::new());
        let wait = |hands: &Pretended, patience| {
            let mut hands = hands.clone();
            let times = Times {
                settle: Duration::ZERO,
                hold: ms(200),
                patience,
            };
            wait(&mut hands, &progress, times, |down| {
                told.lock().unwrap().push(down);
            })
        };
        let end = wait(&hands, ms(50));
        assert!(matches!(end, Err(Stopped::Unconfirmed(why)) if why.contains("nothing")));
        assert!(told.lock().unwrap().is_empty());

        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| wait(&hands, ms(5000)));
            while told.lock().unwrap().is_empty() {
                hands.hold(true); // counts once the waiting has begun
                std::thread::sleep(ms(5));
            }
            std::thread::sleep(ms(60));
            hands.hold(false);
            std::thread::sleep(ms(300));
            assert!(!waiting.is_finished(), "held too short");
            hands.hold(true);
            assert_eq!(waiting.join().unwrap(), Ok(()));
        });
        assert_eq!(*told.lock().unwrap(), [true, false, true]);

        progress.cancel().unwrap();
        hands.hold(false);
        assert_eq!(wait(&hands, ms(1500)), Err(Stopped::Cancelled));
    }
}
