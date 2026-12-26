//! Networks, through NetworkManager: what is in range, what is known, joining and leaving. It
//! keeps the passwords and joins again by itself after a restart.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::fmt;
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use async_io::Timer;
use futures_lite::{FutureExt, StreamExt};
use zbus::blocking::Connection;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::{MatchRule, MessageStream};

use crate::bus::{self, Objects, Of, Properties, ask, proxy, value};
use crate::{Error, Secret};

const NM: &str = "org.freedesktop.NetworkManager";
const ROOT: &str = "/org/freedesktop/NetworkManager";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const WIRED: &str = "org.freedesktop.NetworkManager.Device.Wired";
const POINT: &str = "org.freedesktop.NetworkManager.AccessPoint";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const PROFILE: &str = "org.freedesktop.NetworkManager.Settings.Connection";
const IP4: &str = "org.freedesktop.NetworkManager.IP4Config";
/// Under which all its objects are.
const TREE: &str = "/org/freedesktop";
/// The groups of a connection's settings about Wi-Fi, and about its password.
const WIFI: &str = "802-11-wireless";
const KEYS: &str = "802-11-wireless-security";
/// Where an update of a connection goes (`NMSettingsUpdate2Flags`).
const TO_DISK: u32 = 0x1;
const IN_MEMORY: u32 = 0x2;
/// The flags of a password that NetworkManager doesn't keep itself: another program does, or it's
/// asked for each time (`NMSettingSecretFlags`).
const NOT_KEPT: u32 = 0x1 | 0x2;
/// The first of a card's states in which it can be used (`NMDeviceState`).
const DISCONNECTED: u32 = 30;
/// NetworkManager as an [`Error`] names it.
const NAME: &str = "NetworkManager";
/// The longest that joining may take: the password, then an address.
const JOINING: Duration = Duration::from_secs(60);

/// How long a stopped join waits for what NetworkManager is still doing, to undo it.
const UNDOING: Duration = Duration::from_secs(2);
/// How long a card may be without a network on its way from one to another.
const BETWEEN: Duration = Duration::from_secs(1);

/// A connection's settings, by group.
type Settings = HashMap<String, Properties>;
type NewSettings<'a> = HashMap<&'a str, HashMap<&'a str, Value<'a>>>;

/// Everything about the networks, at one moment.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Networks {
    /// None without a Wi-Fi card.
    pub wifi: Option<Wifi>,
    pub wired: Vec<Wired>,
    pub internet: Internet,
    /// Where a network that wants a page filled in first ([`Internet::Portal`]) shows it: any
    /// plain page, in whose place it puts its own. Empty when NetworkManager doesn't look.
    pub portal: String,
}

/// Whether the internet answers, as NetworkManager last found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Internet {
    #[default]
    Unknown,
    None,
    /// The network wants a page filled in first.
    Portal,
    Limited,
    Full,
}

/// Whether something may be fetched by itself now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Open,
    /// What is fetched may cost something: the person's word for it, or a phone's connection.
    Metered,
    None,
}

/// How the computer reaches the internet now, as NetworkManager says; none without NetworkManager.
pub fn way(bus: &Connection) -> Way {
    const CONNECTED_GLOBAL: u32 = 70;
    // `NMMetered`: yes, and a guess that it is.
    const YES: [u32; 2] = [1, 3];
    let all: Properties = proxy(bus, NM, ROOT, "org.freedesktop.DBus.Properties")
        .and_then(|manager| bus::get(&manager, "GetAll", &(NM,)))
        .unwrap_or_default();
    match (value(&all, "State"), value(&all, "Metered")) {
        (Some(CONNECTED_GLOBAL), Some(metered)) if YES.contains(&metered) => Way::Metered,
        (Some(CONNECTED_GLOBAL), _) => Way::Open,
        _ => Way::None,
    }
}

/// What a glance at the bar tells: how the computer is on a network now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Glance {
    pub by: By,
    pub internet: Internet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum By {
    /// The computer has neither a Wi-Fi card nor a port for a cable that NetworkManager may use.
    #[default]
    Nothing,
    /// There is no cable, and Wi-Fi is off.
    Off,
    /// There is no cable, and no Wi-Fi network is in use.
    Offline,
    Joining,
    Cable,
    /// With its strength in bars, 1 to 4.
    Wifi(u8),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Wifi {
    pub on: bool,
    /// False when a key or a switch of the computer turned it off.
    pub allowed: bool,
    /// Whether NetworkManager can use the card now: false while it is off or starting.
    pub ready: bool,
    /// Whether the card can't be used for want of its firmware.
    pub no_firmware: bool,
    /// Those in range: the one in use, the known, then by strength.
    pub networks: Vec<Network>,
    /// The known that are out of range, by name.
    pub away: Vec<Known>,
    device: String,
    /// When the last scan ended, in milliseconds since the start.
    scanned: i64,
}

/// A Wi-Fi network in range: all access points of one name and kind of security.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Network {
    pub name: String,
    ssid: Vec<u8>,
    pub security: Security,
    /// In percent, of its strongest access point.
    pub strength: u8,
    /// Whether it's in the 5 or 6 GHz bands, on its strongest access point.
    pub fast: bool,
    pub known: Option<Known>,
    pub link: Link,
    /// While connected.
    pub address: Address,
    point: String,
}

impl Network {
    /// The same for the same network from one reading to the next.
    pub fn id(&self) -> String {
        let ssid: String = self.ssid.iter().map(|byte| format!("{byte:02x}")).collect();
        format!("{ssid}-{:?}", self.security)
    }

    /// The strength in bars, 1 to 4.
    pub fn bars(&self) -> u8 {
        bars(self.strength)
    }
}

fn bars(strength: u8) -> u8 {
    match strength {
        0..25 => 1,
        25..50 => 2,
        50..75 => 3,
        _ => 4,
    }
}

/// How a network checks who joins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Security {
    Open,
    /// Open, but encrypted (OWE).
    Encrypted,
    /// A password: WPA2, or WPA2 and WPA3 together.
    Password,
    /// A password, WPA3 alone.
    Wpa3,
    /// A name and a password or a certificate each (802.1X), as companies and universities have.
    Enterprise,
    /// WEP: broken long ago.
    Wep,
}

impl Security {
    pub fn wants_password(self) -> bool {
        matches!(self, Security::Password | Security::Wpa3)
    }

    /// Whether `password` can be one here: WPA2 has 8 to 63 characters, or a key of 64 digits.
    pub fn takes(self, password: &str) -> bool {
        match self {
            Security::Password => {
                (8..=63).contains(&password.len())
                    || (password.len() == 64 && password.bytes().all(|c| c.is_ascii_hexdigit()))
            }
            Security::Wpa3 => !password.is_empty(),
            _ => password.is_empty(),
        }
    }

    /// Whether [`Manager::join`] can join one that isn't known yet.
    pub fn can_be_joined(self) -> bool {
        !matches!(self, Security::Enterprise | Security::Wep)
    }

    /// From an access point's `Flags`, `WpaFlags` and `RsnFlags`.
    fn of(flags: u32, wpa: u32, rsn: u32) -> Security {
        const PRIVACY: u32 = 0x1;
        const PSK: u32 = 0x100;
        const EAP: u32 = 0x200;
        const SAE: u32 = 0x400;
        const OWE: u32 = 0x800;
        const EAP_SUITE_B: u32 = 0x2000;
        let both = wpa | rsn;
        if both & PSK != 0 {
            Security::Password
        } else if both & SAE != 0 {
            Security::Wpa3
        } else if both & (EAP | EAP_SUITE_B) != 0 {
            Security::Enterprise
        } else if both & OWE != 0 {
            Security::Encrypted
        } else if flags & PRIVACY != 0 {
            Security::Wep
        } else {
            Security::Open
        }
    }

    /// From a known connection's `key-mgmt`.
    fn kept(key_mgmt: Option<&str>) -> Security {
        match key_mgmt {
            None => Security::Open,
            Some("owe") => Security::Encrypted,
            Some("wpa-psk") => Security::Password,
            Some("sae") => Security::Wpa3,
            Some("none" | "ieee8021x") => Security::Wep,
            Some(_) => Security::Enterprise,
        }
    }

    /// Whether a connection kept for `self` also joins `other`: a WPA2 password joins WPA3.
    fn fits(self, other: Security) -> bool {
        let password = |security: Security| security.wants_password();
        self == other || (password(self) && password(other))
    }
}

/// A network that NetworkManager has the settings of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    pub name: String,
    /// Whether it's joined by itself when in range.
    pub by_itself: bool,
    /// Whether it doesn't tell its name: it may be in range without being seen.
    pub hidden: bool,
    pub security: Security,
    path: String,
    /// Every connection of that name; other programs may have made several.
    all: Vec<String>,
}

impl Known {
    /// The same for the same network from one reading to the next.
    pub fn id(&self) -> String {
        format!("known-{}", self.path)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Link {
    #[default]
    Off,
    Joining,
    On,
}

/// A network card with a cable, or a virtual one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wired {
    /// The interface's name, as in `enp3s0`.
    pub name: String,
    pub cable: bool,
    /// In Mbit/s; 0 when unknown.
    pub speed: u32,
    pub link: Link,
    pub address: Address,
    device: String,
}

/// IPv4: empty where there is none.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Address {
    pub address: String,
    pub router: String,
    pub names: Vec<String>,
}

