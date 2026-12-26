//! Reads and changes the settings in [`skyarch_tools::settings`], each through its own service's
//! interface: GSettings through dconf's D-Bus writer and the settings portal, Wi-Fi through
//! NetworkManager, Bluetooth through BlueZ, the power profile through power-profiles-daemon, the
//! battery's charge limit through UPower, the brightness of the screen and of the keyboard's light
//! through logind. No program is run. What the computer lacks (no Bluetooth
//! adapter, no backlight) is said, not guessed.
//!
//! Each change keeps the value it replaced, so the latest can be put back.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::{Value, json};
use skyarch_apps::usage::Usage;
use skyarch_system::light::Light;
use skyarch_system::power::Manager;
use skyarch_tools::settings::{self, Setting};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{self, OwnedObjectPath, OwnedValue};

use crate::desktop::Error;
use crate::pulse;
use crate::saved::Saved;
use skyarch_hypr::{Instance, Monitor, lua_string};

/// The longest a service may take to answer.
const TIMEOUT: Duration = Duration::from_secs(2);

/// How many changes can be put back.
const UNDO: usize = 20;

/// The settings, and the changes the agent made to them.
#[derive(Debug, Default)]
pub struct Settings {
    session: OnceLock<Connection>,
    system: OnceLock<Connection>,
    changes: Changes,
    /// The compositor, for the display settings.
    hyprland: Option<Instance>,
    /// Who is told of each change.
    told: Told,
}

/// The changes that can be put back, newest last, and how many were made and not put back.
#[derive(Debug, Default)]
struct Changes(Vec<Change>, i64);

/// A change made to a setting.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Change {
    key: &'static str,
    /// The value before it.
    was: String,
    /// The display it was made to, for a display's settings: another may have the focus later.
    display: Option<String>,
}

impl Changes {
    fn add(&mut self, change: Change) {
        self.0.push(change);
        self.1 += 1;
        if self.0.len() > UNDO {
            self.0.remove(0);
        }
    }

    /// The person didn't keep `value`, and it was put back as in `change`: neither that change nor
    /// one that would bring the value back is left to undo.
    fn rejected(&mut self, change: &Change, value: &str) {
        if self.0.last() == Some(change) {
            self.0.pop();
        }
        self.0
            .retain(|c| !(c.key == change.key && c.display == change.display && c.was == value));
    }
}

/// What is called with a setting's key and value each time one is changed.
pub type Tell = Box<dyn Fn(&str, &str) + Send>;

#[derive(Default)]
struct Told(Option<Tell>);

impl std::fmt::Debug for Told {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() {
            "Told(..)"
        } else {
            "Told(none)"
        })
    }
}

impl Settings {
    /// The settings, with the compositor for the display settings.
    pub fn new(hyprland: Instance) -> Settings {
        Settings {
            hyprland: Some(hyprland),
            ..Settings::default()
        }
    }

    /// The settings whose words match `query` (all for none), each with its value now or why
    /// it can't be read.
    pub fn list(&self, query: &str) -> Value {
        let query = query.to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        let list: Vec<Value> = settings::SETTINGS
            .iter()
            .filter(|s| words.is_empty() || words.iter().any(|w| matches(s, w)))
            .map(|s| {
                let mut entry = json!({ "setting": s.key, "title": s.title, "takes": s.takes() });
                match self.get(s.key) {
                    Ok(value) => entry["value"] = json!(value),
                    Err(why) => entry["unavailable"] = json!(why.to_string()),
                }
                entry
            })
            .collect();
        json!({ "settings": list })
    }

    /// The setting's value now, as `set` takes it.
    pub fn get(&self, key: &str) -> Result<String, Error> {
        self.get_on(key, None)
    }

