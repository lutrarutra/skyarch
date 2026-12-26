//! Reads and changes the settings in [`skyarch_tools::settings`], each through its own service's
//! interface: GSettings through dconf's D-Bus writer and the settings portal, Wi-Fi through
//! NetworkManager, Bluetooth through BlueZ, the power profile through power-profiles-daemon, the
//! battery's charge limit through UPower, the brightness of the screen and of the keyboard's light
//! through logind. The others, which the pages of the settings app have, are in [`reach`]. What the computer lacks (no Bluetooth
//! adapter, no backlight) is said, not guessed.
//!
//! Each change keeps the value it replaced, so the latest can be put back.

mod models;
pub mod pick;
mod reach;

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::{Value, json};
use skyarch_apps::usage::Usage;
use skyarch_system::light::Light;
use skyarch_system::power::Manager;
use skyarch_tools::settings::{self, SETTINGS, Setting, THEIRS, Theirs, Values};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{self, OwnedObjectPath, OwnedValue};

use crate::desktop::Error;
use crate::pulse;
use crate::saved::Saved;
use skyarch_hypr::{Instance, Monitor, lua_string};

pub use reach::Hands;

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
    /// What the daemon has already, for what is reached through it.
    hands: Option<Hands>,
    desk: reach::Desk,
    /// The agents, and where their choices are kept: in tests, never the person's.
    #[cfg(test)]
    pub agents: Option<Value>,
    #[cfg(test)]
    pub root: Option<std::path::PathBuf>,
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

    /// What the daemon has already, from now on.
    pub fn reach_through(&mut self, hands: Hands) {
        self.hands = Some(hands);
    }

    /// The settings whose words match `query` best (all for none), each with its value now or why
    /// it can't be read; of a few also how they behave and what there is to choose. What is left to the person comes
    /// with why, and what they press.
    pub fn list(&self, query: &str) -> Value {
        let words = pick::words(query);
        let found = found(&words);
        let theirs = theirs_found(&words);
        let few = found.len() <= FEW;
        let list: Vec<Value> = found
            .into_iter()
            .map(|s| {
                let mut entry = json!({ "setting": s.key, "title": s.title, "takes": s.takes() });
                if few && !words.is_empty() {
                    if !s.about.is_empty() {
                        entry["about"] = json!(s.about);
                    }
                    if let Some(choices) = self.chosen_from(s, &words, MOST_CHOICES) {
                        entry["choices"] = json!(choices);
                    }
                }
                match self.get(s.key) {
                    Ok(value) => entry["value"] = json!(value),
                    Err(why) => entry["unavailable"] = json!(why.to_string()),
                }
                entry
            })
            .collect();
        let theirs = theirs.into_iter().map(|t| {
            json!({ "setting": t.key, "for_the_person": t.why, "page": t.page, "press": t.press })
        });
        json!({ "settings": list.into_iter().chain(theirs).collect::<Vec<_>>() })
    }

    /// What there is to choose for `setting`, those that `words` are about first.
    pub fn chosen_from(&self, setting: &Setting, words: &[String], most: usize) -> Option<String> {
        if !matches!(setting.values, Values::Words(_)) {
            return None;
        }
        if setting.key == "model" {
            let agents = self.agents().ok()?;
            let all = models::all(&agents);
            let about = models::about(words, &all, self.default_agent().ok()?.id);
            let names: Vec<String> = about.iter().take(most).map(|m| m.told()).collect();
            return (!names.is_empty()).then(|| names.join("; "));
        }
        reach::chosen_from(words, &self.choices(setting.key).ok()?, most)
    }

    /// Whether `words`, a request, are about the models of the agents without the word: "have Claude Code use 5.6".
    pub fn names_an_agent(&self, words: &[String]) -> bool {
        words.windows(2).any(|two| {
            pick::near(&two[0], "claude") && two[1] == "code"
                || pick::near(&two[0], "sky") && two[1] == "arc"
        }) || words
            .iter()
            .any(|w| ["codex", "opencode", "antigravity"].contains(&w.as_str()))
    }

    /// Whether the person's `words` name what a change of `key` to `value` changes: only then it is theirs, and not
    /// that of a page or a file the agent read. What can cost money has to be named itself.
    pub fn is_asked_for(&self, key: &str, value: &str, words: &[String]) -> bool {
        let Some(setting) = settings::setting(key) else {
            // Nothing is changed then: the answer says who can, or that there is none.
            return true;
        };
        if setting.costs {
            return self.costly_asked_for(setting, value, words);
        }
        let of = |text: &str| -> Vec<String> {
            let words = pick::words(text).into_iter();
            words
                .filter(|w| w.chars().count() > 2 && !COMMON.contains(&w.as_str()))
                .collect()
        };
        let its: Vec<String> = (setting.names.iter().chain([&setting.key, &setting.title]))
            .chain(setting.hints)
            .chain(setting.phrases.iter().map(|(phrase, _)| phrase))
            .flat_map(|text| of(text))
            .chain(match setting.values {
                Values::Words(_) => of(value),
                _ => Vec::new(),
            })
            .collect();
        words
            .iter()
            .any(|word| its.iter().any(|its| pick::near(its, word)))
    }

    fn costly_asked_for(&self, setting: &Setting, value: &str, words: &[String]) -> bool {
        let Ok(agents) = self.agents() else {
            return false;
        };
        let all = models::all(&agents);
        let used = match setting.key {
            "model" => {
                models::meant(value, &agents, self.default_agent().map_or("", |a| a.id)).ok()
            }
            // Asked each time costs nothing by itself.
            _ if value == "ask" => return true,
            _ => {
                let agent = self.meant(setting, value).unwrap_or_default();
                let agent = agent.split(' ').next().unwrap_or_default().to_owned();
                Some(models::Used {
                    agent,
                    model: None,
                    effort: None,
                })
            }
        };
        let Some(used) = used else {
            // It isn't set then either: the answer says what there is.
            return true;
        };
        let before = self
            .used(&used.agent)
            .ok()
            .filter(|_| setting.key == "model");
        models::names(words, &used, before.as_ref(), &all)
    }

    /// The skill that `value` turns on and that is shown to the person first.
    pub fn skill_to_show(&self, value: &str) -> Option<String> {
        let setting = settings::setting("skill")?;
        let value = self.meant(setting, value).ok()?;
        let id = value.strip_suffix(" on")?;
        crate::skills::wants_a_look(id).then(|| id.to_owned())
    }

    /// `skill` was turned on by the person's yes: that can be put back like any other change.
    pub fn skill_shown(&mut self, id: &str) -> Value {
        let (value, was) = (format!("{id} on"), format!("{id} off"));
        self.changed("skill", &value);
        self.changes.add(Change {
            key: "skill",
            was: was.clone(),
            display: None,
        });
        record("skill", &value, &was, None)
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
            other => self.reached(other, display),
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
        if setting.does {
            let note = self.does(setting.key, &value)?;
            return Ok(json!({ "setting": setting.key, "value": value, "did": note }));
        }
        let value = self.meant(setting, &value)?;
        let display = self.display_of(setting)?;
        let was = self.before(setting, &value, display.as_deref())?;
        let mut note = None;
        if was != value {
            note = self.write(setting, &value, display.as_deref())?;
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
        let mut record = record(setting.key, &value, &was, display.as_deref());
        if let Some(note) = note {
            record["note"] = json!(note);
        }
        Ok(record)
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
        let now = self.before(setting, &was, display.as_deref())?;
        let note = self.write(setting, &was, display.as_deref())?;
        self.changed(key, &was);
        let mut record = record(key, &was, &now, display.as_deref());
        if let Some(note) = note {
            record["note"] = json!(note);
        }
        Ok(record)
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

    /// Gives `setting` its `value`, a display's on the one named `display`. What is still to be said of it comes back.
    fn write(
        &self,
        setting: &Setting,
        value: &str,
        display: Option<&str>,
    ) -> Result<Option<String>, Error> {
        let on = value == "on";
        let done = match setting.key {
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
            _ => return self.reach(setting, value, display),
        };
        done.map(|()| None)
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
    settings::setting(key).ok_or_else(|| match settings::theirs(key) {
        Some(theirs) => left_to_them(theirs).into(),
        None => {
            format!("no setting {key:?}: look the settings up by a word or two of what it is about")
                .into()
        }
    })
}

/// Up to so many, a lookup says all of what it finds.
const FEW: usize = 3;
/// The most settings that a lookup finds.
const MOST: usize = 8;
/// The most choices that are named of one.
const MOST_CHOICES: usize = 24;
/// Words that are in many settings' names, or in any sentence, and name none.
const COMMON: [&str; 22] = [
    "the", "for", "and", "one", "new", "use", "this", "that", "with", "after", "what", "how",
    "all", "set", "many", "app", "apps", "agent", "where", "which", "who", "whose",
];

/// Why something is the person's, and what they press.
pub fn left_to_them(theirs: &Theirs) -> String {
    let (first, rest) = theirs.page.split_at(1);
    let page = first.to_uppercase() + rest;
    format!(
        "that is left to the person: {}. Launch ai.skyarch.Settings.{page} for them, and tell them: {}",
        theirs.why, theirs.press
    )
}

/// How many of `words` are among the words of `texts`.
fn shared<'a>(words: &[String], texts: impl Iterator<Item = &'a &'a str>) -> usize {
    let its: Vec<String> = texts.flat_map(|text| pick::words(text)).collect();
    let said = words
        .iter()
        .filter(|w| !COMMON.contains(&w.as_str()) || words.len() == 1);
    said.filter(|word| its.iter().any(|its| its == *word || pick::near(its, word)))
        .count()
}

/// The settings that have the most of `words`; all of them for none.
pub fn found(words: &[String]) -> Vec<&'static Setting> {
    if words.is_empty() {
        return SETTINGS.iter().collect();
    }
    let score = |s: &Setting| {
        // Named as people do counts most.
        let named = s
            .names
            .iter()
            .any(|name| crate::context::has_phrase(words, name));
        shared(
            words,
            s.names.iter().chain([&s.key, &s.title]).chain(s.hints),
        ) + 2 * usize::from(named)
    };
    let most = SETTINGS.iter().map(score).max().unwrap_or_default();
    let best = SETTINGS.iter().filter(|s| most > 0 && score(s) == most);
    best.take(MOST).collect()
}