/// Why a network couldn't be joined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotJoined {
    /// Another password may do.
    Password,
    /// It's no longer in range, or its name is wrong.
    NotFound,
    /// It let us in, but gave no address.
    NoAddress,
    TooSlow,
    /// Something else was joined instead, or the person stopped it.
    Stopped,
    Other(Error),
}

impl fmt::Display for NotJoined {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            NotJoined::Password => "The network didn't accept the password.",
            NotJoined::NotFound => "The network isn't in range.",
            NotJoined::NoAddress => "The network gave no address.",
            NotJoined::TooSlow => "The network didn't answer in time.",
            NotJoined::Stopped => "Joining was stopped.",
            NotJoined::Other(error) => return error.fmt(f),
        })
    }
}

impl NotJoined {
    /// Where there is no password, it can't have been the password.
    fn for_one_with(self, security: Security) -> NotJoined {
        match self {
            NotJoined::Password if !security.wants_password() => unknown(),
            why => why,
        }
    }
}

fn unknown() -> NotJoined {
    NotJoined::Other(Error::Failed("The network couldn't be joined.".into()))
}

impl<E: Into<Error>> From<E> for NotJoined {
    fn from(error: E) -> NotJoined {
        NotJoined::Other(Error::of(error, NAME))
    }
}

/// Dropped, it stops the join that has its [`Stop`].
#[derive(Debug)]
pub struct Stopper {
    _alive: Sender<()>,
}

/// Tells a join that nobody wants it anymore.
#[derive(Debug, Clone)]
pub struct Stop(Receiver<()>);

impl Stop {
    async fn asked(&self) {
        // Nothing is ever sent: it ends when the other side is dropped.
        let _ = self.0.recv().await;
    }
}

pub fn stopper() -> (Stopper, Stop) {
    let (alive, stop) = async_channel::bounded(1);
    (Stopper { _alive: alive }, Stop(stop))
}