    /// The same, a display's setting for the one named `display` rather than the focused one.
    fn get_on(&self, key: &str, display: Option<&str>) -> Result<String, Error> {
        let setting = known(key)?;
        match setting.key {
            "theme" => {
                let scheme: u32 = portal_setting(
                    self.session()?,
                    "org.freedesktop.appearance",
                    "color-scheme",
                )?;
                // 0 is "no preference", which GTK draws light.
                Ok(if scheme == 1 { "dark" } else { "light" }.into())
            }
            "wifi" => {
                let on: bool =
                    proxy(self.system()?, NM, NM_PATH, NM)?.get_property("WirelessEnabled")?;
                Ok(switch(on))
            }
            "bluetooth" => {
                let adapters = adapters(self.system()?)?;
                let mut on = false;
                for path in &adapters {
                    on |= proxy(self.system()?, BLUEZ, path.as_str(), ADAPTER)?
                        .get_property::<bool>("Powered")?;
                }
                Ok(switch(on))
            }
            "power-profile" => Ok(proxy(self.system()?, PROFILES, PROFILES_PATH, PROFILES)
                .and_then(|p| Ok(p.get_property::<String>("ActiveProfile")?))
                .map_err(|e| unavailable("power profiles", e))?),
            "brightness" => Ok(screen_light()?.percent()?.to_string()),
            "keyboard-light" => Ok(keyboard_light()?.percent()?.to_string()),
            "charge-limit" => Ok(switch(charge_limit(&Manager::new(self.system()?.clone()))?)),
            "app-usage" => Ok(switch(Usage::load().enabled)),
            "volume" => Ok(pulse::output()?.percent.to_string()),
            "mute" => Ok(switch(pulse::output()?.muted)),
            "keyboard-layout" => Ok(self.hyprland()?.keyboard_layout()?.layout),
            "display-scale" => Ok(scale_value(self.displays(display)?.chosen.scale)),
            "display-mirror" => Ok(switch(
                self.displays(display)?.all.iter().any(Monitor::mirrors),
            )),
            other => Err(format!("{other} can't be read yet").into()),
        }
    }

    /// Calls `tell` with the key and value of every change from now on.
    pub fn tell(&mut self, tell: Tell) {
        self.told = Told(Some(tell));
    }

    fn changed(&self, key: &str, value: &str) {
        if let Some(tell) = &self.told.0 {
            tell(key, value);
        }
    }

    /// Changes `key` to `value` (as the person said it: `"Dark"`, `"50%"`), keeping what it
    /// was; for the record, the setting, the value and the one before.
    pub fn set(&mut self, key: &str, value: &str) -> Result<Value, Error> {
        let setting = known(key)?;
        let value = setting.value(value)?;
        let display = self.display_of(setting)?;
        let was = self.get_on(setting.key, display.as_deref())?;
        if was != value {
            self.write(setting, &value, display.as_deref())?;
            self.changed(setting.key, &value);
            self.changes.add(Change {
                key: setting.key,
                was: was.clone(),
                display: display.clone(),
            });
        } else if setting.key == "charge-limit" {
            // Off can mean one battery of two is limited.
            self.write(setting, &value, None)?;
        }
        Ok(record(setting.key, &value, &was, display.as_deref()))
    }

    /// The display that a change of `setting` is made to, if it is a display's.
    fn display_of(&self, setting: &Setting) -> Result<Option<String>, Error> {
        if !setting.key.starts_with("display-") {
            return Ok(None);
        }
        Ok(Some(self.displays(None)?.chosen.name))
    }

    /// Puts back the latest change.
    pub fn undo(&mut self) -> Result<Value, Error> {
        let change = self.changes.0.pop().ok_or("no setting was changed")?;
        self.changes.1 -= 1;
        let Change { key, was, display } = change;
        let setting = known(key)?;
        let now = self.get_on(key, display.as_deref())?;
        self.write(setting, &was, display.as_deref())?;
        self.changed(key, &was);
        Ok(record(key, &was, &now, display.as_deref()))
    }

    /// The change that `result` records, of a set or an undo, isn't kept: gives that setting the
    /// value it had before. An error when that couldn't be done, and the new value stays.
    pub fn put_back(&mut self, result: &Value) -> Result<(), Error> {
        let part = |name: &str| result[name].as_str();
        let (Some(key), Some(value), Some(was)) = (part("setting"), part("value"), part("was"))
        else {
            return Err("the record names no change".into());
        };
        let setting = known(key)?;
        self.write(setting, was, part("display"))?;
        self.changed(setting.key, was);
        let change = Change {
            key: setting.key,
            was: was.to_owned(),
            display: part("display").map(str::to_owned),
        };
        self.changes.rejected(&change, value);
        Ok(())
    }

