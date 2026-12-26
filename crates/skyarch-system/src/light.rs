//! How bright the built-in screen is, and the light under the keyboard's keys: the kernel says it,
//! and logind sets it for whoever sits at the computer. Nothing tells of a change; read it again.

use std::fs;
use std::path::{Path, PathBuf};

use zbus::blocking::Connection;

use crate::Error;
use crate::bus::proxy;

const LOGIND: &str = "org.freedesktop.login1";
/// The session of whoever asks.
const SESSION: &str = "/org/freedesktop/login1/session/auto";

/// Where the kernel lists its lights, by class.
const CLASSES: &str = "/sys/class";

/// A light whose brightness can be changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Light {
    /// `backlight` or `leds`: its class in sysfs, and logind's word for it.
    class: &'static str,
    name: String,
    dir: PathBuf,
    /// What 0 % is, in its own steps.
    least: u32,
    /// The eye sees half as much light as nearly the same: a percent of the screen's is a step of the root
    /// of so much, as the brightness keys count too (`brightnessctl -e4 -n2`).
    power: i32,
}

impl Light {
    /// The screen's; none on a computer without a screen of its own.
    pub fn screen() -> Option<Light> {
        Light::screen_in(Path::new(CLASSES))
    }

    /// The one under the keyboard's keys, by the name the kernel gives every one of them.
    pub fn keyboard() -> Option<Light> {
        Light::keyboard_in(Path::new(CLASSES))
    }

    fn screen_in(classes: &Path) -> Option<Light> {
        // Never fully dark: a black screen looks like a broken one.
        let lights = Light::all(classes, "backlight", 2, 4)
            .into_iter()
            .map(|light| {
                let read = |file| fs::read_to_string(light.dir.join(file)).unwrap_or_default();
                let kind = read("type").trim().to_owned();
                // The connector it belongs to, when the driver says so.
                let enabled = read("device/enabled").trim() == "enabled";
                (kind, enabled, light)
            });
        screen_of(lights.collect())
    }

    fn keyboard_in(classes: &Path) -> Option<Light> {
        Light::all(classes, "leds", 0, 1)
            .into_iter()
            .find(|light| is_keyboard_light(&light.name))
    }

    /// Every light of `class`, by name.
    fn all(classes: &Path, class: &'static str, least: u32, power: i32) -> Vec<Light> {
        let mut lights: Vec<Light> = fs::read_dir(classes.join(class))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| Light {
                class,
                name: entry.file_name().to_string_lossy().into_owned(),
                dir: entry.path(),
                least,
                power,
            })
            .collect();
        lights.sort_by(|a, b| a.name.cmp(&b.name));
        lights
    }

    fn number(&self, file: &str) -> Result<u32, Error> {
        let read = fs::read_to_string(self.dir.join(file)).ok();
        read.and_then(|text| text.trim().parse().ok())
            .ok_or_else(|| Error::Failed("The light doesn't say how bright it is.".into()))
    }

    /// From 0 to 100.
    pub fn percent(&self) -> Result<u32, Error> {
        let max = self.number("max_brightness")?;
        let (now, least) = (self.seen(self.number("brightness")?, max), self.floor(max));
        Ok(((now - least) / (1.0 - least) * 100.0)
            .round()
            .clamp(0.0, 100.0) as u32)
    }

    /// How bright so many of its steps look, from 0 to 1.
    fn seen(&self, raw: u32, max: u32) -> f64 {
        (f64::from(raw) / f64::from(max.max(1))).powf(1.0 / f64::from(self.power))
    }

    /// The same of the least it's set to.
    fn floor(&self, max: u32) -> f64 {
        self.seen(self.least.min(max / 2), max)
    }

    /// Sets it, over the system bus.
    pub fn set(&self, bus: &Connection, percent: u32) -> Result<(), Error> {
        let raw = self.raw(percent)?;
        proxy(bus, LOGIND, SESSION, "org.freedesktop.login1.Session")
            .and_then(|session| {
                session.call::<_, _, ()>("SetBrightness", &(self.class, self.name.as_str(), raw))
            })
            .map_err(|error| Error::of(error, "logind"))
    }

    fn raw(&self, percent: u32) -> Result<u32, Error> {
        let max = self.number("max_brightness")?;
        let least = self.floor(max);
        let seen = least + (1.0 - least) * f64::from(percent.min(100)) / 100.0;
        Ok((seen.powi(self.power) * f64::from(max)).round() as u32)
    }
}

