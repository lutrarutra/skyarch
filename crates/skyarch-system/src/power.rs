//! Batteries, through UPower, and how the computer weighs speed against power, through
//! power-profiles-daemon (or tuned, which answers in its place). Both keep what is set.

use async_channel::Receiver;
use zbus::blocking::Connection;
use zbus::zvariant::OwnedObjectPath;

use crate::Error;
use crate::bus::{self, Of, Properties, ask, proxy, value};

const UPOWER: &str = "org.freedesktop.UPower";
const UPOWER_PATH: &str = "/org/freedesktop/UPower";
const DEVICE: &str = "org.freedesktop.UPower.Device";
/// All batteries that power the computer, as one.
const DISPLAY: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
const PROFILES: &str = "org.freedesktop.UPower.PowerProfiles";
const PROFILES_PATH: &str = "/org/freedesktop/UPower/PowerProfiles";

/// Everything about power, at one moment.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Power {
    /// The computer's own; none on a desktop.
    pub battery: Option<Battery>,
    /// Of a mouse, a keyboard, headphones.
    pub others: Vec<Other>,
    /// None without power-profiles-daemon, or on a computer it knows nothing to do for.
    pub profile: Option<Profile>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Battery {
    pub percent: u8,
    pub state: State,
    /// Until it's empty, or full, in minutes; 0 when unknown.
    pub minutes: u32,
    /// How much of what it held when it was new it can hold, in percent; 0 when unknown.
    pub health: u8,
    /// Whether it stops charging early to last longer; none where the computer can't. Of several,
    /// whether all that can do.
    pub spared: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Charging,
    Discharging,
    Full,
    /// Plugged in, but not charging now.
    Waiting,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Other {
    pub name: String,
    pub percent: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    /// `power-saver`, `balanced` or `performance`.
    pub now: String,
    /// Those the computer has.
    pub all: Vec<String>,
    /// Why `performance` is held back (`lap-detected`, `high-operating-temperature`), or empty.
    pub held_back: String,
}

/// UPower and power-profiles-daemon.
#[derive(Debug, Clone)]
pub struct Manager {
    bus: Connection,
}

impl Manager {
    pub fn new(bus: Connection) -> Manager {
        Manager { bus }
    }

    /// Over the system bus.
    pub fn system() -> Result<Manager, Error> {
        Ok(Manager::new(Connection::system()?))
    }

    /// What there is; a service that is missing is as a computer without what it's for.
    pub fn read(&self) -> Power {
        let (battery, others) = self.batteries().unwrap_or_default();
        Power {
            battery,
            others,
            profile: self.profile().ok(),
        }
    }

    /// [`read`](Self::read), now and after every change, until what it gave is dropped.
    pub fn watch(&self) -> Receiver<Power> {
        let manager = self.clone();
        bus::watch(
            &self.bus,
            &[Of::Service(UPOWER), Of::Service(PROFILES)],
            move || manager.read(),
        )
    }

    pub fn set_profile(&self, profile: &str) -> Result<(), Error> {
        proxy(&self.bus, PROFILES, PROFILES_PATH, PROFILES)
            .and_then(|profiles| bus::set(&profiles, "ActiveProfile", profile))
            .map_err(|error| Error::of(error, "power-profiles-daemon"))
    }

    /// Whether the batteries stop charging before they are full, to last longer: all that can,
    /// none if none can.
    pub fn spared(&self) -> Result<Option<bool>, Error> {
        let own = self.devices().map_err(|error| Error::of(error, "UPower"))?;
        Ok(spared(own.iter().map(|(_, device)| device)))
    }

    /// Has them do so, or not.
    pub fn set_spared(&self, spared: bool) -> Result<(), Error> {
        let set = || {
            for (path, device) in self.devices()? {
                if is_own(&device) && limit(&device).is_some() {
                    let device = proxy(&self.bus, UPOWER, path.as_str(), DEVICE)?;
                    ask::<()>(&device, "EnableChargeThreshold", &spared)?;
                }
            }
            Ok(())
        };
        set().map_err(|error: zbus::Error| Error::of(error, "UPower"))
    }

    fn all(&self, service: &str, path: &str, interface: &str) -> zbus::Result<Properties> {
        let object = proxy(&self.bus, service, path, "org.freedesktop.DBus.Properties")?;
        bus::get(&object, "GetAll", &(interface,))
    }

    fn profile(&self) -> zbus::Result<Profile> {
        let now = self.all(PROFILES, PROFILES_PATH, PROFILES)?;
        let all: Vec<Properties> = value(&now, "Profiles").unwrap_or_default();
        Ok(Profile {
            now: value(&now, "ActiveProfile").unwrap_or_default(),
            all: all.iter().filter_map(|one| value(one, "Profile")).collect(),
            held_back: value(&now, "PerformanceDegraded").unwrap_or_default(),
        })
    }

    /// Each of UPower's devices, with its properties.
    fn devices(&self) -> zbus::Result<Vec<(OwnedObjectPath, Properties)>> {
        let paths: Vec<OwnedObjectPath> = bus::get(
            &proxy(&self.bus, UPOWER, UPOWER_PATH, UPOWER)?,
            "EnumerateDevices",
            &(),
        )?;
        let devices = paths.into_iter().filter_map(|path| {
            // One that went in the meantime has none.
            let device = self.all(UPOWER, path.as_str(), DEVICE).ok()?;
            Some((path, device))
        });
        Ok(devices.collect())
    }

    fn batteries(&self) -> zbus::Result<(Option<Battery>, Vec<Other>)> {
        let mut own = Vec::new();
        let mut others = Vec::new();
        for (_, device) in self.devices()? {
            if is_own(&device) {
                own.push(device);
            } else if !is(&device, "PowerSupply")
                && let Some(percent) = percent(&device).filter(|_| is(&device, "IsPresent"))
            {
                others.push(Other {
                    name: value(&device, "Model").unwrap_or_default(),
                    percent,
                });
            }
        }
        others.sort_by(|a, b| a.name.cmp(&b.name));
        let battery = if own.is_empty() {
            None
        } else {
            Some(battery(&own, &self.all(UPOWER, DISPLAY, DEVICE)?))
        };
        Ok((battery, others))
    }
}

fn is(device: &Properties, name: &str) -> bool {
    value(device, name).unwrap_or(false)
}

/// Whether it is a battery that powers the computer.
fn is_own(device: &Properties) -> bool {
    const BATTERY: u32 = 2;
    is(device, "PowerSupply") && value(device, "Type") == Some(BATTERY) && is(device, "IsPresent")
}

/// Whether the battery stops charging early; none if it can't, or UPower is older than that.
fn limit(device: &Properties) -> Option<bool> {
    is(device, "ChargeThresholdSupported").then(|| is(device, "ChargeThresholdEnabled"))
}

/// Whether all of the computer's batteries that can do.
fn spared<'a>(devices: impl Iterator<Item = &'a Properties>) -> Option<bool> {
    let limits = devices.filter(|device| is_own(device)).filter_map(limit);
    limits.reduce(|all, one| all && one)
}