    /// The latest change that can be put back, as its key and the value it would get.
    pub fn last_change(&self) -> Option<(&'static str, &str)> {
        self.changes.0.last().map(|c| (c.key, c.was.as_str()))
    }

    /// How many changes were made and not put back: with it other things that can be undone have their place among them.
    pub fn changes_made(&self) -> i64 {
        self.changes.1
    }

    /// Gives `setting` its `value`, a display's on the one named `display`.
    fn write(&self, setting: &Setting, value: &str, display: Option<&str>) -> Result<(), Error> {
        let on = value == "on";
        match setting.key {
            "theme" => {
                let scheme = if value == "dark" {
                    "prefer-dark"
                } else {
                    "prefer-light"
                };
                gsettings_write(
                    self.session()?,
                    "/org/gnome/desktop/interface/color-scheme",
                    scheme,
                )
            }
            "wifi" => {
                Ok(proxy(self.system()?, NM, NM_PATH, NM)?.set_property("WirelessEnabled", on)?)
            }
            "bluetooth" => {
                for path in adapters(self.system()?)? {
                    proxy(self.system()?, BLUEZ, path.as_str(), ADAPTER)?
                        .set_property("Powered", on)?;
                }
                Ok(())
            }
            "power-profile" => Ok(proxy(self.system()?, PROFILES, PROFILES_PATH, PROFILES)?
                .set_property("ActiveProfile", value)?),
            "brightness" => Ok(screen_light()?.set(self.system()?, value.parse()?)?),
            "keyboard-light" => Ok(keyboard_light()?.set(self.system()?, value.parse()?)?),
            "charge-limit" => Ok(Manager::new(self.system()?.clone()).set_spared(on)?),
            "app-usage" => {
                let mut usage = Usage::load();
                usage.enabled = on;
                Ok(usage.save()?)
            }
            "volume" => pulse::set_volume(value.parse()?),
            "mute" => pulse::set_muted(on),
            "keyboard-layout" => {
                self.hyprland()?.eval(&layout_config(value))?;
                Saved::update_keyboard(Some(value.to_owned()))
            }
            "display-scale" => {
                let displays = self.displays(display)?;
                let scale: f64 = value.parse()?;
                self.hyprland()?
                    .eval(&monitor_spec(&displays.chosen, scale, None))?;
                Saved::change(|saved| {
                    saved.change_display(&displays.chosen.name, &displays.all, |d| {
                        d.scale = Some(scale)
                    });
                })
            }
            "display-mirror" => {
                let displays = self.displays(display)?;
                let others: Vec<&Monitor> = displays
                    .all
                    .iter()
                    .filter(|m| m.name != displays.chosen.name)
                    .collect();
                if others.is_empty() {
                    return Err("there is only one display".into());
                }
                for monitor in others {
                    let mirror = on.then_some(displays.chosen.name.as_str());
                    self.hyprland()?
                        .eval(&monitor_spec(monitor, monitor.scale, mirror))?;
                    Saved::change(|saved| {
                        saved.change_display(&monitor.name, &displays.all, |d| {
                            d.mirror = Some(mirror.unwrap_or_default().to_owned())
                        });
                    })?;
                }
                Ok(())
            }
            other => Err(format!("{other} can't be changed yet").into()),
        }
    }

    fn hyprland(&self) -> Result<&Instance, Error> {
        self.hyprland
            .as_ref()
            .ok_or_else(|| "the display settings need Hyprland".into())
    }

    /// Every display that is on, and the one named `name`, or the focused one.
    fn displays(&self, name: Option<&str>) -> Result<Displays, Error> {
        let all: Vec<Monitor> = self
            .hyprland()?
            .all_monitors()?
            .into_iter()
            .filter(|m| !m.disabled)
            .collect();
        let chosen = match name {
            Some(name) => all
                .iter()
                .find(|m| m.name == name)
                .ok_or_else(|| format!("the display {name} is no longer there"))?,
            None => all
                .iter()
                .find(|m| m.focused)
                .or(all.first())
                .ok_or("there is no display")?,
        };
        let chosen = chosen.clone();
        Ok(Displays { all, chosen })
    }