/// NetworkManager.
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

    pub fn read(&self) -> Result<Networks, Error> {
        let read = || -> zbus::Result<Networks> {
            let objects = Objects::read(&self.bus, NM, TREE)?;
            Ok(networks(&objects, &self.profiles(&objects)?))
        };
        read().map_err(|error| Error::of(error, NAME))
    }

    /// The Wi-Fi connections it has.
    fn profiles(&self, objects: &Objects) -> zbus::Result<Vec<Profile>> {
        let mut profiles = Vec::new();
        for path in objects.with(PROFILE) {
            match self.settings(path.as_str()) {
                Ok(settings) => profiles.extend(Profile::of(path.as_str(), &settings)),
                // Nor will it for the next.
                Err(error) if bus::is_silence(&error) => return Err(error),
                // One that went in the meantime isn't known anymore.
                Err(_) => {}
            }
        }
        Ok(profiles)
    }

    /// [`read`](Self::read), now and after every change, until what it gave is dropped.
    pub fn watch(&self) -> Receiver<Result<Networks, Error>> {
        let manager = self.clone();
        bus::watch(&self.bus, &[Of::Service(NM)], move || manager.read())
    }

    /// The [`Glance`], now and whenever it differs, until what it gave is dropped. It asks for no
    /// connection's settings, so it costs little to have all the time.
    pub fn glances(&self) -> Receiver<Result<Glance, Error>> {
        let bus = self.bus.clone();
        bus::watch(&self.bus, &[Of::Service(NM)], move || {
            let objects = Objects::read(&bus, NM, TREE);
            objects
                .map(|objects| glance(&objects))
                .map_err(|error| Error::of(error, NAME))
        })
    }

    /// Turns Wi-Fi on or off. NetworkManager keeps that over a restart.
    pub fn set_wifi(&self, on: bool) -> Result<(), Error> {
        proxy(&self.bus, NM, ROOT, NM)
            .and_then(|manager| bus::set(&manager, "WirelessEnabled", on))
            .map_err(|error| Error::of(error, NAME))
    }

    /// Looks for networks again; what it finds comes from [`watch`](Self::watch). NetworkManager
    /// refuses when it did so a moment ago, which is as good.
    pub fn scan(&self, wifi: &Wifi) -> Result<(), Error> {
        let nothing: HashMap<&str, Value<'_>> = HashMap::new();
        let asked: zbus::Result<()> = proxy(&self.bus, NM, &wifi.device, WIRELESS)
            .and_then(|device| bus::get(&device, "RequestScan", &(nothing,)));
        match asked {
            Err(zbus::Error::MethodError(name, ..)) if name.ends_with(".NotAllowed") => Ok(()),
            asked => asked.map_err(|error| Error::of(error, NAME)),
        }
    }

    /// Joins a network and waits until it's joined or not. A known one needs no password; one
    /// given takes the place of the one kept, once it was accepted. A new network that couldn't be
    /// joined isn't kept, nor is one that was stopped.
    pub fn join(
        &self,
        wifi: &Wifi,
        network: &Network,
        password: Option<&Secret>,
        stop: &Stop,
    ) -> Result<(), NotJoined> {
        let join = || match &network.known {
            Some(known) => self.join_kept(
                &wifi.device,
                &network.point,
                &known.path,
                password,
                false,
                stop,
            ),
            None => {
                let settings = new_wifi(&network.ssid, network.security, password, false);
                self.add(settings, &wifi.device, &network.point, stop)
            }
        };
        join().map_err(|why| why.for_one_with(network.security))
    }

    /// Joins a known network that isn't seen, as [`join`](Self::join) does: a hidden one.
    pub fn join_known(
        &self,
        wifi: &Wifi,
        known: &Known,
        password: Option<&Secret>,
        stop: &Stop,
    ) -> Result<(), NotJoined> {
        self.join_kept(&wifi.device, "/", &known.path, password, true, stop)
            .map_err(|why| why.for_one_with(known.security))
    }

    /// Joins a network that doesn't tell its name, as [`join`](Self::join) does. One that is known
    /// already stays one connection, with the new password.
    pub fn join_hidden(
        &self,
        wifi: &Wifi,
        name: &str,
        security: Security,
        password: Option<&Secret>,
        stop: &Stop,
    ) -> Result<(), NotJoined> {
        let objects = Objects::read(&self.bus, NM, TREE)?;
        let kept = self
            .profiles(&objects)?
            .into_iter()
            .filter(|kept| kept.ssid == name.as_bytes() && kept.security.fits(security))
            .max_by_key(|kept| kept.used);
        match kept {
            Some(kept) => self.join_kept(&wifi.device, "/", &kept.known.path, password, true, stop),
            None => {
                let settings = new_wifi(name.as_bytes(), security, password, true);
                self.add(settings, &wifi.device, "/", stop)
            }
        }
        .map_err(|why| why.for_one_with(security))
    }

    /// Joins with the connection at `path`. What is new about it is only tried, in
    /// NetworkManager's memory: the password on disk may still be the right one.
    fn join_kept(
        &self,
        device: &str,
        point: &str,
        path: &str,
        password: Option<&Secret>,
        hidden: bool,
        stop: &Stop,
    ) -> Result<(), NotJoined> {
        let mut heard = self.listen()?;
        let used = self.used_on(device);
        let before = self.attempt(path, password, hidden)?;
        let body = (
            ObjectPath::try_from(path)?.into_owned(),
            ObjectPath::try_from(device)?.into_owned(),
            ObjectPath::try_from(point)?.into_owned(),
        );
        let answer = bus::asking(&self.bus, (NM, ROOT, NM), "ActivateConnection", body);
        let late = (used.clone(), path.to_owned(), device.to_owned());
        let joined = self
            .unless_stopped(answer, stop, device, move |manager, active, since| {
                let (used, path, device) = late;
                let _ = manager.deactivate(&active);
                // Else below, once the password is the one before.
                if let Some(since) = since {
                    manager.go_back(last_but(since, &path).unwrap_or(used), &path, &device);
                }
            })
            .and_then(|active| self.joined(&mut heard, &active, device, stop));
        match before {
            Some(_) if joined.is_ok() => self.write(path, Settings::new(), TO_DISK)?,
            Some(before) => {
                // What failed is what the person should hear of, not this.
                let _ = self.write(path, before, TO_DISK);
            }
            None => {}
        }
        if joined.is_err() {
            self.go_back(used, path, device);
        }
        joined
    }

    /// Changes a connection in memory only, and gives what it was, secrets included; none when
    /// there is nothing to change.
    fn attempt(
        &self,
        path: &str,
        password: Option<&Secret>,
        hidden: bool,
    ) -> zbus::Result<Option<Settings>> {
        let mut before = self.settings(path)?;
        let was_hidden = |group: &Properties| value(group, "hidden").unwrap_or(false);
        let hide = hidden && !before.get(WIFI).is_some_and(was_hidden);
        if password.is_none() && !hide {
            return Ok(None);
        }
        let mut settings = self.settings(path)?;
        if hide {
            let group = settings.entry(WIFI.into()).or_default();
            group.insert("hidden".into(), OwnedValue::from(true));
        }
        if let Some(password) = password {
            let secret = OwnedValue::try_from(Value::from(password.reveal()))?;
            let group = settings.entry(KEYS.into()).or_default();
            group.insert("psk".into(), secret);
            // Kept by NetworkManager, wherever it was before.
            let flags = group.insert("psk-flags".into(), OwnedValue::from(0u32));
            let flags = flags.and_then(|flags| u32::try_from(flags).ok());
            let kept: zbus::Result<Settings> = ask(
                &proxy(&self.bus, NM, path, PROFILE)?,
                "GetSecrets",
                &(KEYS,),
            );
            match kept {
                Ok(mut kept) => before
                    .entry(KEYS.into())
                    .or_default()
                    .extend(kept.remove(KEYS).unwrap_or_default()),
                // Another program keeps it, or nobody does; then it stays so.
                Err(_) if flags.unwrap_or(0) & NOT_KEPT != 0 => {}
                Err(zbus::Error::MethodError(name, ..)) if name.ends_with(".NoSecrets") => {}
                // It couldn't be put back if the new one is wrong.
                Err(error) => return Err(error),
            }
        }
        self.write(path, settings, IN_MEMORY)?;
        Ok(Some(before))
    }

    /// Leaves the Wi-Fi network in use; none is joined by itself until the next start or join.
    pub fn leave(&self, wifi: &Wifi) -> Result<(), Error> {
        self.disconnect(&wifi.device)
    }

    /// Connects or disconnects a card with a cable.
    pub fn set_wired(&self, wired: &Wired, on: bool) -> Result<(), Error> {
        if !on {
            return self.disconnect(&wired.device);
        }
        // "/": the connection that fits best.
        self.activate("/", &wired.device, "/")
            .map(drop)
            .map_err(|error| Error::of(error, NAME))
    }

    fn disconnect(&self, device: &str) -> Result<(), Error> {
        proxy(&self.bus, NM, device, DEVICE)
            .and_then(|device| ask(&device, "Disconnect", &()))
            .map_err(|error| Error::of(error, NAME))
    }

    /// Forgets a network and its password: every connection of that name, or it would come back.
    pub fn forget(&self, known: &Known) -> Result<(), Error> {
        known
            .all
            .iter()
            .try_for_each(|path| self.delete(path))
            .map_err(|error| Error::of(error, NAME))
    }

    /// Whether a known network is joined by itself.
    pub fn set_by_itself(&self, known: &Known, by_itself: bool) -> Result<(), Error> {
        let set = |path: &String| {
            // Without the secrets, which NetworkManager keeps where an update has none.
            let mut settings = self.settings(path)?;
            let group = settings.entry("connection".into()).or_default();
            group.insert("autoconnect".into(), OwnedValue::from(by_itself));
            self.write(path, settings, TO_DISK)
        };
        known
            .all
            .iter()
            .try_for_each(set)
            .map_err(|error| Error::of(error, NAME))
    }

    fn settings(&self, path: &str) -> zbus::Result<Settings> {
        bus::get(&proxy(&self.bus, NM, path, PROFILE)?, "GetSettings", &())
    }

    fn delete(&self, path: &str) -> zbus::Result<()> {
        ask(&proxy(&self.bus, NM, path, PROFILE)?, "Delete", &())
    }

    /// Replaces a connection's settings; empty ones are those it has now.
    fn write(&self, path: &str, settings: Settings, flags: u32) -> zbus::Result<()> {
        let nothing: HashMap<&str, Value<'_>> = HashMap::new();
        let _: Properties = ask(
            &proxy(&self.bus, NM, path, PROFILE)?,
            "Update2",
            &(settings, flags, nothing),
        )?;
        Ok(())
    }

    fn activate(&self, profile: &str, device: &str, point: &str) -> zbus::Result<OwnedObjectPath> {
        ask(
            &proxy(&self.bus, NM, ROOT, NM)?,
            "ActivateConnection",
            &(
                ObjectPath::try_from(profile)?,
                ObjectPath::try_from(device)?,
                ObjectPath::try_from(point)?,
            ),
        )
    }

    /// Adds a connection and joins it; one that couldn't be joined goes again.
    fn add(
        &self,
        mut settings: NewSettings<'_>,
        device: &str,
        point: &str,
        stop: &Stop,
    ) -> Result<(), NotJoined> {
        let mut heard = self.listen()?;
        let used = self.used_on(device);
        let manager = proxy(&self.bus, NM, ROOT, NM)?;
        // Networks of the whole computer may need an administrator; one's own don't.
        let may: HashMap<String, String> = bus::get(&manager, "GetPermissions", &())?;
        if may
            .get("org.freedesktop.NetworkManager.settings.modify.system")
            .is_some_and(|may| may != "yes")
            && let Ok(user) = std::env::var("USER")
        {
            let own = Value::from(vec![format!("user:{user}:")]);
            settings
                .entry("connection")
                .or_default()
                .insert("permissions", own);
        }
        // In memory only, so that nothing of it is left if this program ends too.
        let options = HashMap::from([("persist", Value::from("memory"))]);
        let body = (
            owned(settings)?,
            ObjectPath::try_from(device)?.into_owned(),
            ObjectPath::try_from(point)?.into_owned(),
            owned_group(options)?,
        );
        let answer = bus::asking(&self.bus, (NM, ROOT, NM), "AddAndActivateConnection2", body);
        type Added = (OwnedObjectPath, OwnedObjectPath, Properties);
        let before = (used.clone(), device.to_owned());
        let undo = move |manager: &Manager, (profile, active, _): Added, since: Option<_>| {
            let (used, device) = before;
            let used = last_but(since.unwrap_or_default(), profile.as_str()).unwrap_or(used);
            let _ = manager.deactivate(&active);
            let _ = manager.delete(profile.as_str());
            manager.go_back(used, profile.as_str(), &device);
        };
        let (profile, active, _) = self.unless_stopped(answer, stop, device, undo)?;
        let joined = self.joined(&mut heard, &active, device, stop);
        if joined.is_err() {
            // What failed is what the person should hear of, not this.
            let _ = self.delete(profile.as_str());
            self.go_back(used, profile.as_str(), device);
        } else {
            self.write(profile.as_str(), Settings::new(), TO_DISK)?;
        }
        joined
    }

    /// What was asked for, unless it's stopped until then: NetworkManager may be waiting for a
    /// person that polkit asks. What still comes of it is undone. When that is only after this
    /// returned, the person may have joined something else on `device` meanwhile: `undo` then hears
    /// what was in use there since, in order.
    fn unless_stopped<T: Send + 'static>(
        &self,
        answer: Receiver<zbus::Result<T>>,
        stop: &Stop,
        device: &str,
        undo: impl FnOnce(&Manager, T, Option<Uses>) + Send + 'static,
    ) -> Result<T, NotJoined> {
        let stopped = async {
            stop.asked().await;
            None
        };
        let answered = stopped.or(async { answer.recv().await.ok() });
        if let Some(answer) = async_io::block_on(answered) {
            return Ok(answer?);
        }
        let soon = async {
            Timer::after(UNDOING).await;
            None
        };
        match async_io::block_on(async { Some(answer.recv().await) }.or(soon)) {
            Some(Ok(Ok(done))) => undo(self, done, None),
            Some(_) => {}
            // Nobody waits for it here; should this program end first, polkit gives up too.
            None => {
                let (manager, device) = (self.clone(), device.to_owned());
                let thread = std::thread::Builder::new().name("undo".into());
                let _ = thread.spawn(move || {
                    if let (Ok(Ok(done)), since) = manager.used_until(&answer, &device) {
                        undo(&manager, done, Some(since));
                    }
                });
            }
        }
        Err(NotJoined::Stopped)
    }

    /// The connection that a card uses now, or tries to.
    fn used_on(&self, device: &str) -> Option<String> {
        let objects = Objects::read(&self.bus, NM, TREE).ok()?;
        let active: OwnedObjectPath = objects.get(device, DEVICE, "ActiveConnection")?;
        let profile: OwnedObjectPath = objects.get(active.as_str(), ACTIVE, "Connection")?;
        Some(profile.to_string())
    }

    /// Waits for `answer`, and gives with it what was in use on `device` until then, in order.
    fn used_until<T>(
        &self,
        answer: &Receiver<T>,
        device: &str,
    ) -> (Result<T, async_channel::RecvError>, Uses) {
        let mut heard = self.listen().ok();
        let mut since = Uses::new();
        loop {
            let now = self.used_on(device);
            if since.last().is_none_or(|(_, last)| *last != now) {
                since.push((Instant::now(), now));
            }
            let changed = async {
                if let Some(heard) = &mut heard
                    && heard.next().await.is_some()
                {
                    return None;
                }
                std::future::pending().await
            };
            let answered = async { Some(answer.recv().await) };
            if let Some(answer) = async_io::block_on(answered.or(changed)) {
                return (answer, lasting(since, Instant::now()));
            }
        }
    }

    /// Joins again what was in use before a try with the connection `tried`, unless something else
    /// is by now: otherwise a wrong password would leave the computer offline.
    fn go_back(&self, used: Option<String>, tried: &str, device: &str) {
        let Some(used) = used else { return };
        if self.used_on(device).is_none_or(|now| now == tried) {
            // What failed is what the person should hear of, not this.
            let _ = self.activate(&used, device, "/");
        }
    }

    /// Ends an activation. The card may join another network by itself then.
    fn deactivate(&self, active: &OwnedObjectPath) -> zbus::Result<()> {
        ask(
            &proxy(&self.bus, NM, ROOT, NM)?,
            "DeactivateConnection",
            &(active,),
        )
    }

    /// The state changes of devices and connections, from now on.
    fn listen(&self) -> zbus::Result<MessageStream> {
        let rule = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(NM)?
            .member("StateChanged")?
            .build();
        async_io::block_on(MessageStream::for_match_rule(
            rule,
            self.bus.inner(),
            Some(256),
        ))
    }

    /// Waits until the active connection at `active` is up, or why it isn't.
    fn joined(
        &self,
        heard: &mut MessageStream,
        active: &OwnedObjectPath,
        device: &str,
        stop: &Stop,
    ) -> Result<(), NotJoined> {
        let mut until = Instant::now() + JOINING;
        let mut over = false;
        loop {
            let stopped = async {
                stop.asked().await;
                Err(())
            };
            let late = async {
                Timer::at(until).await;
                Ok(None)
            };
            let next = stopped.or(async { Ok(heard.next().await) }).or(late);
            let Ok(message) = async_io::block_on(next) else {
                let _ = self.deactivate(active);
                return Err(NotJoined::Stopped);
            };
            let Some(message) = message else {
                if over {
                    return Err(unknown());
                }
                // No answer is no reason to keep trying behind the person's back.
                let _ = self.deactivate(active);
                return Err(NotJoined::TooSlow);
            };
            let message = message?;
            let header = message.header();
            let (Some(path), Some(interface)) = (header.path(), header.interface()) else {
                continue;
            };
            let body = message.body();
            match interface.as_str() {
                ACTIVE if path.as_str() == active.as_str() => {
                    let (state, reason): (u32, u32) = body.deserialize()?;
                    match state {
                        2 => return Ok(()),
                        4 => match gone(reason) {
                            Some(why) => return Err(why),
                            // Its device says more, before or after; but it may say nothing.
                            None => {
                                over = true;
                                until = Instant::now() + Duration::from_secs(2);
                            }
                        },
                        _ => {}
                    }
                }
                DEVICE if path.as_str() == device => {
                    let (state, _, reason): (u32, u32, u32) = body.deserialize()?;
                    const FAILED: u32 = 120;
                    if state == FAILED {
                        return Err(failed(reason));
                    }
                }
                _ => {}
            }
        }
    }
}