/// The screen's among backlights given with their `type` and whether their connector is enabled. A
/// computer can have several: two ways to the same one, one of a second small screen above the
/// keyboard, of a GPU that isn't used, of a monitor. The kernel says which type to prefer
/// (Documentation/ABI/stable/sysfs-class-backlight): firmware, then platform, then raw.
fn screen_of<T>(lights: Vec<(String, bool, T)>) -> Option<T> {
    let order = |kind: &str| {
        ["firmware", "platform", "raw"]
            .iter()
            .position(|k| *k == kind)
            .unwrap_or(usize::MAX)
    };
    let best = lights
        .into_iter()
        .min_by_key(|(kind, enabled, _)| (order(kind), !enabled))?;
    Some(best.2)
}

/// Whether a LED is a keyboard's light: `kbd_backlight`, `tpacpi::kbd_backlight`.
fn is_keyboard_light(name: &str) -> bool {
    name.rsplit(':').next() == Some("kbd_backlight")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_percentage_and_back() {
        let all = std::env::temp_dir().join(format!("skyarch-light-{}", std::process::id()));
        assert_eq!(Light::screen_in(&all), None);
        assert_eq!(Light::keyboard_in(&all), None);
        let light = |path: &str, max: &str, now: &str| {
            let dir = all.join(path);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("max_brightness"), max).unwrap();
            fs::write(dir.join("brightness"), now).unwrap();
        };
        light("backlight/intel_backlight", "96000\n", "48000\n");
        let screen = Light::screen_in(&all).unwrap();
        // Half the light looks like much more than half.
        assert_eq!(screen.percent(), Ok(83));
        assert_eq!((screen.raw(0), screen.raw(100)), (Ok(2), Ok(96000)));
        for percent in 0..=100 {
            light(
                "backlight/intel_backlight",
                "96000",
                &screen.raw(percent).unwrap().to_string(),
            );
            assert!(
                screen.percent().unwrap().abs_diff(percent) <= 1,
                "{percent}"
            );
        }
        // Few steps, as of an old laptop, and darker than it's ever set to.
        light("backlight/intel_backlight", "7", "0");
        assert_eq!(screen.percent(), Ok(0));
        assert_eq!((screen.raw(0), screen.raw(100)), (Ok(2), Ok(7)));
        light("backlight/intel_backlight", "1", "1");
        assert_eq!((screen.percent(), screen.raw(100)), (Ok(100), Ok(1)));
        light("leds/input3::capslock", "1\n", "0\n");
        light("leds/kbd_backlight", "255\n", "0\n");
        let keyboard = Light::keyboard_in(&all).unwrap();
        assert_eq!(keyboard.name, "kbd_backlight");
        // The keys' light may go out.
        assert_eq!((keyboard.raw(50), keyboard.raw(0)), (Ok(128), Ok(0)));
        fs::remove_dir_all(&all).unwrap();
    }

    #[test]
    fn the_screens_backlight_is_the_one_the_kernel_prefers() {
        let screen = |list: &[(&str, bool, &'static str)]| {
            screen_of(
                list.iter()
                    .map(|(kind, on, name)| ((*kind).to_owned(), *on, *name))
                    .collect(),
            )
        };
        // A second small screen's, first by name.
        assert_eq!(
            screen(&[
                ("raw", true, "228600000.dsi.0"),
                ("platform", false, "panel")
            ]),
            Some("panel")
        );
        assert_eq!(
            screen(&[
                ("raw", true, "intel_backlight"),
                ("firmware", false, "acpi_video0")
            ]),
            Some("acpi_video0")
        );
        // Of the same type, the one whose connector is on: not an unused GPU's or a monitor's.
        assert_eq!(
            screen(&[
                ("raw", false, "amdgpu_bl0"),
                ("raw", false, "ddcci4"),
                ("raw", true, "intel_backlight")
            ]),
            Some("intel_backlight")
        );
        // With the lid closed none is: the first, as ever.
        assert_eq!(
            screen(&[("", false, "new"), ("raw", false, "amdgpu_bl1")]),
            Some("amdgpu_bl1")
        );
        assert_eq!(screen(&[]), None);
    }

    #[test]
    fn a_keyboards_light_is_known_by_its_name() {
        assert!(is_keyboard_light("kbd_backlight"));
        assert!(is_keyboard_light("tpacpi::kbd_backlight"));
        assert!(!is_keyboard_light("input3::capslock"));
    }
}