    pub(crate) fn session(&self) -> Result<&Connection, Error> {
        connect(&self.session, zbus::blocking::connection::Builder::session)
    }

    fn system(&self) -> Result<&Connection, Error> {
        connect(&self.system, zbus::blocking::connection::Builder::system)
    }
}

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const PROFILES: &str = "org.freedesktop.UPower.PowerProfiles";
const PROFILES_PATH: &str = "/org/freedesktop/UPower/PowerProfiles";

struct Displays {
    all: Vec<Monitor>,
    chosen: Monitor,
}

/// A change of `key` for the record: its value, the one before, and the display it was made to.
fn record(key: &str, value: &str, was: &str, display: Option<&str>) -> Value {
    let mut record = json!({ "setting": key, "value": value, "was": was });
    if let Some(display) = display {
        record["display"] = json!(display);
    }
    record
}

/// Hyprland's config for the keyboard layout `layout`, with no variant (one variant belongs to
/// one layout: Dvorak of "us" isn't a variant of "de").
pub fn layout_config(layout: &str) -> String {
    format!(
        "hl.config({{ input = {{ kb_layout = {}, kb_variant = \"\" }} }})",
        lua_string(layout)
    )
}

/// A scale as the setting takes it: `1`, `1.25`.
fn scale_value(scale: f64) -> String {
    let text = format!("{scale:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Hyprland's rule for `monitor` with its mode and position as they are now, so only the scale
/// and the mirroring change. A mirrored display is placed automatically when it stops mirroring.
/// The mirror is always given: a rule without one leaves a display mirroring.
pub fn monitor_spec(monitor: &Monitor, scale: f64, mirror: Option<&str>) -> String {
    let mode = format!(
        "{}x{}@{:.2}",
        monitor.width, monitor.height, monitor.refresh_rate
    );
    let position = if monitor.mirrors() {
        "auto".to_owned()
    } else {
        format!("{}x{}", monitor.x, monitor.y)
    };
    let mut spec = format!(
        "hl.monitor({{ output = {}, mode = {}, position = {}, scale = {scale}",
        lua_string(&monitor.name),
        lua_string(&mode),
        lua_string(&position)
    );
    spec += &format!(", mirror = {} }})", lua_string(mirror.unwrap_or("")));
    spec
}

/// The connection in `cell`, made on first use.
fn connect(
    cell: &OnceLock<Connection>,
    builder: fn() -> zbus::Result<zbus::blocking::connection::Builder<'static>>,
) -> Result<&Connection, Error> {
    if let Some(connection) = cell.get() {
        return Ok(connection);
    }
    let connection = builder()?.method_timeout(TIMEOUT).build()?;
    Ok(cell.get_or_init(|| connection))
}

fn known(key: &str) -> Result<&'static Setting, Error> {
    settings::setting(key).ok_or_else(|| {
        let keys: Vec<&str> = settings::SETTINGS.iter().map(|s| s.key).collect();
        format!("no setting {key:?}; there are {}", keys.join(", ")).into()
    })
}

/// Whether `word` is in the setting's key, title or names.
fn matches(setting: &Setting, word: &str) -> bool {
    setting.key.contains(word)
        || setting.title.to_lowercase().contains(word)
        || setting.names.iter().any(|n| n.contains(word))
}

fn switch(on: bool) -> String {
    if on { "on" } else { "off" }.into()
}

/// What it means when a service can't be reached: not installed, which is said plainly, or
/// something else, which is told as it is.
fn unavailable(what: &str, error: Error) -> Error {
    if error.to_string().contains("ServiceUnknown") {
        format!("{what} aren't available on this computer").into()
    } else {
        format!("{what} can't be reached: {error}").into()
    }
}

fn proxy<'a>(
    connection: &'a Connection,
    destination: &'static str,
    path: &'a str,
    interface: &'static str,
) -> Result<Proxy<'a>, Error> {
    let proxy = zbus::blocking::proxy::Builder::<Proxy<'a>>::new(connection)
        .destination(destination)?
        .path(path)?
        .interface(interface)?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()?;
    Ok(proxy)
}