/// Why a connection ended (`NMActiveConnectionStateReason`); none where its device says it better.
fn gone(reason: u32) -> Option<NotJoined> {
    match reason {
        2 | 11 => Some(NotJoined::Stopped),
        5 => Some(NotJoined::NoAddress),
        6 => Some(NotJoined::TooSlow),
        9 | 10 => Some(NotJoined::Password),
        _ => None,
    }
}

/// Why a device failed (`NMDeviceStateReason`).
fn failed(reason: u32) -> NotJoined {
    match reason {
        // No secrets: with nobody to ask for others, that's a password that was refused. The
        // supplicant giving up is mostly the same, seen from the other side.
        7..=11 => NotJoined::Password,
        5 | 15..=17 => NotJoined::NoAddress,
        53 => NotJoined::NotFound,
        _ => unknown(),
    }
}

/// The settings of a Wi-Fi network that isn't known yet; NetworkManager fills in the rest.
fn new_wifi<'a>(
    ssid: &'a [u8],
    security: Security,
    password: Option<&'a Secret>,
    hidden: bool,
) -> NewSettings<'a> {
    let mut wireless = HashMap::from([("ssid", Value::from(ssid.to_vec()))]);
    if hidden {
        wireless.insert("hidden", Value::from(true));
    }
    let mut settings = HashMap::from([
        (
            "connection",
            HashMap::from([
                ("id", Value::from(named(ssid))),
                ("type", Value::from("802-11-wireless")),
            ]),
        ),
        ("802-11-wireless", wireless),
    ]);
    let key_mgmt = match security {
        Security::Password => "wpa-psk",
        Security::Wpa3 => "sae",
        Security::Encrypted => "owe",
        // The others can't be joined from here, and NetworkManager says why.
        Security::Open | Security::Enterprise | Security::Wep => return settings,
    };
    let mut keys = HashMap::from([("key-mgmt", Value::from(key_mgmt))]);
    if let Some(password) = password {
        keys.insert("psk", Value::from(password.reveal()));
    }
    settings.insert("802-11-wireless-security", keys);
    settings
}

/// The same settings, borrowing nothing.
fn owned(settings: NewSettings<'_>) -> zbus::zvariant::Result<Settings> {
    let mut all = Settings::new();
    for (name, group) in settings {
        all.insert(name.to_owned(), owned_group(group)?);
    }
    Ok(all)
}