fn percent(device: &Properties) -> Option<u8> {
    let percent: f64 = value(device, "Percentage")?;
    Some(percent.round().clamp(0.0, 100.0) as u8)
}

/// The computer's batteries as one. The first gives the health, UPower the charge of all.
fn battery(own: &[Properties], together: &Properties) -> Battery {
    let state = match value::<u32>(together, "State") {
        Some(1) => State::Charging,
        Some(4) => State::Full,
        Some(5) => State::Waiting,
        _ => State::Discharging,
    };
    let seconds: i64 = match state {
        State::Charging => value(together, "TimeToFull"),
        State::Discharging => value(together, "TimeToEmpty"),
        State::Full | State::Waiting => None,
    }
    .unwrap_or(0);
    Battery {
        percent: percent(together).unwrap_or(0),
        state,
        minutes: u32::try_from(seconds / 60).unwrap_or(0),
        health: own
            .first()
            .and_then(|device| value::<f64>(device, "Capacity"))
            .map_or(0, |percent| percent.round().clamp(0.0, 100.0) as u8),
        spared: spared(own.iter()),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};

    use zbus::blocking::connection::Builder;
    use zbus::zvariant::{ObjectPath, OwnedValue, Value};
    use zbus::{fdo, interface};

    use super::*;

    const LAPTOP: &str = "/org/freedesktop/UPower/devices/battery_BAT0";
    const SECOND: &str = "/org/freedesktop/UPower/devices/battery_BAT1";
    const MOUSE: &str = "/org/freedesktop/UPower/devices/mouse";

    /// UPower, whose devices are what `GetAll` gives: neither has all properties in every version.
    struct Service;
    #[interface(name = "org.freedesktop.UPower")]
    impl Service {
        fn enumerate_devices(&self) -> Vec<OwnedObjectPath> {
            [
                LAPTOP,
                SECOND,
                MOUSE,
                "/org/freedesktop/UPower/devices/gone",
            ]
            .map(|path| ObjectPath::try_from(path).unwrap().into())
            .into()
        }
    }

    type Set = Arc<Mutex<Vec<String>>>;

    struct Device {
        kind: u32,
        supply: bool,
        percentage: f64,
        state: u32,
        set: Set,
    }
    #[interface(name = "org.freedesktop.UPower.Device")]
    impl Device {
        #[zbus(property, name = "Type")]
        fn kind(&self) -> u32 {
            self.kind
        }
        #[zbus(property)]
        fn power_supply(&self) -> bool {
            self.supply
        }
        #[zbus(property)]
        fn is_present(&self) -> bool {
            true
        }
        #[zbus(property)]
        fn percentage(&self) -> f64 {
            self.percentage
        }
        #[zbus(property)]
        fn state(&self) -> u32 {
            self.state
        }
        #[zbus(property)]
        fn time_to_empty(&self) -> i64 {
            7300
        }
        #[zbus(property)]
        fn capacity(&self) -> f64 {
            91.6
        }
        #[zbus(property)]
        fn model(&self) -> String {
            "Mouse".into()
        }
        #[zbus(property)]
        fn charge_threshold_supported(&self) -> bool {
            true
        }
        #[zbus(property)]
        fn charge_threshold_enabled(&self) -> bool {
            false
        }
        fn enable_charge_threshold(&self, on: bool) {
            self.set.lock().unwrap().push(format!("threshold {on}"));
        }
    }

    struct Profiles(Set);
    #[interface(name = "org.freedesktop.UPower.PowerProfiles")]
    impl Profiles {
        #[zbus(property)]
        fn active_profile(&self) -> String {
            "balanced".into()
        }
        #[zbus(property)]
        fn set_active_profile(&self, profile: String) -> fdo::Result<()> {
            if profile == "performance" {
                return Err(fdo::Error::AccessDenied("no".into()));
            }
            self.0.lock().unwrap().push(profile);
            Ok(())
        }
        #[zbus(property)]
        fn profiles(&self) -> Vec<Properties> {
            ["power-saver", "balanced"]
                .map(|name| {
                    let name = OwnedValue::try_from(Value::from(name)).unwrap();
                    Properties::from([("Profile".into(), name)])
                })
                .into()
        }
    }

    #[test]
    fn what_a_laptop_says() {
        let (theirs, ours) = UnixStream::pair().unwrap();
        let set = Set::default();
        let kept = set.clone();
        let serving = std::thread::spawn(move || {
            let device = |kind, supply, percentage, state| Device {
                kind,
                supply,
                percentage,
                state,
                set: kept.clone(),
            };
            Builder::async_io_unix_stream(theirs)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .serve_at(UPOWER_PATH, Service)
                .unwrap()
                .serve_at(LAPTOP, device(2, true, 50.0, 2))
                .unwrap()
                .serve_at(SECOND, device(2, true, 73.0, 2))
                .unwrap()
                .serve_at(MOUSE, device(5, false, 20.4, 2))
                .unwrap()
                .serve_at(DISPLAY, device(2, true, 61.5, 2))
                .unwrap()
                .serve_at(PROFILES_PATH, Profiles(kept.clone()))
                .unwrap()
                .build()
                .unwrap()
        });
        let bus = Builder::async_io_unix_stream(ours).p2p().build().unwrap();
        let _service = serving.join().unwrap();
        let manager = Manager::new(bus);
        let power = manager.read();
        let battery = power.battery.unwrap();
        assert_eq!((battery.percent, battery.state), (62, State::Discharging));
        assert_eq!((battery.minutes, battery.health), (121, 92));
        assert_eq!(battery.spared, Some(false));
        let mouse = Other {
            name: "Mouse".into(),
            percent: 20,
        };
        assert_eq!(power.others, [mouse]);
        let profile = power.profile.unwrap();
        assert_eq!(profile.now, "balanced");
        assert_eq!(profile.all, ["power-saver", "balanced"]);
        manager.set_spared(true).unwrap();
        manager.set_profile("power-saver").unwrap();
        // Of both batteries, not of the mouse.
        assert_eq!(
            *set.lock().unwrap(),
            ["threshold true", "threshold true", "power-saver"]
        );
        assert_eq!(manager.set_profile("performance"), Err(Error::Refused));
    }
}