/// BlueZ's adapters, from its object manager.
fn adapters(system: &Connection) -> Result<Vec<OwnedObjectPath>, Error> {
    type Objects = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>;
    let objects: Objects = proxy(system, BLUEZ, "/", "org.freedesktop.DBus.ObjectManager")?
        .call("GetManagedObjects", &())
        .map_err(|e| unavailable("Bluetooth adapters", e.into()))?;
    let adapters: Vec<OwnedObjectPath> = objects
        .into_iter()
        .filter(|(_, interfaces)| interfaces.contains_key(ADAPTER))
        .map(|(path, _)| path)
        .collect();
    if adapters.is_empty() {
        return Err("this computer has no Bluetooth adapter".into());
    }
    Ok(adapters)
}

/// A value the settings portal gives, as apps read it.
fn portal_setting<T>(session: &Connection, namespace: &str, key: &str) -> Result<T, Error>
where
    T: TryFrom<OwnedValue>,
    T::Error: Into<zvariant::Error>,
{
    let value: OwnedValue = proxy(
        session,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )?
    .call("ReadOne", &(namespace, key))?;
    Ok(T::try_from(value).map_err(Into::into)?)
}

/// Writes a GSettings string key through dconf's writer, as `gsettings set` does: a changeset
/// (`a{smv}`, path to value) in GVariant's encoding. Apps watching the key see the change.
fn gsettings_write(session: &Connection, path: &str, value: &str) -> Result<(), Error> {
    let blob = changeset(path, value)?;
    let _tag: String = proxy(
        session,
        "ca.desrt.dconf",
        "/ca/desrt/dconf/Writer/user",
        "ca.desrt.dconf.Writer",
    )?
    .call("Change", &(blob.as_slice(),))?;
    Ok(())
}

/// A dconf changeset setting `path` to the string `value`: an `a{smv}` (path to value, none to
/// reset) in GVariant's encoding, little endian, as `dconf_changeset_serialise` makes it.
fn changeset(path: &str, value: &str) -> Result<Vec<u8>, Error> {
    Ok(gvariant_changes(&[(path, Some(value))]))
}

/// GVariant's `a{smv}` for string values. Each element of the array and each member of an
/// entry is aligned to its type (8 for the entry and the variant), relative to the start of the
/// array, and a container of variable-size children ends with the offsets where they end (all
/// but an entry's last), each in the fewest bytes that can hold the container's size.
fn gvariant_changes(changes: &[(&str, Option<&str>)]) -> Vec<u8> {
    let mut array = Vec::new();
    let mut ends = Vec::new();
    for (path, value) in changes {
        pad(&mut array, 8);
        let mut entry = path.as_bytes().to_vec();
        entry.push(0);
        let key_end = entry.len();
        pad(&mut entry, 8);
        if let Some(value) = value {
            // A variant: the value, a zero, its type; a maybe of it: that and a zero.
            entry.extend_from_slice(value.as_bytes());
            entry.extend_from_slice(&[0, 0, b's', 0]);
        }
        frame(&mut entry, &[key_end]);
        array.extend_from_slice(&entry);
        ends.push(array.len());
    }
    frame(&mut array, &ends);
    array
}

fn pad(bytes: &mut Vec<u8>, alignment: usize) {
    bytes.resize(bytes.len().next_multiple_of(alignment), 0);
}

/// Appends the framing offsets of a container whose body is `bytes`.
fn frame(bytes: &mut Vec<u8>, offsets: &[usize]) {
    if bytes.is_empty() {
        return;
    }
    let size = [1usize, 2, 4, 8]
        .into_iter()
        .find(|size| *size == 8 || (bytes.len() + offsets.len() * size) < 1usize << (8 * size))
        .expect("8 always fits");
    for offset in offsets {
        bytes.extend_from_slice(&offset.to_le_bytes()[..size]);
    }
}

fn screen_light() -> Result<Light, Error> {
    Light::screen().ok_or_else(|| "this screen's brightness can't be changed (no backlight)".into())
}