fn owned_group(group: HashMap<&str, Value<'_>>) -> zbus::zvariant::Result<Properties> {
    let own = |(name, value): (&str, Value<'_>)| Ok((name.to_owned(), value.try_into()?));
    group.into_iter().map(own).collect()
}

/// An SSID as text; it may be any bytes.
fn named(ssid: &[u8]) -> String {
    String::from_utf8_lossy(ssid).into_owned()
}

/// What is needed of a Wi-Fi connection's settings.
#[derive(Debug, Clone)]
struct Profile {
    ssid: Vec<u8>,
    security: Security,
    known: Known,
    /// When it was last used, in seconds since 1970; 0 if never.
    used: u64,
}

impl Profile {
    fn of(path: &str, settings: &Settings) -> Option<Profile> {
        let connection = settings.get("connection")?;
        if value::<String>(connection, "type")? != "802-11-wireless" {
            return None;
        }
        let wireless = settings.get(WIFI)?;
        // An access point of our own isn't a network to join.
        if value::<String>(wireless, "mode").is_some_and(|mode| mode != "infrastructure") {
            return None;
        }
        let ssid: Vec<u8> = value(wireless, "ssid")?;
        let key_mgmt = settings
            .get(KEYS)
            .and_then(|security| value::<String>(security, "key-mgmt"));
        let security = Security::kept(key_mgmt.as_deref());
        Some(Profile {
            security,
            known: Known {
                name: named(&ssid),
                by_itself: value(connection, "autoconnect").unwrap_or(true),
                hidden: value(wireless, "hidden").unwrap_or(false),
                security,
                path: path.into(),
                all: vec![path.into()],
            },
            used: value(connection, "timestamp").unwrap_or(0),
            ssid,
        })
    }

    /// The network, with every connection of its name among `profiles`.
    fn known_with(&self, profiles: &[Profile]) -> Known {
        let same = profiles.iter().filter(|other| other.ssid == self.ssid);
        Known {
            all: same.map(|other| other.known.path.clone()).collect(),
            ..self.known.clone()
        }
    }
}

/// A property that is an object's path; none for "/", D-Bus's nothing.
fn link_to(objects: &Objects, path: &str, interface: &str, name: &str) -> Option<String> {
    let to: OwnedObjectPath = objects.get(path, interface, name)?;
    (to.as_str() != "/").then(|| to.as_str().to_owned())
}

fn networks(objects: &Objects, profiles: &[Profile]) -> Networks {
    let mut cards = Vec::new();
    let mut wired = Vec::new();
    for path in objects.with(DEVICE) {
        let device = path.as_str();
        // Not for NetworkManager to use: a container's, or one another program has.
        if objects.get::<bool>(device, DEVICE, "Managed") == Some(false) {
            continue;
        }
        match objects.get::<u32>(device, DEVICE, "DeviceType") {
            Some(1) => wired.push(wired_at(objects, device)),
            Some(2) => {
                let state = objects.get::<u32>(device, DEVICE, "State").unwrap_or(0);
                let use_of_it = match link(objects, device) {
                    Link::Off if state < DISCONNECTED => 2,
                    Link::Off => 1,
                    Link::Joining | Link::On => 0,
                };
                // Paths end in a number, and 10 comes after 9.
                let number = device
                    .rsplit('/')
                    .next()
                    .and_then(|n| n.parse::<u64>().ok());
                cards.push((use_of_it, number, device));
            }
            _ => {}
        }
    }
    // One list is clearer than two: that of the card in use, else of the first that can be used.
    let card = cards.into_iter().min();
    let wifi = card.map(|(.., device)| wifi_at(objects, profiles, device));
    wired.sort_by(|a, b| a.name.cmp(&b.name));
    let internet = match objects.get::<u32>(ROOT, NM, "Connectivity") {
        Some(1) => Internet::None,
        Some(2) => Internet::Portal,
        Some(3) => Internet::Limited,
        Some(4) => Internet::Full,
        _ => Internet::Unknown,
    };
    Networks {
        wifi,
        wired,
        internet,
        portal: objects
            .get(ROOT, NM, "ConnectivityCheckUri")
            .unwrap_or_default(),
    }
}

fn glance(objects: &Objects) -> Glance {
    let Networks {
        wifi,
        wired,
        internet,
        ..
    } = networks(objects, &[]);
    let wireless = wifi.as_ref().map(|wifi| link(objects, &wifi.device));
    let any = |link| wireless == Some(link) || wired.iter().any(|port| port.link == link);
    // The cable first: that is what NetworkManager uses of the two.
    let by = if wired.iter().any(|port| port.link == Link::On) {
        By::Cable
    } else if let Some(wifi) = wifi.as_ref().filter(|_| wireless == Some(Link::On)) {
        let point = link_to(objects, &wifi.device, WIRELESS, "ActiveAccessPoint");
        let strength = point.and_then(|point| objects.get::<u8>(&point, POINT, "Strength"));
        By::Wifi(bars(strength.unwrap_or(0)))
    } else if any(Link::Joining) {
        By::Joining
    } else {
        match &wifi {
            None if wired.is_empty() => By::Nothing,
            Some(wifi) if !wifi.on => By::Off,
            _ => By::Offline,
        }
    };
    Glance { by, internet }
}

fn link(objects: &Objects, device: &str) -> Link {
    match objects.get::<u32>(device, DEVICE, "State") {
        // Preparing (40) up to waiting for other connections (90).
        Some(40..=90) => Link::Joining,
        Some(100) => Link::On,
        _ => Link::Off,
    }
}

fn address(objects: &Objects, device: &str) -> Address {
    let Some(config) = link_to(objects, device, DEVICE, "Ip4Config") else {
        return Address::default();
    };
    let all = |name: &str| -> Vec<String> {
        let entries: Vec<Properties> = objects.get(&config, IP4, name).unwrap_or_default();
        entries
            .iter()
            .filter_map(|entry| value(entry, "address"))
            .collect()
    };
    Address {
        address: all("AddressData").into_iter().next().unwrap_or_default(),
        router: objects.get(&config, IP4, "Gateway").unwrap_or_default(),
        names: all("NameserverData"),
    }
}

fn wired_at(objects: &Objects, device: &str) -> Wired {
    Wired {
        name: objects.get(device, DEVICE, "Interface").unwrap_or_default(),
        cable: objects.get(device, WIRED, "Carrier").unwrap_or(false),
        speed: objects.get(device, WIRED, "Speed").unwrap_or(0),
        link: link(objects, device),
        address: address(objects, device),
        device: device.into(),
    }
}

fn wifi_at(objects: &Objects, profiles: &[Profile], device: &str) -> Wifi {
    let on = objects.get(ROOT, NM, "WirelessEnabled").unwrap_or(false);
    let active = link_to(objects, device, DEVICE, "ActiveConnection");
    let used = active
        .as_deref()
        .and_then(|active| link_to(objects, active, ACTIVE, "Connection"));
    let link = link(objects, device);
    let mut networks: Vec<Network> = Vec::new();
    let points: Vec<OwnedObjectPath> = objects
        .get(device, WIRELESS, "AccessPoints")
        .unwrap_or_default();
    for point in points.iter().filter(|_| on) {
        let point = point.as_str();
        let flags = |name| objects.get::<u32>(point, POINT, name).unwrap_or(0);
        let ssid: Vec<u8> = objects.get(point, POINT, "Ssid").unwrap_or_default();
        // One that doesn't tell its name.
        if ssid.iter().all(|byte| *byte == 0) {
            continue;
        }
        let security = Security::of(flags("Flags"), flags("WpaFlags"), flags("RsnFlags"));
        let strength: u8 = objects.get(point, POINT, "Strength").unwrap_or(0);
        let same = networks
            .iter_mut()
            .find(|network| network.ssid == ssid && network.security == security);
        if let Some(same) = same {
            if strength > same.strength {
                same.strength = strength;
                same.fast = flags("Frequency") > 4000;
                same.point = point.into();
            }
            continue;
        }
        let fitting = || {
            profiles
                .iter()
                .filter(|kept| kept.ssid == ssid && kept.security.fits(security))
        };
        // The one in use, or the last used of several.
        let kept = fitting()
            .find(|kept| Some(&kept.known.path) == used.as_ref())
            .or_else(|| fitting().max_by_key(|kept| kept.used));
        let here = kept.is_some_and(|kept| Some(&kept.known.path) == used.as_ref());
        networks.push(Network {
            name: named(&ssid),
            ssid,
            security,
            strength,
            fast: flags("Frequency") > 4000,
            known: kept.map(|kept| kept.known_with(profiles)),
            link: if here { link } else { Link::Off },
            address: match here && link == Link::On {
                true => address(objects, device),
                false => Address::default(),
            },
            point: point.into(),
        });
    }
    networks.sort_by_key(|network| {
        (
            network.link == Link::Off,
            network.known.is_none(),
            Reverse(network.bars()),
            network.name.to_lowercase(),
        )
    });
    let mut away: Vec<Known> = profiles
        .iter()
        .filter(|kept| {
            !networks
                .iter()
                .any(|here| here.ssid == kept.ssid && kept.security.fits(here.security))
        })
        // Once for each name.
        .filter(|kept| {
            let last = profiles.iter().filter(|other| other.ssid == kept.ssid);
            last.max_by_key(|other| other.used)
                .is_some_and(|last| last.known.path == kept.known.path)
        })
        .map(|kept| kept.known_with(profiles))
        .collect();
    away.sort_by_key(|known| known.name.to_lowercase());
    Wifi {
        on,
        allowed: objects
            .get(ROOT, NM, "WirelessHardwareEnabled")
            .unwrap_or(true),
        ready: objects.get::<u32>(device, DEVICE, "State").unwrap_or(0) >= DISCONNECTED,
        no_firmware: objects
            .get(device, DEVICE, "FirmwareMissing")
            .unwrap_or(false),
        networks,
        away,
        device: device.into(),
        scanned: objects.get(device, WIRELESS, "LastScan").unwrap_or(-1),
    }
}

impl Wifi {
    /// Whether a scan ended between `before` and this.
    pub fn scanned_since(&self, before: &Wifi) -> bool {
        self.scanned != before.scanned
    }
}

/// What a card used, and from when on; none where the person disconnected it.
type Uses = Vec<(Instant, Option<String>)>;

/// `uses` until `now`, but for having none for a moment: that is so between two networks.
fn lasting(uses: Uses, now: Instant) -> Uses {
    let ends: Vec<Instant> = uses.iter().skip(1).map(|(from, _)| *from).collect();
    let ends = ends.into_iter().chain([now]);
    uses.into_iter()
        .zip(ends)
        .filter(|((from, used), end)| used.is_some() || *end - *from >= BETWEEN)
        .map(|(one, _)| one)
        .collect()
}

/// The last of `used` that isn't `tried`.
fn last_but(used: Uses, tried: &str) -> Option<Option<String>> {
    let mut used = used.into_iter().rev().map(|(_, used)| used);
    used.find(|one| one.as_deref() != Some(tried))
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};

    use zbus::blocking::connection::Builder;
    use zbus::interface;
    use zbus::object_server::SignalEmitter;

    use super::*;

    const CARD: &str = "/org/freedesktop/NetworkManager/Devices/2";
    const PORT: &str = "/org/freedesktop/NetworkManager/Devices/1";
    const USED: &str = "/org/freedesktop/NetworkManager/ActiveConnection/1";
    const KEPT: &str = "/org/freedesktop/NetworkManager/Settings/1";
    const NEW: &str = "/org/freedesktop/NetworkManager/Settings/9";

    type Managed = HashMap<OwnedObjectPath, HashMap<String, Properties>>;

    fn path(path: &str) -> OwnedObjectPath {
        ObjectPath::try_from(path).unwrap().into()
    }

    fn own(value: impl Into<Value<'static>>) -> OwnedValue {
        value.into().try_into().unwrap()
    }

    fn add(objects: &mut Managed, at: &str, interface: &str, properties: Vec<(&str, OwnedValue)>) {
        objects.entry(path(at)).or_default().insert(
            interface.into(),
            properties
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        );
    }

    fn point(objects: &mut Managed, n: u32, ssid: &str, rsn: u32, strength: u8) -> OwnedObjectPath {
        let at = format!("/org/freedesktop/NetworkManager/AccessPoint/{n}");
        add(
            objects,
            &at,
            POINT,
            vec![
                ("Ssid", own(ssid.as_bytes().to_vec())),
                ("Flags", own(0u32)),
                ("WpaFlags", own(0u32)),
                ("RsnFlags", own(rsn)),
                ("Strength", own(strength)),
                ("Frequency", own(if strength > 60 { 5180u32 } else { 2412 })),
            ],
        );
        path(&at)
    }

    /// Home, known and in use, on two access points; Café, open; a hidden one; Work, 802.1X.
    fn objects() -> Managed {
        let mut objects = Managed::new();
        let points = vec![
            point(&mut objects, 1, "Home", 0x100, 40),
            point(&mut objects, 2, "Home", 0x500, 80),
            point(&mut objects, 3, "Caf\u{e9}", 0, 90),
            point(&mut objects, 4, "", 0x100, 90),
            point(&mut objects, 5, "Work", 0x200, 30),
        ];
        add(
            &mut objects,
            ROOT,
            NM,
            vec![
                ("WirelessEnabled", own(true)),
                ("WirelessHardwareEnabled", own(true)),
                ("Connectivity", own(4u32)),
            ],
        );
        let ip = "/org/freedesktop/NetworkManager/IP4Config/1";
        let entry = |address: &str| HashMap::from([("address", Value::from(address.to_owned()))]);
        add(
            &mut objects,
            ip,
            IP4,
            vec![
                ("AddressData", own(vec![entry("192.0.2.7")])),
                ("Gateway", own("192.0.2.1")),
                ("NameserverData", own(vec![entry("192.0.2.1")])),
            ],
        );
        add(
            &mut objects,
            CARD,
            DEVICE,
            vec![
                ("DeviceType", own(2u32)),
                ("State", own(100u32)),
                ("Managed", own(true)),
                ("ActiveConnection", own(path(USED).into_inner())),
                ("Ip4Config", own(path(ip).into_inner())),
            ],
        );
        let points: Vec<ObjectPath<'static>> = points
            .into_iter()
            .map(OwnedObjectPath::into_inner)
            .collect();
        add(
            &mut objects,
            CARD,
            WIRELESS,
            vec![
                ("ActiveAccessPoint", own(points[0].clone())),
                ("AccessPoints", own(points)),
                ("LastScan", own(5i64)),
            ],
        );
        add(
            &mut objects,
            USED,
            ACTIVE,
            vec![("Connection", own(path(KEPT).into_inner()))],
        );
        add(
            &mut objects,
            PORT,
            DEVICE,
            vec![
                ("DeviceType", own(1u32)),
                ("Interface", own("enp3s0")),
                ("State", own(20u32)),
                ("Ip4Config", own(path("/").into_inner())),
            ],
        );
        add(&mut objects, PORT, WIRED, vec![("Carrier", own(false))]);
        add(&mut objects, KEPT, PROFILE, vec![]);
        objects
    }

    fn kept(ssid: &str) -> Settings {
        let group = |entries: Vec<(&str, OwnedValue)>| -> Properties {
            entries
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect()
        };
        Settings::from([
            (
                "connection".into(),
                group(vec![
                    ("type", own("802-11-wireless")),
                    ("autoconnect", own(false)),
                ]),
            ),
            (
                "802-11-wireless".into(),
                group(vec![("ssid", own(ssid.as_bytes().to_vec()))]),
            ),
            (
                "802-11-wireless-security".into(),
                group(vec![("key-mgmt", own("wpa-psk"))]),
            ),
        ])
    }

    #[test]
    fn what_is_in_range() {
        let profiles = [
            Profile::of(KEPT, &kept("Home")).unwrap(),
            Profile::of(NEW, &kept("Holiday")).unwrap(),
        ];
        let networks = networks(&Objects(objects()), &profiles);
        let wifi = networks.wifi.unwrap();
        let list: Vec<_> = wifi
            .networks
            .iter()
            .map(|network| (network.name.as_str(), network.security, network.bars()))
            .collect();
        assert_eq!(
            list,
            [
                ("Home", Security::Password, 4),
                ("Caf\u{e9}", Security::Open, 4),
                ("Work", Security::Enterprise, 2),
            ]
        );
        let home = &wifi.networks[0];
        assert_eq!((home.link, home.fast), (Link::On, true));
        assert!(home.point.ends_with("/2"));
        assert_eq!(home.address.address, "192.0.2.7");
        assert_eq!(home.address.names, ["192.0.2.1"]);
        assert!(!home.known.as_ref().unwrap().by_itself);
        assert_eq!(wifi.networks[1].address, Address::default());
        let away: Vec<_> = wifi.away.iter().map(|known| known.name.as_str()).collect();
        assert_eq!(away, ["Holiday"]);
        assert_eq!(networks.internet, Internet::Full);
        let port = &networks.wired[0];
        assert_eq!((port.name.as_str(), port.cable), ("enp3s0", false));
        assert_eq!(port.link, Link::Off);
    }

    #[test]
    fn a_glance_tells_how_the_computer_is_on_a_network() {
        // One device or the whole service said to be otherwise than in `objects`.
        let with = |at: &str, interface: &str, name: &str, value: OwnedValue| {
            let mut objects = objects();
            let properties = objects.get_mut(&path(at)).unwrap();
            let properties = properties.get_mut(interface).unwrap();
            properties.insert(name.into(), value);
            glance(&Objects(objects)).by
        };
        let now = glance(&Objects(objects()));
        // The access point in use, not the strongest one of that name.
        assert_eq!((now.by, now.internet), (By::Wifi(2), Internet::Full));
        assert_eq!(with(CARD, DEVICE, "State", own(50u32)), By::Joining);
        assert_eq!(with(CARD, DEVICE, "State", own(30u32)), By::Offline);
        assert_eq!(with(PORT, DEVICE, "State", own(100u32)), By::Cable);
        // Joining by cable, it's still on Wi-Fi.
        assert_eq!(with(PORT, DEVICE, "State", own(70u32)), By::Wifi(2));
        let mut off = objects();
        let card = off.get_mut(&path(CARD)).unwrap().get_mut(DEVICE).unwrap();
        card.insert("State".into(), own(20u32));
        let root = off.get_mut(&path(ROOT)).unwrap().get_mut(NM).unwrap();
        root.insert("WirelessEnabled".into(), own(false));
        assert_eq!(glance(&Objects(off)).by, By::Off);
        assert_eq!(glance(&Objects::default()), Glance::default());
    }

    #[test]
    fn passwords_that_can_be() {
        assert!(!Security::Password.takes("1234567"));
        assert!(Security::Password.takes("12345678"));
        assert!(Security::Password.takes(&"a".repeat(64)));
        assert!(!Security::Password.takes(&"z".repeat(64)));
        assert!(Security::Wpa3.takes("short"));
        assert!(!Security::Wpa3.takes(""));
    }

    #[test]
    fn nothing_there_is_no_failure() {
        assert_eq!(networks(&Objects::default(), &[]), Networks::default());
    }

    #[derive(Default)]
    struct Told {
        /// The signals a try to join answers with: a state and a reason, of the active connection
        /// or of the device.
        answer: Vec<(&'static str, u32, u32)>,
        added: Vec<Settings>,
        /// What was written, and whether to disk.
        updated: Vec<(Settings, bool)>,
        deleted: Vec<String>,
        /// Whether the password that is kept can't be read, and who keeps it.
        secret: bool,
        /// Whether nobody has a password for it.
        no_secret: bool,
        flags: u32,
        /// Whether the next join waits for a person, and for how long.
        slow: Duration,
        /// The connections that were joined with, and activations ended.
        joined: Vec<String>,
        ended: u32,
    }
    type Shared = Arc<Mutex<Told>>;

    struct Tree(Arc<Mutex<Managed>>);
    #[interface(name = "org.freedesktop.DBus.ObjectManager")]
    impl Tree {
        fn get_managed_objects(&self) -> Managed {
            let objects = self.0.lock().unwrap();
            objects
                .iter()
                .map(|(path, interfaces)| {
                    let copied = interfaces.iter().map(|(name, properties)| {
                        let copied = properties
                            .iter()
                            .map(|(name, value)| (name.clone(), value.try_clone().unwrap()));
                        (name.clone(), copied.collect())
                    });
                    (path.clone(), copied.collect())
                })
                .collect()
        }
    }

    #[derive(Debug, zbus::DBusError)]
    #[zbus(prefix = "org.freedesktop.NetworkManager.AgentManager")]
    enum NotGiven {
        #[zbus(error)]
        ZBus(zbus::Error),
        PermissionDenied(String),
        NoSecrets(String),
    }

    struct Service(Shared);
    impl Service {
        async fn answer(&self, bus: &zbus::Connection) {
            let answer = std::mem::take(&mut self.0.lock().unwrap().answer);
            for (interface, state, reason) in answer {
                let sent = match interface {
                    ACTIVE => {
                        let body = (state, reason);
                        bus.emit_signal(None::<()>, USED, ACTIVE, "StateChanged", &body)
                            .await
                    }
                    _ => {
                        let body = (state, 50u32, reason);
                        bus.emit_signal(None::<()>, CARD, DEVICE, "StateChanged", &body)
                            .await
                    }
                };
                sent.unwrap();
            }
        }
    }
    #[interface(name = "org.freedesktop.NetworkManager")]
    impl Service {
        fn get_permissions(&self) -> HashMap<String, String> {
            HashMap::from([(
                "org.freedesktop.NetworkManager.settings.modify.system".into(),
                "yes".into(),
            )])
        }

        async fn activate_connection(
            &self,
            profile: OwnedObjectPath,
            _device: OwnedObjectPath,
            _point: OwnedObjectPath,
            #[zbus(connection)] bus: &zbus::Connection,
        ) -> OwnedObjectPath {
            self.0.lock().unwrap().joined.push(profile.to_string());
            let slow = std::mem::take(&mut self.0.lock().unwrap().slow);
            Timer::after(slow).await;
            self.answer(bus).await;
            path(USED)
        }

        async fn add_and_activate_connection2(
            &self,
            settings: Settings,
            _device: OwnedObjectPath,
            _point: OwnedObjectPath,
            options: Properties,
            #[zbus(connection)] bus: &zbus::Connection,
        ) -> (OwnedObjectPath, OwnedObjectPath, Properties) {
            assert_eq!(value::<String>(&options, "persist").unwrap(), "memory");
            self.0.lock().unwrap().added.push(settings);
            let slow = std::mem::take(&mut self.0.lock().unwrap().slow);
            Timer::after(slow).await;
            self.answer(bus).await;
            (path(NEW), path(USED), Properties::new())
        }

        fn deactivate_connection(&self, active: OwnedObjectPath) {
            assert_eq!(active.as_str(), USED);
            self.0.lock().unwrap().ended += 1;
        }

        #[zbus(signal)]
        async fn device_added(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    }

    struct Kept(&'static str, Shared);
    #[interface(name = "org.freedesktop.NetworkManager.Settings.Connection")]
    impl Kept {
        fn get_settings(&self) -> Settings {
            let mut settings = kept("Home");
            let keys = settings.get_mut(KEYS).unwrap();
            let flags = self.1.lock().unwrap().flags;
            keys.insert("psk-flags".into(), own(flags));
            settings
        }
        fn get_secrets(&self, group: String) -> Result<Settings, NotGiven> {
            let told = self.1.lock().unwrap();
            if told.secret {
                return Err(NotGiven::PermissionDenied("no".into()));
            }
            if told.no_secret {
                return Err(NotGiven::NoSecrets("No agents were available".into()));
            }
            let psk = Properties::from([("psk".to_owned(), own("the old one"))]);
            Ok(Settings::from([(group, psk)]))
        }
        fn update2(&self, settings: Settings, flags: u32, _more: Properties) -> Properties {
            assert!([TO_DISK, IN_MEMORY].contains(&flags));
            let updated = (settings, flags == TO_DISK);
            self.1.lock().unwrap().updated.push(updated);
            Properties::new()
        }
        fn delete(&self) {
            self.1.lock().unwrap().deleted.push(self.0.into());
        }
    }

    struct Fake {
        manager: Manager,
        told: Shared,
        objects: Arc<Mutex<Managed>>,
        service: Connection,
    }

    /// A NetworkManager over a connection of its own.
    fn fake() -> Fake {
        let (theirs, ours) = UnixStream::pair().unwrap();
        let told = Shared::default();
        let objects = Arc::new(Mutex::new(objects()));
        let (shared, tree) = (told.clone(), objects.clone());
        let serving = std::thread::spawn(move || {
            Builder::async_io_unix_stream(theirs)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .serve_at("/org/freedesktop", Tree(tree))
                .unwrap()
                .serve_at(ROOT, Service(shared.clone()))
                .unwrap()
                .serve_at(KEPT, Kept(KEPT, shared.clone()))
                .unwrap()
                .serve_at(NEW, Kept(NEW, shared))
                .unwrap()
                .build()
                .unwrap()
        });
        let bus = Builder::async_io_unix_stream(ours).p2p().build().unwrap();
        Fake {
            manager: Manager::new(bus),
            told,
            objects,
            service: serving.join().unwrap(),
        }
    }

    /// Not stopped: whoever could is never dropped.
    fn on() -> Stop {
        let (stopper, stop) = stopper();
        std::mem::forget(stopper);
        stop
    }

    impl Fake {
        fn wifi(&self) -> Wifi {
            self.manager.read().unwrap().wifi.unwrap()
        }
        fn answer(&self, answer: &[(&'static str, u32, u32)]) {
            self.told.lock().unwrap().answer = answer.to_vec();
        }
    }

    #[test]
    fn a_new_network_is_kept_only_if_it_was_joined() {
        let fake = fake();
        let mut wifi = fake.wifi();
        let mut network = wifi.networks.remove(0);
        network.known = None;
        let password = Secret::new("correct horse");
        // As NetworkManager answers a wrong password when nobody can be asked for another.
        fake.answer(&[(ACTIVE, 1, 0), (ACTIVE, 4, 3), (DEVICE, 120, 7)]);
        let joined = fake.manager.join(&wifi, &network, Some(&password), &on());
        assert_eq!(joined, Err(NotJoined::Password));
        assert_eq!(fake.told.lock().unwrap().deleted, [NEW]);

        fake.answer(&[(ACTIVE, 1, 0), (DEVICE, 100, 0), (ACTIVE, 2, 0)]);
        let joined = fake.manager.join(&wifi, &network, Some(&password), &on());
        assert_eq!(joined, Ok(()));
        let told = fake.told.lock().unwrap();
        assert_eq!(told.deleted.len(), 1);
        // On disk now, and not before.
        let [(saved, true)] = &told.updated[..] else {
            panic!("{:?}", told.updated.len())
        };
        assert!(saved.is_empty());
        let keys = &told.added[1]["802-11-wireless-security"];
        assert_eq!(value::<String>(keys, "key-mgmt").unwrap(), "wpa-psk");
        assert_eq!(value::<String>(keys, "psk").unwrap(), "correct horse");
        assert!(!told.added[1]["connection"].contains_key("permissions"));
    }

    #[test]
    fn a_known_network_takes_another_password_and_stays() {
        let fake = fake();
        let wifi = fake.wifi();
        fake.answer(&[(DEVICE, 120, 53)]);
        let password = Secret::new("another one");
        let home = &wifi.networks[0];
        let joined = fake.manager.join(&wifi, home, Some(&password), &on());
        assert_eq!(joined, Err(NotJoined::NotFound));
        let psk = |settings: &Settings| value::<String>(&settings[KEYS], "psk").unwrap();
        let mut told = std::mem::take(&mut *fake.told.lock().unwrap());
        assert_eq!(told.deleted, [""; 0]);
        let [(tried, false), (after, true)] = &told.updated[..] else {
            panic!("{:?}", told.updated.len())
        };
        // Only in memory, and on disk what was there; what else was set stays.
        assert_eq!((&*psk(tried), &*psk(after)), ("another one", "the old one"));
        assert_eq!(
            value::<bool>(&tried["connection"], "autoconnect"),
            Some(false)
        );

        fake.answer(&[(ACTIVE, 2, 0)]);
        let joined = fake.manager.join(&wifi, home, Some(&password), &on());
        assert_eq!(joined, Ok(()));
        told = std::mem::take(&mut *fake.told.lock().unwrap());
        let [(tried, false), (saved, true)] = &told.updated[..] else {
            panic!("{:?}", told.updated.len())
        };
        // Empty: as it is now.
        assert!(psk(tried) == "another one" && saved.is_empty());
    }

    #[test]
    fn a_password_that_cant_be_put_back_isnt_replaced() {
        let fake = fake();
        let wifi = fake.wifi();
        let password = Secret::new("another one");
        let join = || {
            fake.manager
                .join(&wifi, &wifi.networks[0], Some(&password), &on())
        };
        fake.told.lock().unwrap().secret = true;
        assert_eq!(join(), Err(NotJoined::Other(Error::Refused)));
        {
            let told = fake.told.lock().unwrap();
            assert!(told.updated.is_empty() && told.joined.is_empty());
        }
        // Another program's stays with it.
        fake.told.lock().unwrap().flags = 1;
        fake.answer(&[(DEVICE, 120, 7)]);
        assert_eq!(join(), Err(NotJoined::Password));
        let told = fake.told.lock().unwrap();
        let flags = |n: usize| value::<u32>(&told.updated[n].0[KEYS], "psk-flags");
        assert_eq!((flags(0), flags(1)), (Some(0), Some(1)));
        assert!(!told.updated[1].0[KEYS].contains_key("psk"));
        drop(told);
        // Nor is there one to put back where nobody had any.
        {
            let mut told = fake.told.lock().unwrap();
            (told.secret, told.no_secret, told.flags) = (false, true, 0);
        }
        fake.answer(&[(ACTIVE, 2, 0)]);
        assert_eq!(join(), Ok(()));
    }

    #[test]
    fn a_join_that_is_stopped_leaves_nothing() {
        let fake = fake();
        let mut wifi = fake.wifi();
        let mut network = wifi.networks.remove(0);
        network.known = None;
        fake.answer(&[(ACTIVE, 1, 0)]);
        let (stopper, stop) = stopper();
        let manager = fake.manager.clone();
        let joining = std::thread::spawn(move || {
            let password = Secret::new("wrong password");
            manager.join(&wifi, &network, Some(&password), &stop)
        });
        std::thread::sleep(Duration::from_millis(100));
        assert!(!joining.is_finished());
        drop(stopper);
        assert_eq!(joining.join().unwrap(), Err(NotJoined::Stopped));
        let told = fake.told.lock().unwrap();
        assert_eq!((told.ended, &told.deleted[..]), (1, &[NEW.to_owned()][..]));
    }

    #[test]
    fn a_failed_join_goes_back_to_what_was_in_use() {
        let fake = fake();
        let wifi = fake.wifi();
        let mut home = wifi.networks[0].clone();
        let password = Secret::new("wrong password");
        // The one in use, with another password: NetworkManager still speaks of it.
        fake.answer(&[(DEVICE, 120, 7)]);
        let joined = fake.manager.join(&wifi, &home, Some(&password), &on());
        assert_eq!(joined, Err(NotJoined::Password));
        assert_eq!(fake.told.lock().unwrap().joined, [KEPT, KEPT]);

        // A new one, while the other is still in use: nothing to do.
        home.known = None;
        fake.answer(&[(DEVICE, 120, 7)]);
        let joined = fake.manager.join(&wifi, &home, Some(&password), &on());
        assert_eq!(joined, Err(NotJoined::Password));
        assert_eq!(fake.told.lock().unwrap().joined.len(), 2);

        // A new one that took its place, and is stopped.
        let (stopper, stop) = stopper();
        let manager = fake.manager.clone();
        let joining =
            std::thread::spawn(move || manager.join(&wifi, &home, Some(&password), &stop));
        std::thread::sleep(Duration::from_millis(100));
        let nothing = own(path("/").into_inner());
        let mut objects = fake.objects.lock().unwrap();
        let card = objects.get_mut(&path(CARD)).unwrap();
        let card = card.get_mut(DEVICE).unwrap();
        card.insert("ActiveConnection".into(), nothing);
        drop(objects);
        drop(stopper);
        assert_eq!(joining.join().unwrap(), Err(NotJoined::Stopped));
        assert_eq!(fake.told.lock().unwrap().joined, [KEPT, KEPT, KEPT]);
    }

    #[test]
    fn a_join_that_waits_for_a_person_can_be_stopped() {
        let fake = fake();
        let wifi = fake.wifi();
        let stopped = |slow: Duration| {
            fake.told.lock().unwrap().slow = slow;
            let (stopper, stop) = stopper();
            let (manager, wifi) = (fake.manager.clone(), wifi.clone());
            let joining =
                std::thread::spawn(move || manager.join(&wifi, &wifi.networks[0], None, &stop));
            std::thread::sleep(Duration::from_millis(100));
            drop(stopper);
            assert_eq!(joining.join().unwrap(), Err(NotJoined::Stopped));
        };
        // What still came of it is undone: at once, or later when it takes that long.
        stopped(Duration::from_millis(300));
        assert_eq!(fake.told.lock().unwrap().ended, 1);
        let begun = Instant::now();
        stopped(UNDOING + Duration::from_millis(600));
        assert!(begun.elapsed() < UNDOING + Duration::from_millis(500));
        assert_eq!(fake.told.lock().unwrap().ended, 1);
        std::thread::sleep(Duration::from_secs(1));
        let mut told = fake.told.lock().unwrap();
        assert_eq!(told.ended, 2);
        // And it's back at what was in use then, too, as at once.
        let joined = std::mem::take(&mut told.joined);
        assert_eq!(joined, [KEPT; 5]);
        drop(told);

        // The same for a new one, in whose place there is nothing by then.
        let mut new = wifi.networks[0].clone();
        new.known = None;
        fake.told.lock().unwrap().slow = Duration::from_millis(500);
        let (stopper, stop) = stopper();
        let manager = fake.manager.clone();
        let joining = std::thread::spawn(move || {
            let password = Secret::new("long enough");
            manager.join(&wifi, &new, Some(&password), &stop)
        });
        std::thread::sleep(Duration::from_millis(200));
        let nothing = own(path("/").into_inner());
        let mut objects = fake.objects.lock().unwrap();
        let card = objects.get_mut(&path(CARD)).unwrap();
        let card = card.get_mut(DEVICE).unwrap();
        card.insert("ActiveConnection".into(), nothing);
        drop(objects);
        drop(stopper);
        assert_eq!(joining.join().unwrap(), Err(NotJoined::Stopped));
        let told = fake.told.lock().unwrap();
        assert_eq!(
            (&told.joined[..], told.deleted.len()),
            (&[KEPT.to_owned()][..], 1)
        );
    }

    #[test]
    fn a_late_cancel_goes_back_to_what_was_joined_meanwhile() {
        const OTHER: &str = "/org/freedesktop/NetworkManager/Settings/77";
        assert_eq!(
            after_a_late_cancel(OTHER, Duration::from_millis(300)),
            [OTHER]
        );
        // Disconnected by hand it stays so, but not where it's only between two networks.
        let none: [&str; 0] = [];
        assert_eq!(after_a_late_cancel("/", BETWEEN * 2), none);
        assert_eq!(after_a_late_cancel("/", Duration::from_millis(100)), [KEPT]);
    }

    #[test]
    fn a_moment_without_a_network_is_no_disconnecting() {
        let begun = Instant::now();
        let at = |ms: u64, used: Option<&str>| {
            (begun + Duration::from_millis(ms), used.map(str::to_owned))
        };
        let (a, b) = (at(0, Some("a")), at(5050, Some("b")));
        let now = begun + Duration::from_secs(60);
        // However long ago that was.
        let uses = vec![a.clone(), at(5000, None), b.clone()];
        assert_eq!(lasting(uses, now), [a.clone(), b.clone()]);
        let uses = vec![a.clone(), at(4000, None), b.clone()];
        assert_eq!(lasting(uses.clone(), now), uses);
        // The last one goes on until now.
        let uses = vec![a.clone(), at(5000, None)];
        assert_eq!(lasting(uses.clone(), now), uses);
        assert_eq!(lasting(uses, begun + Duration::from_millis(5500)), [a]);
    }

    /// What is joined in the end when `meanwhile` was in use for `time`, before the join that was
    /// cancelled came in its place all the same.
    fn after_a_late_cancel(meanwhile: &'static str, time: Duration) -> Vec<String> {
        let fake = fake();
        let wifi = fake.wifi();
        let uses = |profile: &'static str| {
            let mut objects = fake.objects.lock().unwrap();
            let active = if profile == "/" { "/" } else { USED };
            let card = objects.get_mut(&path(CARD)).unwrap();
            let card = card.get_mut(DEVICE).unwrap();
            card.insert("ActiveConnection".into(), own(path(active).into_inner()));
            let used = objects.get_mut(&path(USED)).unwrap();
            let used = used.get_mut(ACTIVE).unwrap();
            used.insert("Connection".into(), own(path(profile).into_inner()));
            drop(objects);
            let bus = fake.service.inner();
            let told = bus.emit_signal(
                None::<()>,
                CARD,
                DEVICE,
                "StateChanged",
                &(100u32, 50u32, 0u32),
            );
            async_io::block_on(told).unwrap();
        };
        fake.told.lock().unwrap().slow = UNDOING + Duration::from_millis(1200) + time;
        let (stopper, stop) = stopper();
        let (manager, network) = (fake.manager.clone(), wifi.networks[0].clone());
        let joining = std::thread::spawn(move || manager.join(&wifi, &network, None, &stop));
        std::thread::sleep(Duration::from_millis(100));
        drop(stopper);
        assert_eq!(joining.join().unwrap(), Err(NotJoined::Stopped));
        fake.told.lock().unwrap().joined.clear();
        std::thread::sleep(Duration::from_millis(300));
        uses(meanwhile);
        std::thread::sleep(time);
        // The one that was stopped comes in its place, late.
        uses(KEPT);
        std::thread::sleep(Duration::from_millis(1500));
        let told = fake.told.lock().unwrap();
        assert_eq!(told.ended, 1);
        told.joined.clone()
    }

    #[test]
    fn a_hidden_network_stays_one_connection() {
        let fake = fake();
        let wifi = fake.wifi();
        fake.answer(&[(ACTIVE, 2, 0)]);
        let password = Secret::new("another one");
        let join = |name| {
            let security = Security::Wpa3;
            fake.manager
                .join_hidden(&wifi, name, security, Some(&password), &on())
        };
        assert_eq!(join("Home"), Ok(()));
        {
            let told = fake.told.lock().unwrap();
            assert_eq!(
                (&told.joined[..], told.added.len()),
                (&[KEPT.to_owned()][..], 0)
            );
            let tried = &told.updated[0].0;
            assert_eq!(value::<bool>(&tried[WIFI], "hidden"), Some(true));
        }
        fake.answer(&[(ACTIVE, 2, 0)]);
        assert_eq!(join("Elsewhere"), Ok(()));
        assert_eq!(fake.told.lock().unwrap().added.len(), 1);
    }

    #[test]
    fn several_connections_of_one_name_are_one_network() {
        let fake = fake();
        let mut wifi = fake.wifi();
        let profiles = [KEPT, NEW].map(|path| {
            let mut settings = kept("Attic");
            let wireless = settings.get_mut(WIFI).unwrap();
            wireless.insert("hidden".into(), own(true));
            Profile::of(path, &settings).unwrap()
        });
        wifi.away = networks(&Objects(objects()), &profiles).wifi.unwrap().away;
        let [attic] = &wifi.away[..] else {
            panic!("{:?}", wifi.away)
        };
        assert!(attic.hidden);
        fake.manager.forget(attic).unwrap();
        assert_eq!(fake.told.lock().unwrap().deleted, [KEPT, NEW]);
    }

    #[test]
    fn the_card_that_can_be_used_is_shown() {
        let mut objects = Managed::new();
        let card = |objects: &mut Managed, n: u32, state: u32, firmware: bool| {
            let at = format!("/org/freedesktop/NetworkManager/Devices/{n}");
            let properties = vec![
                ("DeviceType", own(2u32)),
                ("State", own(state)),
                ("FirmwareMissing", own(!firmware)),
            ];
            add(objects, &at, DEVICE, properties);
        };
        let shown = |objects: &Managed| {
            let copied = objects.iter().map(|(path, interfaces)| {
                let copy = |all: &Properties| -> Properties {
                    all.iter()
                        .map(|(name, value)| (name.clone(), value.try_clone().unwrap()))
                        .collect()
                };
                let interfaces = interfaces
                    .iter()
                    .map(|(name, all)| (name.clone(), copy(all)));
                (path.clone(), interfaces.collect())
            });
            let wifi = networks(&Objects(copied.collect()), &[]).wifi.unwrap();
            let number = wifi.device.rsplit('/').next().unwrap().to_owned();
            (number, wifi.ready, wifi.no_firmware)
        };
        card(&mut objects, 2, 20, false);
        assert_eq!(shown(&objects), ("2".into(), false, true));
        card(&mut objects, 10, 30, true);
        card(&mut objects, 9, 30, true);
        assert_eq!(shown(&objects), ("9".into(), true, false));
        card(&mut objects, 10, 100, true);
        assert_eq!(shown(&objects), ("10".into(), true, false));
    }

    #[test]
    fn an_open_network_has_no_wrong_password() {
        let fake = fake();
        let wifi = fake.wifi();
        fake.answer(&[(DEVICE, 120, 11)]);
        let joined = fake.manager.join(&wifi, &wifi.networks[1], None, &on());
        assert_eq!(joined, Err(unknown()));
        let told = fake.told.lock().unwrap();
        assert!(!told.added[0].contains_key("802-11-wireless-security"));
    }

    #[test]
    fn a_change_is_read_and_the_same_is_not_sent_again() {
        let fake = fake();
        let heard = fake.manager.watch();
        let first = heard.recv_blocking().unwrap().unwrap();
        assert!(first.wifi.unwrap().on);
        let tell = || {
            let body = ();
            fake.service
                .emit_signal(None::<()>, ROOT, NM, "DeviceAdded", &body)
                .unwrap();
        };
        // Nothing differs: nothing comes.
        tell();
        std::thread::sleep(Duration::from_millis(400));
        assert!(heard.is_empty());
        add(
            &mut fake.objects.lock().unwrap(),
            ROOT,
            NM,
            vec![("WirelessEnabled", own(false))],
        );
        tell();
        let wifi = heard.recv_blocking().unwrap().unwrap().wifi.unwrap();
        assert!(!wifi.on && wifi.networks.is_empty());
    }
}