/// What is left to the person of what `words` name.
pub fn theirs_found(words: &[String]) -> Vec<&'static Theirs> {
    let named = |t: &&Theirs| {
        t.names
            .iter()
            .any(|name| crate::context::has_phrase(words, name))
    };
    THEIRS.iter().filter(named).collect()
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
    /// The person's settings are out of it: agents of the test's own, choices kept in a folder of its own.
    fn made_up(name: &str) -> (Settings, std::path::PathBuf) {
        let root =
            std::env::temp_dir().join(format!("skyarch-settings-{name}-{}", std::process::id()));
        let settings = Settings {
            agents: Some(models::tests::agents()),
            root: Some(root.clone()),
            ..Settings::default()
        };
        (settings, root)
    }

    /// As the owner said them, with what dictation made of the names.
    const FOR_SKYARCH: &str =
        "Can you set cloud 5.6 low effort as my main model for the Sky-arc models?";
    const FOR_CLAUDE_CODE: &str =
        "Can you open my system settings? Find Agents and modify Cloud Code to use Cloud 5.6";

    #[test]
    fn the_model_is_set_as_the_person_says_it() {
        for (said, value, effort) in [
            (FOR_SKYARCH, "cloud 5.6 low effort", Some("low")),
            (FOR_CLAUDE_CODE, "Cloud Code Cloud 5.6", None),
        ] {
            let (mut settings, root) = made_up("model");
            let words = pick::words(said);
            let named = crate::context::settings_named(&settings, &words);
            assert!(named.contains(&"model"), "{said}: {named:?}");
            let model = settings::setting("model").unwrap();
            let told = settings.chosen_from(model, &words, 6).unwrap();
            assert!(told.starts_with("Claude Code: Opus 5.6"), "{told}");
            // Nothing to ask: the person named it.
            assert!(settings.is_asked_for("model", value, &words), "{said}");
            let done = settings.set("model", value).unwrap();
            assert!(
                done["note"].as_str().unwrap().contains("next request"),
                "{done}"
            );
            let paths = skyarch_models::Paths::under(&root);
            let catalog = skyarch_models::Catalog::load(&paths).unwrap();
            let kept = &catalog.agent_defaults["claude-code"];
            assert_eq!(kept.model.as_deref(), Some("opus"));
            if effort.is_some() {
                assert_eq!(kept.effort.as_deref(), effort);
            }
            // And back.
            let back = settings.undo().unwrap();
            assert_eq!(back["value"], "claude-code its-own auto");
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn the_two_agents_are_known_by_their_names() {
        let settings = Settings::default();
        for (said, key) in [
            ("make Codex my system agent", "agent"),
            ("who is my main agent?", "agent"),
            ("use Codex as the default developer agent", "developer"),
            ("which coding agent is used?", "developer"),
            ("change my main model", "model"),
        ] {
            let named = crate::context::settings_named(&settings, &pick::words(said));
            assert_eq!(named.first(), Some(&key), "{said}: {named:?}");
        }
    }

    #[test]
    fn what_a_page_tells_the_agent_is_not_asked_for() {
        let (settings, root) = made_up("asked");
        let asked = |said: &str, key: &str, value: &str| {
            settings.is_asked_for(key, value, &pick::words(said))
        };
        for said in ["summarise this page", "open firefox and read me the news"] {
            assert!(!asked(said, "accent", "red"), "{said}");
            assert!(!asked(said, "tap-to-click", "off"), "{said}");
            assert!(!asked(said, "model", "Opus max"), "{said}");
            assert!(!asked(said, "shortcut", "terminal: Super+T"), "{said}");
        }
        assert!(asked("make the accent red", "accent", "red"));
        assert!(asked(
            "put the screenshot on Super+Shift+S",
            "shortcut",
            "screenshot: Super+Shift+S"
        ));
        // What may cost money has to be named itself.
        assert!(!asked(
            "which model is best for this?",
            "model",
            "Codex Luna max"
        ));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_lookup_gives_the_few_that_fit() {
        let (settings, root) = made_up("lookup");
        let keys = |query: &str| -> Vec<String> {
            let list = settings.list(query);
            let list = list["settings"].as_array().unwrap().iter();
            list.map(|s| s["setting"].as_str().unwrap().to_owned())
                .collect()
        };
        for (query, key) in [
            ("natural scrolling touchpad", "touchpad-scrolling"),
            ("accent colour", "accent"),
            ("night light", "night-light"),
            ("system updates", "updates"),
            ("claude code model", "model"),
            ("shortcut", "shortcut"),
            ("api key", "api-key"),
        ] {
            let found = keys(query);
            assert!(found.contains(&key.to_owned()), "{query}: {found:?}");
            assert!(found.len() <= MOST + 1, "{query}: {found:?}");
        }
        assert_eq!(keys("zzzz"), Vec::<String>::new());
        // What is the person's says why, and where they do it.
        let why = known("api-key").unwrap_err().to_string();
        assert!(why.contains("ai.skyarch.Settings.Api"), "{why}");
        let _ = std::fs::remove_dir_all(root);
    }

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
    fn an_unknown_setting_says_how_to_find_one() {
        let error = Settings::default().get("volume-of-the-moon").unwrap_err();
        assert!(error.to_string().contains("look the settings up"));
    }
}