fn keyboard_light() -> Result<Light, Error> {
    Light::keyboard().ok_or_else(|| "the keyboard's light can't be changed (it has none)".into())
}

/// Whether every battery that can stops charging early: a laptop can have two.
fn charge_limit(upower: &Manager) -> Result<bool, Error> {
    match upower.spared() {
        Ok(Some(on)) => Ok(on),
        Ok(None) => Err("the charge limit can't be changed (no battery with one)".into()),
        Err(skyarch_system::Error::Missing(_)) => {
            Err("battery settings aren't available on this computer".into())
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Against GLib's own encoding (`GLib.Variant("a{smv}", …).get_data_as_bytes()`).
    #[test]
    fn a_change_that_isnt_kept_is_not_undone_again() {
        let change = |key, was: &str| Change {
            key,
            was: was.into(),
            display: None,
        };
        // The theme was changed, then the scale from 1 to 2, which isn't kept.
        let mut changes = Changes(
            vec![change("theme", "light"), change("display-scale", "1")],
            2,
        );
        changes.rejected(&change("display-scale", "1"), "2");
        assert_eq!(changes.0, [change("theme", "light")]);
        // "Undo that" of the scale took its entry already; it isn't kept, and the theme's stays.
        changes.rejected(&change("display-scale", "2"), "1");
        assert_eq!(changes.0, [change("theme", "light")]);
        // An older change that would bring the rejected value back goes too.
        let mut changes = Changes(
            vec![change("display-scale", "3"), change("theme", "light")],
            2,
        );
        changes.rejected(&change("display-scale", "1"), "3");
        assert_eq!(changes.0, [change("theme", "light")]);
    }

    #[test]
    fn a_change_that_cant_be_put_back_is_an_error() {
        // No compositor to put it back with.
        let mut settings = Settings::default();
        settings.changes.add(Change {
            key: "theme",
            was: "light".into(),
            display: None,
        });
        let result = record("display-scale", "2", "1", Some("DP-1"));
        assert!(settings.put_back(&result).is_err());
        // The older change is untouched, as nothing else was put back in its place.
        assert_eq!(settings.last_change(), Some(("theme", "light")));
    }

    #[test]
    fn a_changeset_is_encoded_as_glib_does() {
        let blob = changeset("/org/gnome/desktop/interface/color-scheme", "prefer-dark").unwrap();
        assert_eq!(
            hex(&blob),
            "2f6f72672f676e6f6d652f6465736b746f702f696e746572666163652f636f6c6f722d736368656d6500\
             0000000000007072656665722d6461726b000073002a40"
        );
        let blob = gvariant_changes(&[("/a", Some("x")), ("/bb", None)]);
        assert_eq!(
            hex(&blob),
            "2f6100000000000078000073000300002f62620000000000040e19"
        );
    }

    fn monitor(name: &str, mirror_of: &str) -> Monitor {
        serde_json::from_value(json!({
            "id": 0, "name": name, "description": "", "width": 2560, "height": 1440,
            "refreshRate": 59.951, "x": 1920, "y": 0, "scale": 1.0, "transform": 0,
            "focused": true, "disabled": false, "mirrorOf": mirror_of,
            "activeWorkspace": { "id": 1, "name": "1" },
        }))
        .unwrap()
    }

    #[test]
    fn a_display_keeps_its_mode_and_place() {
        assert_eq!(
            monitor_spec(&monitor("DP-1", "none"), 1.25, None),
            r#"hl.monitor({ output = "DP-1", mode = "2560x1440@59.95", position = "1920x0", scale = 1.25, mirror = "" })"#
        );
        // Mirroring places it nowhere of its own; it gets a place when it stops.
        assert_eq!(
            monitor_spec(&monitor("HDMI-A-1", "0"), 1.0, None),
            r#"hl.monitor({ output = "HDMI-A-1", mode = "2560x1440@59.95", position = "auto", scale = 1, mirror = "" })"#
        );
        assert!(
            monitor_spec(&monitor("HDMI-A-1", "none"), 1.0, Some("eDP-1"))
                .ends_with(r#", mirror = "eDP-1" })"#)
        );
        // A name can't end the string.
        assert!(monitor_spec(&monitor("x\") })", "none"), 1.0, None).contains(r#""x\") })""#));
    }

    #[test]
    fn a_scale_reads_as_the_setting_takes_it() {
        assert_eq!(scale_value(1.0), "1");
        assert_eq!(scale_value(1.25), "1.25");
        assert_eq!(scale_value(1.5), "1.5");
        assert_eq!(scale_value(2.0), "2");
    }

    /// One of UPower's devices, with a charge limit or without.
    struct Battery {
        limit: Option<bool>,
    }

    #[zbus::interface(name = "org.freedesktop.UPower.Device")]
    impl Battery {
        #[zbus(property, name = "Type")]
        fn kind(&self) -> u32 {
            2
        }

        #[zbus(property)]
        fn power_supply(&self) -> bool {
            true
        }

        #[zbus(property)]
        fn is_present(&self) -> bool {
            true
        }

        #[zbus(property)]
        fn charge_threshold_supported(&self) -> bool {
            self.limit.is_some()
        }

        #[zbus(property)]
        fn charge_threshold_enabled(&self) -> bool {
            self.limit == Some(true)
        }

        fn enable_charge_threshold(&mut self, on: bool) -> zbus::fdo::Result<()> {
            let limit = self.limit.as_mut();
            *limit.ok_or(zbus::fdo::Error::NotSupported("no limit".into()))? = on;
            Ok(())
        }
    }

    struct UPower(usize);

    #[zbus::interface(name = "org.freedesktop.UPower")]
    impl UPower {
        fn enumerate_devices(&self) -> Vec<OwnedObjectPath> {
            (0..self.0)
                .map(|n| OwnedObjectPath::try_from(device_path(n)).unwrap())
                .collect()
        }
    }

    fn device_path(n: usize) -> String {
        format!("/org/freedesktop/UPower/devices/device{n}")
    }

    /// Settings on a system bus where UPower has batteries with these charge limits, or without,
    /// and UPower's side of it.
    fn with_batteries(limits: &[Option<bool>]) -> (Settings, Connection) {
        use zbus::blocking::connection::Builder;
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        let limits = limits.to_vec();
        let upower = std::thread::spawn(move || {
            let mut builder = Builder::async_io_unix_stream(theirs)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .serve_at("/org/freedesktop/UPower", UPower(limits.len()))
                .unwrap();
            for (n, limit) in limits.into_iter().enumerate() {
                builder = builder.serve_at(device_path(n), Battery { limit }).unwrap();
            }
            builder.build().unwrap()
        });
        let system = Builder::async_io_unix_stream(ours).p2p().build().unwrap();
        let settings = Settings {
            system: OnceLock::from(system),
            ..Settings::default()
        };
        (settings, upower.join().unwrap())
    }

    #[test]
    fn a_charge_limit_is_every_batterys() {
        let (mut settings, upower) = with_batteries(&[None, Some(true), Some(false)]);
        let limits = |upower: &Connection| {
            [1, 2].map(|n| {
                let battery = upower
                    .object_server()
                    .interface::<_, Battery>(device_path(n));
                battery.unwrap().get().limit.unwrap()
            })
        };
        // One of two isn't on, and off turns off that one too.
        assert_eq!(settings.get("charge-limit").unwrap(), "off");
        settings.set("charge-limit", "off").unwrap();
        assert_eq!(limits(&upower), [false, false]);
        settings.set("charge-limit", "on").unwrap();
        assert_eq!(limits(&upower), [true, true]);
        assert_eq!(settings.get("charge-limit").unwrap(), "on");
        settings.undo().unwrap();
        assert_eq!(limits(&upower), [false, false]);

        let (settings, _upower) = with_batteries(&[None]);
        let error = settings.get("charge-limit").unwrap_err().to_string();
        assert!(error.contains("can't be changed"), "{error}");
    }

    #[test]
    fn an_unknown_setting_lists_the_known_ones() {
        let error = Settings::default().get("volume-of-the-moon").unwrap_err();
        assert!(error.to_string().contains("theme"));
    }
}
