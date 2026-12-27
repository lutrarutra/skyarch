//! What the settings beyond the first few are read from and written to: the same places as the pages of the settings
//! app, so an open page shows a change at once. GSettings through GLib's own `gsettings` and `gio`, which know each
//! key's default and which of several `mimeapps.list` counts; the rest through what the daemon has already (the night
//! light, the displays, voice, updates) and the services of the system.
//!
//! What asks the person for their password or takes long goes on beside the agent ([`soon`]): the seat isn't held for it.

use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;
use skyarch_apps::Apps;
use skyarch_apps::kinds::{BROWSER, KINDS, PDF};
use skyarch_icons::Sets;
use skyarch_models::terminal::{self, Developer};
use skyarch_models::{Paths, agents, local};
use skyarch_own::{Places, features};
use skyarch_system::desktop::{self, Change as Shown, Input, InputChange, Side, When};
use skyarch_system::idle::{After, AfterChoice, Choice, Idle, Lid, Service};
use skyarch_system::keys::Keys;
use skyarch_system::shortcuts::{Changes as Bound, Offer, Shortcut, Shortcuts, opening};
use skyarch_system::updates::{Anew, State};
use skyarch_system::{bluetooth, network, region, regions, sound};
use skyarch_tools::settings::Setting;
use zbus::blocking::Connection;

use super::models::{self, Used};
use super::pick::{self, One, words};
use super::{Settings, switch};
use crate::desktop::Error;
use crate::displays::Displays;
use crate::night::Night;
use crate::updates::Updates;
use crate::voice::Voice;
use crate::{input, shortcuts, stops};

const INTERFACE: &str = "org.gnome.desktop.interface";
const SHELL: &str = "ai.skyarch.Shell";
/// How long something that goes on beside the agent is waited for: most is done by then.
const SOON: Duration = Duration::from_secs(6);
/// How long a look for updates is waited for.
const LOOKING: Duration = Duration::from_secs(12);

/// What the daemon has already.
#[derive(Clone)]
pub struct Hands {
    pub night: Night,
    pub displays: Arc<Displays>,
    pub voice: Arc<Voice>,
    pub updates: Option<Arc<Updates>>,
    /// The connection that serves the daemon's own objects.
    pub bus: Connection,
}

impl std::fmt::Debug for Hands {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Hands")
    }
}

/// Where GSettings are; in tests only in memory, never the person's.
#[derive(Debug, Default)]
pub struct Desk {
    #[cfg(test)]
    pub kept: std::sync::Mutex<std::collections::HashMap<String, String>>,
}

impl Desk {
    /// As GSettings write it: `'dark'`, `true`, `1.25`.
    fn get(&self, schema: &str, key: &str) -> Result<String, Error> {
        #[cfg(test)]
        return (self.kept.lock().unwrap().get(key).cloned())
            .ok_or_else(|| format!("no {schema} {key} in this test").into());
        #[cfg(not(test))]
        ran("gsettings", &["get", schema, key])
    }

    fn set(&self, schema: &str, key: &str, value: &str) -> Result<(), Error> {
        #[cfg(test)]
        {
            let _ = schema;
            self.kept.lock().unwrap().insert(key.into(), value.into());
            Ok(())
        }
        #[cfg(not(test))]
        ran("gsettings", &["set", schema, key, value]).map(drop)
    }

    fn text(&self, schema: &str, key: &str) -> Result<String, Error> {
        let text = self.get(schema, key)?;
        Ok(text.trim_matches(['\'', '"']).to_owned())
    }

    fn set_text(&self, schema: &str, key: &str, value: &str) -> Result<(), Error> {
        let plain = |c: char| !c.is_control() && !"'\"\\".contains(c);
        if !value.chars().all(plain) {
            return Err(format!("{value:?} can't be kept").into());
        }
        self.set(schema, key, &format!("'{value}'"))
    }
}

/// Runs one of GLib's own programs, and gives what it says.
#[cfg(not(test))]
fn ran(program: &str, arguments: &[&str]) -> Result<String, Error> {
    let done = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{program} can't be started: {e}"))?;
    if !done.status.success() {
        let why = String::from_utf8_lossy(&done.stderr);
        return Err(format!("{program}: {}", why.trim()).into());
    }
    Ok(String::from_utf8_lossy(&done.stdout).trim().to_owned())
}

/// Does `work` on a thread of its own and waits a little for it. What takes longer goes on: then this says `meanwhile`.
fn soon(
    meanwhile: &str,
    work: impl FnOnce() -> Result<(), String> + Send + 'static,
) -> Result<Option<String>, Error> {
    let (done, ended) = mpsc::channel();
    std::thread::Builder::new()
        .name("setting".into())
        .spawn(move || {
            let outcome = work();
            if let Err(Err(why)) = done.send(outcome.clone()).map_err(|_| outcome) {
                eprintln!("skyarchd: a setting isn't changed: {why}");
            }
        })?;
    let until = Instant::now() + SOON;
    loop {
        match ended.try_recv() {
            Ok(Ok(())) => return Ok(None),
            Ok(Err(why)) => return Err(why.into()),
            Err(_) if stops::pause_before(until, Duration::from_millis(20)) => {}
            Err(_) => return Ok(Some(meanwhile.to_owned())),
        }
    }
}

const PASSWORD: &str = "it isn't done yet: the system waits for the person to type their password in the window \
                        it shows. Look the setting up to see whether it is";

/// The keys of GSettings that are a switch.
fn switched(key: &str) -> Option<(&'static str, &'static str)> {
    Some(match key {
        "less-motion" => (INTERFACE, "enable-animations"),
        "app-look" => (SHELL, "app-look"),
        "dock" => (SHELL, "dock"),
        "wallpaper" => (SHELL, "wallpaper"),
        "hand-pointer" => (SHELL, "hand-everywhere"),
        "agent-pointer" => (SHELL, "agent-pointer"),
        "do-not-disturb" => (SHELL, "do-not-disturb"),
        _ => return None,
    })
}

/// Those that are words.
fn worded(key: &str) -> Option<(&'static str, &'static str)> {
    Some(match key {
        "accent" => (INTERFACE, "accent-color"),
        "bar" => (SHELL, "bar-position"),
        "screenshot-kind" => (SHELL, "screenshot-kind"),
        _ => return None,
    })
}

/// What voice calls its settings.
fn spoken(key: &str) -> Option<&'static str> {
    Some(match key {
        "voice" => "on",
        "talk-key" => "talk_key",
        "dictation-key" => "dictation_key",
        "voice-language" => "language",
        "voice-model" => "model",
        "voice-stop" => "stop",
        "voice-interrupt" => "interrupt",
        "read-aloud" => "speak",
        "reading-voice" => "voice",
        "reading-speed" => "speed",
        "voice-microphone" => "microphone",
        "voice-speaker" => "output",
        _ => return None,
    })
}

/// Whether a value of `key` names what it is about, as "app-icons on": it is read again for the same one.
fn is_of_one(key: &str) -> bool {
    [
        "model",
        "skill",
        "feature",
        "default-app",
        "shortcut",
        "agent-in-terminal",
        "wifi-by-itself",
        "bluetooth-device",
        "icons",
    ]
    .contains(&key)
}

/// `NAME on` apart.
fn on_or_off(said: &str) -> Result<(String, bool), Error> {
    let said = said.trim();
    let (name, on) = said
        .rsplit_once(' ')
        .ok_or("say its name, and then on or off")?;
    match on.to_lowercase().as_str() {
        "on" => Ok((name.trim().to_owned(), true)),
        "off" => Ok((name.trim().to_owned(), false)),
        _ => Err("say its name, and then on or off".into()),
    }
}

fn paths() -> Result<Paths, Error> {
    Ok(Paths::user()?)
}

impl Settings {
    fn hands(&self) -> Result<&Hands, Error> {
        self.hands
            .as_ref()
            .ok_or_else(|| "it can only be reached while skyarch's daemon runs".into())
    }

    /// The agents as `Agents1` tells them.
    pub fn agents(&self) -> Result<Value, Error> {
        #[cfg(test)]
        if let Some(agents) = &self.agents {
            return Ok(agents.clone());
        }
        Ok(crate::bus::agents_told(&self.hands()?.bus)?)
    }

    fn model_paths(&self) -> Result<Paths, Error> {
        #[cfg(test)]
        if let Some(root) = &self.root {
            return Ok(Paths::under(root));
        }
        paths()
    }

    /// The agent of new chats.
    pub fn default_agent(&self) -> Result<&'static agents::Agent, Error> {
        Ok(agents::chosen(&self.model_paths()?)?)
    }

    fn models_changed(&self) {
        if let Some(hands) = &self.hands {
            crate::bus::models_changed(&hands.bus);
        }
    }

    fn voice(&self, key: &str) -> Result<Value, Error> {
        let shown = self.hands()?.voice.shown();
        let json = match key {
            "voice-microphone" => shown.microphones,
            "voice-speaker" => shown.outputs,
            "voice-model" => shown.models,
            "reading-voice" => shown.voices,
            _ => shown.settings,
        };
        Ok(serde_json::from_str(&json)?)
    }

    /// What the setting's value can be, where it is one of what this computer has.
    pub fn choices(&self, key: &str) -> Result<Vec<One>, Error> {
        let listed = |all: Value| -> Vec<One> {
            let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
            let all = all.as_array().cloned().unwrap_or_default();
            all.iter()
                .filter(|one| one["downloaded"] != false)
                .map(|one| One::new(text(&one["id"]), text(&one["name"])))
                .collect()
        };
        let auto = || One::new("auto", "auto");
        Ok(match key {
            "model" => models::all(&self.agents()?)
                .iter()
                .map(|m| One::new(format!("{} {}", m.agent, m.id), m.told()))
                .collect(),
            "agent" => {
                let agents = self.agents()?;
                let agents = agents.as_array().cloned().unwrap_or_default();
                let can = |a: &&Value| a["off"] != true && a["installed"] != false;
                let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
                (agents.iter().filter(can))
                    .map(|a| One::new(text(&a["id"]), text(&a["name"])))
                    .collect()
            }
            "developer" => {
                let mut all: Vec<One> = terminal::developers(&self.model_paths()?)
                    .iter()
                    .map(|found| {
                        let (whose, words) = match found.own {
                            true => ("own", "the person's own"),
                            false => ("copy", "skyarch's copy"),
                        };
                        One::new(
                            format!("{} {whose}", found.agent.id),
                            format!("{}, {words}", found.agent.name),
                        )
                    })
                    .collect();
                all.push(One::new("ask", "ask each time"));
                all
            }
            "agent-in-terminal" => agents::AGENTS
                .iter()
                .filter(|a| a.is_harness())
                .map(|a| One::new(a.id, a.name))
                .collect(),
            "skill" => skyarch_skills::list()
                .into_iter()
                .filter(|skill| skill.problem.is_none())
                // Whose it is, for the person to know which of the three kinds they switch.
                .map(|skill| {
                    let kind = skill.kind.title().to_lowercase();
                    One::new(skill.id, format!("{} ({kind})", skill.name))
                })
                .collect(),
            "feature" => self
                .features()?
                .into_iter()
                .filter(|feature| !feature.fixed)
                .map(|feature| One::new(feature.name.clone(), feature.name))
                .collect(),
            "icons" => {
                let sets = Sets::here().ok_or("there is no home folder")?;
                let mut all: Vec<One> = sets
                    .all()
                    .into_iter()
                    .map(|set| One::new(set.id, set.name))
                    .collect();
                let drafts = skyarch_draw::Drafts::here().map(|drafts| drafts.all());
                all.extend(drafts.into_iter().flatten().map(|draft| {
                    One::new(
                        format!("draft:{}", draft.id),
                        format!("{} (a draft)", draft.name),
                    )
                }));
                all
            }
            "sky-city" | "time-zone" => {
                let zones = regions::zones().into_iter();
                let zones = zones.filter(|zone| key == "time-zone" || zone.id != "UTC");
                let zones = zones.map(|zone| One::new(zone.id, zone.name));
                match key {
                    "sky-city" => std::iter::once(auto()).chain(zones).collect(),
                    _ => zones.collect(),
                }
            }
            "language" | "formats" => regions::languages()
                .into_iter()
                .map(|language| One::new(language.id, language.name))
                .collect(),
            "speakers" | "microphone" => {
                let sound = sound::Server::session().read()?;
                let devices = match key {
                    "speakers" => sound.outputs,
                    _ => sound.microphones,
                };
                (devices.into_iter())
                    .map(|device| One::new(device.name.clone(), device.name))
                    .collect()
            }
            "voice-microphone" | "voice-speaker" | "voice-model" | "reading-voice" => {
                let mut all = listed(self.voice(key)?);
                all.push(auto());
                all
            }
            "wifi-network" | "wifi-by-itself" => {
                let mut all = known_networks()?;
                if key == "wifi-network" {
                    all.push(One::new("none", "none"));
                }
                all
            }
            "bluetooth-device" => bluetooth::Manager::system()?
                .read()?
                .paired
                .into_iter()
                .map(|device| One::new(device.name.clone(), device.name))
                .collect(),
            "shortcut" => shortcuts::read(self.hyprland()?)?
                .shortcuts
                .into_iter()
                .map(|one| {
                    let keys: Vec<String> = one.keys().iter().map(Keys::words).collect();
                    let keys = if keys.is_empty() {
                        "no keys".into()
                    } else {
                        keys.join(", ")
                    };
                    One::new(one.name, format!("{} ({keys})", one.description))
                })
                .collect(),
            "default-app" => {
                let apps = Apps::load();
                (KINDS.iter().map(|kind| kind.name).chain(["Terminal"]))
                    .map(|kind| {
                        let app = kinds_app(&apps, kind);
                        let app = app.map_or("none", |id| {
                            apps.by_id(&id).map_or("none", |app| app.name.as_str())
                        });
                        One::new(kind, format!("{kind} {app}"))
                    })
                    .collect()
            }
            "display-resolution" => (self.display()?.0.sizes().into_iter())
                .map(|(width, height)| format!("{width}x{height}"))
                .map(|size| One::new(size.clone(), size))
                .collect(),
            "display-refresh-rate" => (self.display()?.0.rates().into_iter())
                .map(rate)
                .map(|rate| One::new(rate.clone(), rate))
                .collect(),
            _ => Vec::new(),
        })
    }

    fn features(&self) -> Result<Vec<features::Feature>, Error> {
        let places = Places::user().ok_or("there is no home folder")?;
        Ok(features::look(&places, &[])?.features)
    }

    /// The feature `name`, where turning it on changes something that keeps the person safe: what that is.
    pub fn guards_changed_by(&self, value: &str) -> Vec<String> {
        let Ok((name, true)) = on_or_off(value) else {
            return Vec::new();
        };
        let features = self.features().unwrap_or_default();
        let it = features
            .into_iter()
            .find(|f| f.name == name && !f.on && !f.runs);
        it.map(|f| f.guards).unwrap_or_default()
    }

    /// The display that has the focus, and all.
    fn display(&self) -> Result<(desktop::Display, desktop::Displays), Error> {
        let name = self.displays(None)?.chosen.name;
        self.display_named(&name)
    }

    fn display_named(&self, name: &str) -> Result<(desktop::Display, desktop::Displays), Error> {
        let all = self.hands()?.displays.read()?;
        let display = all.displays.iter().find(|d| d.now.name == name);
        let display = display.ok_or_else(|| format!("the display {name} is no longer there"))?;
        Ok((display.clone(), all.clone()))
    }

    fn input(&self) -> Result<Input, Error> {
        input::read(self.hyprland()?)
    }

    /// The value now. Of a setting about one of several, all of them in few words.
    pub(super) fn reached(&self, key: &str, display: Option<&str>) -> Result<String, Error> {
        if let Some((schema, name)) = switched(key) {
            let on = self.desk.get(schema, name)? == "true";
            return Ok(switch(on != (key == "less-motion")));
        }
        if let Some((schema, name)) = worded(key) {
            return self.desk.text(schema, name);
        }
        if let Some(name) = spoken(key) {
            let shown = self.hands()?.voice.shown();
            let settings: Value = serde_json::from_str(&shown.settings)?;
            return Ok(match (&settings[name], key) {
                (Value::Bool(on), _) => switch(*on),
                (Value::Number(speed), _) => {
                    ((speed.as_f64().unwrap_or(1.0) * 100.0).round() as u32).to_string()
                }
                (Value::String(text), "talk-key" | "dictation-key") if text.is_empty() => {
                    "none".into()
                }
                (Value::String(text), _) => text.clone(),
                _ => "auto".into(),
            });
        }
        let touchpad = || -> Result<desktop::Touchpad, Error> {
            Ok(self
                .input()?
                .touchpad
                .ok_or("this computer has no touchpad")?)
        };
        Ok(match key {
            "text-size" => {
                let factor: f64 = self.desk.get(INTERFACE, "text-scaling-factor")?.parse()?;
                ((factor * 100.0).round() as u32).to_string()
            }
            "sky-city" => {
                let city = self.desk.text(SHELL, "sky-city")?;
                if city.is_empty() { "auto".into() } else { city }
            }
            "icons" => {
                let light = self.desk.text(SHELL, "icons-light")?;
                let dark = self.desk.text(SHELL, "icons-dark")?;
                icons_written(&light, &dark)
            }
            "key-repeat-delay" => self.input()?.repeat_delay.to_string(),
            "key-repeat-speed" => self.input()?.repeat_rate.to_string(),
            "pointer-speed" => ((self.input()?.speed * 50.0 + 50.0).round() as u32).to_string(),
            "pointer-acceleration" => switch(self.input()?.acceleration),
            "mouse-scrolling" => switch(self.input()?.natural_scroll),
            "left-handed" => switch(self.input()?.left_handed),
            "touchpad-scrolling" => switch(touchpad()?.natural_scroll),
            "tap-to-click" => switch(touchpad()?.tap),
            "touchpad-while-typing" => switch(touchpad()?.off_while_typing),
            "night-light" => match self.hands()?.night.read().when {
                When::Off => "off".into(),
                When::On => "on".into(),
                When::Night => "night".into(),
            },
            "night-light-warmth" => self.hands()?.night.read().warmth.to_string(),
            "display-resolution"
            | "display-refresh-rate"
            | "display-turned"
            | "display-position" => {
                let (display, all) = match display {
                    Some(name) => self.display_named(name)?,
                    None => self.display()?,
                };
                match key {
                    "display-resolution" => {
                        format!("{}x{}", display.now.mode.width, display.now.mode.height)
                    }
                    "display-refresh-rate" => rate(display.now.mode.refresh),
                    "display-turned" => (u32::from(display.now.turn) * 90).to_string(),
                    _ => {
                        match all.side(&display.now.name) {
                            Some(Side::Right) => "right".into(),
                            Some(Side::Left) => "left".into(),
                            Some(Side::Above) => "above".into(),
                            Some(Side::Below) => "below".into(),
                            None if all.displays.len() < 2 => {
                                return Err("there is only one display".into());
                            }
                            None => return Err(
                                "the others are placed by this one: go to the other display first"
                                    .into(),
                            ),
                        }
                    }
                }
            }
            "speakers" | "microphone" | "microphone-volume" | "microphone-mute" => {
                let sound = sound::Server::session().read()?;
                let (devices, what) = match key {
                    "speakers" => (sound.outputs, "nothing that plays sound"),
                    _ => (sound.microphones, "no microphone"),
                };
                let device = devices.into_iter().find(|device| device.default);
                let device = device.ok_or_else(|| format!("this computer has {what}"))?;
                match key {
                    "microphone-volume" => device.percent.to_string(),
                    "microphone-mute" => switch(device.muted),
                    _ => device.name,
                }
            }
            "screen-off" | "lock-after" | "suspend-after" => {
                let idle = self.idle()?;
                let of = |after: After| minutes(key, after);
                times_written(&idle, of(idle.battery), of(idle.plugged))
            }
            "lid" => {
                let idle = self.idle()?;
                if !idle.has_lid {
                    return Err("this computer has no lid".into());
                }
                match idle.lid {
                    Lid::Suspend => "suspend",
                    Lid::Lock => "lock",
                    Lid::Nothing => "nothing",
                }
                .into()
            }
            "keep-awake" => match self.idle()?.awake {
                None => "off".into(),
                Some(_) => "on".into(),
            },
            "lock" => "unlocked".into(),
            "keyboard-reset" => if self.input()?.kept {
                "something is chosen"
            } else {
                "nothing is chosen"
            }
            .into(),
            "local-models" | "agents-refresh" => "ready".into(),
            "agent" => self.default_agent()?.id.into(),
            "model" => {
                let agent = self.default_agent()?.id;
                self.used(agent)?.written()
            }
            "developer" => {
                let paths = self.model_paths()?;
                let found = terminal::developer(&paths, &terminal::developers(&paths))?;
                found.map_or("ask".into(), |found| {
                    let whose = if found.own { "own" } else { "copy" };
                    format!("{} {whose}", found.agent.id)
                })
            }
            "agent-in-terminal" => {
                let paths = self.model_paths()?;
                let shared = agents::AGENTS.iter().filter(|a| a.is_harness());
                let shared = shared.filter(|a| terminal::is_shared(&paths, a).unwrap_or_default());
                several(shared.map(|a| a.name.to_owned()).collect())
            }
            "skill" => {
                let on = skyarch_skills::list()
                    .into_iter()
                    .filter(|skill| skill.is_on());
                several(on.map(|skill| skill.name).collect())
            }
            "feature" => {
                let on = self.features()?.into_iter().filter(|feature| feature.on);
                several(on.map(|feature| feature.name).collect())
            }
            "default-app" => {
                let all = self.choices(key)?;
                let names: Vec<String> = all.into_iter().map(|one| one.name).collect();
                names.join(", ")
            }
            "shortcut" => {
                let all = shortcuts::read(self.hyprland()?)?.shortcuts;
                let changed = all.iter().filter(|one| one.is_changed()).count();
                format!("{} of them, {changed} changed", all.len())
            }
            "time-zone" => region::Manager::system()?.read()?.zone,
            "automatic-time" => {
                let now = region::Manager::system()?.read()?;
                if !now.can_be_automatic {
                    return Err("no program that sets the clock is installed".into());
                }
                switch(now.automatic)
            }
            "language" => region::Manager::system()?.read()?.language,
            "formats" => {
                let now = region::Manager::system()?.read()?;
                if now.formats.is_empty() {
                    now.language
                } else {
                    now.formats
                }
            }
            "updates" => updates_told(&self.updates()?.state()),
            "daily-updates" => switch(self.updates()?.state().daily),
            "wifi-network" => {
                let wifi = network::Manager::system()?.read()?.wifi;
                let wifi = wifi.ok_or("this computer has no Wi-Fi")?;
                let on = |network: &&network::Network| network.link == network::Link::On;
                let on = wifi.networks.iter().find(on);
                on.map_or("none".into(), |network| network.name.clone())
            }
            "wifi-by-itself" => {
                let networks = known()?.into_iter().filter(|known| known.by_itself);
                several(networks.map(|known| known.name).collect())
            }
            "wired" => {
                let ports = network::Manager::system()?.read()?.wired;
                let port = ports.first().ok_or("this computer has no network cable")?;
                switch(port.link != network::Link::Off)
            }
            "bluetooth-device" => {
                let devices = bluetooth::Manager::system()?.read()?.paired;
                let on = devices.into_iter().filter(|device| device.connected);
                several(on.map(|device| device.name).collect())
            }
            other => return Err(format!("{other} can't be read yet").into()),
        })
    }

    fn idle(&self) -> Result<Idle, Error> {
        Ok(Service::new(self.session()?.clone()).read()?)
    }

    fn updates(&self) -> Result<&Arc<Updates>, Error> {
        let updates = self.hands()?.updates.as_ref();
        updates.ok_or_else(|| "skyarch's updates aren't there".into())
    }

    /// What `agent` uses in new chats.
    pub fn used(&self, agent: &str) -> Result<Used, Error> {
        let agent = agents::Agent::find(agent).ok_or("there is no such agent")?;
        let defaults = agents::defaults_of(&self.model_paths()?, agent)?;
        Ok(Used {
            agent: agent.id.into(),
            model: defaults.model,
            effort: defaults.effort,
        })
    }

    /// `said` as the setting keeps it: what is meant of what this computer has. An error names what there is.
    pub fn meant(&self, setting: &Setting, said: &str) -> Result<String, Error> {
        let key = setting.key;
        let named = |what: &str| -> Result<String, Error> {
            Ok(pick::one(what, said, &self.choices(key)?)?.id.clone())
        };
        let switched = |what: &str| -> Result<String, Error> {
            let (name, on) = on_or_off(said)?;
            let id = pick::one(what, &name, &self.choices(key)?)?.id.clone();
            Ok(format!("{id} {}", switch(on)))
        };
        match key {
            "model" => {
                Ok(models::meant(said, &self.agents()?, self.default_agent()?.id)?.written())
            }
            "agent" => named("agent"),
            "developer" => named("developer agent"),
            "agent-in-terminal" => switched("agent"),
            "skill" => switched("skill"),
            "feature" => switched("feature"),
            "bluetooth-device" => switched("paired device"),
            "wifi-by-itself" => switched("known network"),
            "wifi-network" => named("known network"),
            "sky-city" => named("city"),
            "time-zone" => named("time zone"),
            "language" | "formats" => named("language"),
            "speakers" => named("output"),
            "microphone" => named("microphone"),
            "voice-microphone" | "voice-speaker" => named("device"),
            "voice-model" => named("speech model that is here"),
            "reading-voice" => named("voice that is here"),
            "voice-language" => Ok(said.to_lowercase()),
            "talk-key" | "dictation-key" => match said.to_lowercase().as_str() {
                "default" => Ok("default".into()),
                _ => Ok(keys(said)?.to_string()),
            },
            "display-resolution" => named("resolution on this display"),
            "display-refresh-rate" => named("refresh rate on this display").or_else(|e| {
                let wanted: f64 = said
                    .split([' ', 'H', 'h'])
                    .next()
                    .unwrap_or("")
                    .parse()
                    .map_err(|_| e)?;
                let near = self.choices(key)?;
                let gap = |one: &One| (one.id.parse::<f64>().unwrap_or(0.0) - wanted).abs();
                let near = near.into_iter().filter(|one| gap(one) < 1.0);
                let near = near.min_by(|a, b| gap(a).total_cmp(&gap(b)));
                near.map(|one| one.id)
                    .ok_or_else(|| format!("this display has no rate of {said}").into())
            }),
            "screen-off" | "lock-after" | "suspend-after" => {
                let idle = self.idle()?;
                let of = |after: After| minutes(key, after);
                let (battery, plugged) = times(said, (of(idle.battery), of(idle.plugged)))?;
                Ok(times_written(&idle, battery, plugged))
            }
            "keep-awake" => match said.to_lowercase().as_str() {
                on @ ("on" | "off") => Ok(on.into()),
                said => match amount(said)? {
                    0 => Ok("on".into()),
                    minutes => Ok(minutes.to_string()),
                },
            },
            "icons" => self.icons_meant(said),
            "default-app" => default_app_meant(said),
            "shortcut" => {
                let all = shortcuts::read(self.hyprland()?)?;
                shortcut_meant(said, &all, &Apps::load())
            }
            _ => Ok(said.to_owned()),
        }
    }

    /// The value before `value`: of the same one, where the setting is about one of several.
    pub(super) fn before(
        &self,
        setting: &Setting,
        value: &str,
        display: Option<&str>,
    ) -> Result<String, Error> {
        if !is_of_one(setting.key) {
            return self.get_on(setting.key, display);
        }
        let of = |on: bool| -> Result<String, Error> {
            let (name, _) = on_or_off(value)?;
            Ok(format!("{name} {}", switch(on)))
        };
        let name = || on_or_off(value).map(|(name, _)| name);
        match setting.key {
            "model" => {
                let agent = value.split(' ').next().unwrap_or_default();
                Ok(self.used(agent)?.written())
            }
            "skill" => {
                let id = name()?;
                of(skyarch_skills::list()
                    .iter()
                    .any(|skill| skill.id == id && skill.is_on()))
            }
            "feature" => {
                let id = name()?;
                of(self
                    .features()?
                    .iter()
                    .any(|feature| feature.name == id && feature.on))
            }
            "agent-in-terminal" => {
                let id = name()?;
                let agent = agents::Agent::find(&id).ok_or("there is no such agent")?;
                of(terminal::is_shared(&self.model_paths()?, agent)?)
            }
            "wifi-by-itself" => {
                let id = name()?;
                of(known()?
                    .iter()
                    .any(|known| known.name == id && known.by_itself))
            }
            "bluetooth-device" => {
                let id = name()?;
                let devices = bluetooth::Manager::system()?.read()?.paired;
                of(devices
                    .iter()
                    .any(|device| device.name == id && device.connected))
            }
            "default-app" => {
                let (kind, _) = value.split_once(": ").ok_or("that is no app for a kind")?;
                let now = kinds_app(&Apps::load(), kind);
                Ok(format!("{kind}: {}", now.unwrap_or_else(|| "none".into())))
            }
            "shortcut" => {
                let all = shortcuts::read(self.hyprland()?)?;
                Ok(bound_written(bound(value)?.keys().map(|name| {
                    let now = all.find(name);
                    // Its default is written as that, so that it follows skyarch's again.
                    let keys = now.filter(|one| one.is_changed() || one.app().is_some());
                    (name.clone(), keys.map(|one| one.keys.clone()))
                })))
            }
            _ => self.reached(setting.key, display),
        }
    }

    /// Gives the setting its value, as [`meant`](Self::meant) has it. What is still to be told of it comes back.
    pub(super) fn reach(
        &self,
        setting: &Setting,
        value: &str,
        display: Option<&str>,
    ) -> Result<Option<String>, Error> {
        let key = setting.key;
        let on = value == "on";
        if let Some((schema, name)) = switched(key) {
            let on = on != (key == "less-motion");
            self.desk
                .set(schema, name, if on { "true" } else { "false" })?;
            return Ok(None);
        }
        if let Some((schema, name)) = worded(key) {
            self.desk.set_text(schema, name, value)?;
            return Ok(None);
        }
        if let Some(name) = spoken(key) {
            let value = match (key, value) {
                ("reading-speed", percent) => (percent.parse::<f64>()? / 100.0).to_string(),
                (_, "auto" | "default") => String::new(),
                (_, value) => value.to_owned(),
            };
            self.hands()?.voice.set(name, &value)?;
            return Ok(None);
        }
        let input = |change: InputChange| -> Result<(), Error> {
            let done = input::change(self.hyprland()?, change);
            if let Some(hands) = &self.hands {
                hands.displays.changed("input");
            }
            done
        };
        match key {
            "text-size" => {
                let factor = value.parse::<f64>()? / 100.0;
                self.desk
                    .set(INTERFACE, "text-scaling-factor", &factor.to_string())?;
            }
            "sky-city" => {
                let city = if value == "auto" { "" } else { value };
                self.desk.set_text(SHELL, "sky-city", city)?;
            }
            "icons" => {
                let (light, dark) = icons_read(value).ok_or("that is no set of icons")?;
                self.desk.set_text(SHELL, "icons-light", &light)?;
                self.desk.set_text(SHELL, "icons-dark", &dark)?;
            }
            "key-repeat-delay" => input(InputChange {
                repeat_delay: Some(value.parse()?),
                ..InputChange::default()
            })?,
            "key-repeat-speed" => input(InputChange {
                repeat_rate: Some(value.parse()?),
                ..InputChange::default()
            })?,
            "pointer-speed" => input(InputChange {
                speed: Some((value.parse::<f64>()? - 50.0) / 50.0),
                ..InputChange::default()
            })?,
            "pointer-acceleration" => input(InputChange {
                acceleration: Some(on),
                ..InputChange::default()
            })?,
            "mouse-scrolling" => input(InputChange {
                natural_scroll: Some(on),
                ..InputChange::default()
            })?,
            "left-handed" => input(InputChange {
                left_handed: Some(on),
                ..InputChange::default()
            })?,
            "touchpad-scrolling" => input(InputChange {
                touchpad_natural_scroll: Some(on),
                ..InputChange::default()
            })?,
            "tap-to-click" => input(InputChange {
                touchpad_tap: Some(on),
                ..InputChange::default()
            })?,
            "touchpad-while-typing" => input(InputChange {
                touchpad_off_while_typing: Some(on),
                ..InputChange::default()
            })?,
            "night-light" | "night-light-warmth" => {
                let hands = self.hands()?;
                let now = hands.night.read();
                let (when, warmth) = match (key, value) {
                    ("night-light-warmth", warmth) => (now.when, warmth.parse()?),
                    (_, "on") => (When::On, now.warmth),
                    (_, "night") => (When::Night, now.warmth),
                    _ => (When::Off, now.warmth),
                };
                hands.night.set(when, warmth)?;
                hands.displays.changed("night");
                let problem = hands.night.read().problem;
                return Ok(Some(problem).filter(|p| when != When::Off && !p.is_empty()));
            }
            "display-resolution"
            | "display-refresh-rate"
            | "display-turned"
            | "display-position" => {
                let name = display.ok_or("no display is named")?;
                let (_, all) = self.display_named(name)?;
                let change = match (key, value) {
                    ("display-resolution", size) => {
                        let (width, height) = size.split_once('x').ok_or("that is no size")?;
                        Shown::Size((width.parse()?, height.parse()?))
                    }
                    ("display-refresh-rate", rate) => Shown::Refresh(rate.parse()?),
                    ("display-turned", degrees) => {
                        Shown::Turn((degrees.parse::<u16>()? / 90) as u8)
                    }
                    (_, "left") => Shown::Side(Side::Left),
                    (_, "above") => Shown::Side(Side::Above),
                    (_, "below") => Shown::Side(Side::Below),
                    _ => Shown::Side(Side::Right),
                };
                let displays = &self.hands()?.displays;
                displays.attempt(all.with(name, change))?;
                // Whether they keep it is asked of every such setting in the same way.
                displays.keep()?;
            }
            "speakers" | "microphone" | "microphone-volume" | "microphone-mute" => {
                let server = sound::Server::session();
                let sound = server.read()?;
                let devices = if key == "speakers" {
                    sound.outputs
                } else {
                    sound.microphones
                };
                let is = |device: &&sound::Device| match key {
                    "speakers" | "microphone" => device.name == value,
                    _ => device.default,
                };
                let device = devices.iter().find(is).ok_or("it isn't there any more")?;
                match key {
                    "microphone-volume" => server.set_volume(device, value.parse()?)?,
                    "microphone-mute" => server.set_muted(device, on)?,
                    _ => server.choose(device)?,
                }
            }
            "screen-off" | "lock-after" | "suspend-after" => {
                let (battery, plugged) = times(value, (0, 0))?;
                let of = |minutes: u32| match key {
                    "screen-off" => AfterChoice {
                        screen: Some(minutes),
                        ..AfterChoice::default()
                    },
                    "lock-after" => AfterChoice {
                        lock: Some(minutes),
                        ..AfterChoice::default()
                    },
                    _ => AfterChoice {
                        suspend: Some(minutes),
                        ..AfterChoice::default()
                    },
                };
                self.service()?.choose(Choice {
                    battery: of(battery),
                    plugged: of(plugged),
                    lid: None,
                })?;
            }
            "lid" => self.service()?.choose(Choice {
                lid: Some(match value {
                    "lock" => Lid::Lock,
                    "nothing" => Lid::Nothing,
                    _ => Lid::Suspend,
                }),
                ..Choice::default()
            })?,
            "keep-awake" => match value {
                "off" => self.service()?.rest()?,
                "on" => self.service()?.keep_awake(0)?,
                minutes => self.service()?.keep_awake(minutes.parse()?)?,
            },
            "agent" => {
                agents::choose(&self.model_paths()?, value)?;
                self.models_changed();
                let used = self.used(value)?;
                return Ok(Some(format!(
                    "it counts for new chats; it answers with {}",
                    self.words(&used)
                )));
            }
            "model" => {
                let used = Used::read(value).ok_or("that is no model")?;
                let paths = self.model_paths()?;
                let (model, effort) = (used.model.as_deref(), used.effort.as_deref());
                match agents::Agent::find(&used.agent) {
                    // The test's agents aren't installed where it runs.
                    #[cfg(test)]
                    Some(agent) if self.root.is_some() => {
                        agents::keep_defaults(&paths, agent, model, effort)?
                    }
                    _ => agents::set_defaults(&paths, &used.agent, model, effort)?,
                };
                self.models_changed();
                let mut note = format!(
                    "{}, from the next request on; a chat with a choice of its own in its header keeps that",
                    self.words(&used)
                );
                let answers = agents::chosen(&paths)?;
                if answers.id != used.agent {
                    note += &format!(
                        ". New chats are answered by {}: only if the person wants this one to answer them, set agent to {}",
                        answers.name, used.agent
                    );
                }
                return Ok(Some(note));
            }
            "developer" => {
                let developer = value.rsplit_once(' ').map(|(agent, whose)| Developer {
                    agent: agent.to_owned(),
                    own: whose == "own",
                });
                terminal::choose_developer(&self.model_paths()?, developer)?;
                self.models_changed();
            }
            "agent-in-terminal" => {
                let (id, on) = on_or_off(value)?;
                terminal::share(&self.model_paths()?, &id, on)?;
                self.models_changed();
            }
            "skill" => {
                let (id, on) = on_or_off(value)?;
                crate::skills::again(&id, on)?;
            }
            "feature" => {
                let (name, on) = on_or_off(value)?;
                return build(&name, on);
            }
            "default-app" => {
                let (kind, id) = value.split_once(": ").ok_or("that is no app for a kind")?;
                give(kind, id)?;
            }
            "shortcut" => {
                shortcuts::change(self.hyprland()?, &bound(value)?)?;
                if let Some(hands) = &self.hands {
                    hands.displays.changed("shortcuts");
                }
            }
            "time-zone" => {
                let zone = value.to_owned();
                return soon(PASSWORD, move || {
                    let manager = region::Manager::system().map_err(|e| e.to_string())?;
                    manager.set_zone(&zone).map_err(|e| e.to_string())
                });
            }
            "automatic-time" => {
                return soon(PASSWORD, move || {
                    let manager = region::Manager::system().map_err(|e| e.to_string())?;
                    manager.set_automatic(on).map_err(|e| e.to_string())
                });
            }
            "language" | "formats" => {
                let chosen = value.to_owned();
                let formats = key == "formats";
                let there = regions::Generated::read().has(value);
                let waits = soon(PASSWORD, move || {
                    let work = || {
                        let manager = region::Manager::system()?;
                        let now = manager.read()?;
                        let (language, formats) = match formats {
                            true => (now.language.clone(), chosen),
                            false => (chosen, now.formats.clone()),
                        };
                        manager.set_language(&now, &language, &formats)
                    };
                    work().map_err(|e| e.to_string())
                })
                .map_err(|e| match there {
                    true => e,
                    false => format!(
                        "{e}. That language isn't made on this computer yet: take the # from its line in \
                         /etc/locale.gen and run locale-gen, both as root"
                    )
                    .into(),
                })?;
                return Ok(waits.or_else(|| Some("it is used after the next login".into())));
            }
            "daily-updates" => self.updates()?.set_daily(on)?,
            "wifi-network" => {
                let name = value.to_owned();
                return soon("it is still joining", move || join(&name));
            }
            "wifi-by-itself" => {
                let (name, on) = on_or_off(value)?;
                let known = known()?.into_iter().find(|known| known.name == name);
                let known = known.ok_or("that network isn't known any more")?;
                network::Manager::system()?.set_by_itself(&known, on)?;
            }
            "wired" => {
                let manager = network::Manager::system()?;
                let ports = manager.read()?.wired;
                let port = ports
                    .into_iter()
                    .next()
                    .ok_or("there is no network cable")?;
                return soon("it is still connecting", move || {
                    manager.set_wired(&port, on).map_err(|e| e.to_string())
                });
            }
            "bluetooth-device" => {
                let (name, on) = on_or_off(value)?;
                let manager = bluetooth::Manager::system()?;
                let device = manager
                    .read()?
                    .paired
                    .into_iter()
                    .find(|device| device.name == name);
                let device = device.ok_or("that device isn't paired any more")?;
                return soon("it is still connecting", move || {
                    match on {
                        true => manager.connect(&device),
                        false => manager.disconnect(&device),
                    }
                    .map_err(|e| e.to_string())
                });
            }
            other => return Err(format!("{other} can't be changed yet").into()),
        }
        Ok(None)
    }

    /// Does what isn't a value. What came of it, in words.
    pub(super) fn does(&self, key: &str, value: &str) -> Result<String, Error> {
        Ok(match (key, value) {
            ("lock", _) => {
                self.service()?.lock()?;
                "the screen is locked".into()
            }
            ("keyboard-reset", _) => {
                self.hands()?.displays.forget("input")?;
                "what was chosen for the keyboard, the mouse and the touchpad is forgotten".into()
            }
            ("agents-refresh", _) => {
                crate::bus::agents_asked(&self.hands()?.bus);
                "the agents are being asked; the page Agents shows it in a few seconds".into()
            }
            ("local-models", _) => {
                let models = local::list(&self.model_paths()?.models)?;
                // One that isn't in memory has nothing to let go of.
                let freed = models
                    .iter()
                    .filter(|m| skyarch_models::rest_local(&m.id).is_ok());
                match freed.count() {
                    0 => "no local model was in memory".into(),
                    _ => "the local models let go of their memory".into(),
                }
            }
            ("updates", "install") => {
                let updates = self.updates()?;
                updates.update()?;
                "it has begun. The person types their password in the window the system shows, if it asks for one. \
                 Look the setting up to see how far it is"
                    .into()
            }
            ("updates", "stop") => {
                self.updates()?.stop();
                "it is given up, as far as it can be".into()
            }
            ("updates", _) => {
                let updates = self.updates()?;
                if updates.state().busy.is_none() {
                    updates.check()?;
                }
                let until = Instant::now() + LOOKING;
                // A stop ends the wait, not the look.
                while updates.state().busy.is_some()
                    && stops::pause_before(until, Duration::from_millis(200))
                {}
                updates_told(&updates.state())
            }
            _ => return Err(format!("{key} can't be done yet").into()),
        })
    }

    fn service(&self) -> Result<Service, Error> {
        Ok(Service::new(self.session()?.clone()))
    }

    /// `Claude Code: Opus 5.6 with low effort`.
    fn words(&self, used: &Used) -> String {
        let all = self
            .agents()
            .map(|agents| models::all(&agents))
            .unwrap_or_default();
        let model = all
            .iter()
            .find(|m| m.agent == used.agent && Some(&m.id) == used.model.as_ref());
        let model = match model {
            Some(model) => model.told(),
            None => {
                let agent =
                    agents::Agent::find(&used.agent).map_or(used.agent.as_str(), |a| a.name);
                format!(
                    "{agent}: {}",
                    used.model.as_deref().unwrap_or("its own default model")
                )
            }
        };
        match &used.effort {
            Some(effort) => format!("{model} with {effort} effort"),
            None => model,
        }
    }

    fn icons_meant(&self, said: &str) -> Result<String, Error> {
        if icons_read(said).is_some() {
            return Ok(said.to_owned());
        }
        let theme = ["light", "dark"].into_iter().find_map(|theme| {
            let rest = said.trim();
            let head = rest.get(..theme.len())?;
            let rest = rest.get(theme.len()..)?;
            (head.eq_ignore_ascii_case(theme) && rest.starts_with(' '))
                .then(|| (theme, rest.trim()))
        });
        let name = theme.map_or(said, |(_, name)| name);
        // "the cartoon icons" are the set Cartoon.
        let name = words(name);
        let name = name
            .iter()
            .filter(|w| !["icons", "icon", "set", "the", "draft"].contains(&w.as_str()));
        let name = name.cloned().collect::<Vec<_>>().join(" ");
        let choices = self.choices("icons")?;
        // A set before the draft it was made from.
        let (drafts, sets): (Vec<One>, Vec<One>) = choices
            .iter()
            .cloned()
            .partition(|one| one.id.starts_with("draft:"));
        let id = match pick::one("set of icons", &name, &sets) {
            Ok(one) => one.id.clone(),
            Err(_) if pick::one("draft", &name, &drafts).is_ok() => {
                let id = pick::one("draft", &name, &drafts)?.id.clone();
                let drafts = skyarch_draw::Drafts::here().ok_or("there is no home folder")?;
                let draft = drafts
                    .find(id.trim_start_matches("draft:"))
                    .ok_or("the draft is gone")?;
                let sets = Sets::here().ok_or("there is no home folder")?;
                let set = draft.take(&sets)?;
                drafts.remove(&draft.id)?;
                set.id
            }
            Err(_) => pick::one("set of icons", &name, &choices)?.id.clone(),
        };
        Ok(match theme {
            None => icons_written(&id, &id),
            Some(("light", _)) => icons_written(&id, &self.desk.text(SHELL, "icons-dark")?),
            Some(_) => icons_written(&self.desk.text(SHELL, "icons-light")?, &id),
        })
    }
}

fn icons_written(light: &str, dark: &str) -> String {
    format!("light {light}, dark {dark}")
}

fn icons_read(value: &str) -> Option<(String, String)> {
    let (light, dark) = value.strip_prefix("light ")?.split_once(", dark ")?;
    Some((light.to_owned(), dark.to_owned()))
}

/// A refresh rate as people say it: `60`, `59.94`.
fn rate(rate: f64) -> String {
    let text = format!("{rate:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn several(names: Vec<String>) -> String {
    match names.is_empty() {
        true => "none on".into(),
        false => format!("on: {}", names.join(", ")),
    }
}

fn minutes(key: &str, after: After) -> u32 {
    match key {
        "screen-off" => after.screen,
        "lock-after" => after.lock,
        _ => after.suspend,
    }
}

/// `5`, `5 minutes`, `1 hour`, `never`.
fn amount(said: &str) -> Result<u32, Error> {
    let said = said.trim().to_lowercase();
    if ["never", "off", "0"].contains(&said.as_str()) {
        return Ok(0);
    }
    let digits = said
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(said.len());
    let (number, unit) = said.split_at(digits);
    let number: u32 = number
        .parse()
        .map_err(|_| format!("say how many minutes, not {said:?}"))?;
    let minutes = match unit.trim() {
        "" | "m" | "min" | "mins" | "minute" | "minutes" => Some(number),
        "h" | "hour" | "hours" => number.checked_mul(60),
        _ => return Err(format!("say how many minutes, not {said:?}").into()),
    };
    // The longest there is on the page is some hours.
    let minutes = minutes.filter(|minutes| (1..=24 * 60).contains(minutes));
    minutes.ok_or_else(|| "at most a day".into())
}

/// The minutes on battery and plugged in: `10` for both, `battery 5`, or `battery 5, plugged never`.
fn times(said: &str, (mut battery, mut plugged): (u32, u32)) -> Result<(u32, u32), Error> {
    for part in said.split(',') {
        let part = part.trim().to_lowercase();
        let of = |side: &str| part.strip_prefix(side).map(str::to_owned);
        if let Some(said) = of("battery ").or_else(|| of("on battery ")) {
            battery = amount(&said)?;
        } else if let Some(said) = of("plugged in ").or_else(|| of("plugged ")) {
            plugged = amount(&said)?;
        } else {
            (battery, plugged) = (amount(&part)?, amount(&part)?);
        }
    }
    Ok((battery, plugged))
}

fn times_written(idle: &Idle, battery: u32, plugged: u32) -> String {
    let words = |minutes: u32| match minutes {
        0 => "never".to_owned(),
        minutes => minutes.to_string(),
    };
    match idle.has_battery {
        true => format!("battery {}, plugged {}", words(battery), words(plugged)),
        false => words(plugged),
    }
}

/// What there is to update and how far it is, in a sentence or two.
fn updates_told(state: &State) -> String {
    if let Some(busy) = &state.busy {
        let how_far = busy.percent.map(|p| format!(", {p} %")).unwrap_or_default();
        return match busy.installs {
            true => format!("installing: {}{how_far}", busy.words),
            false => format!("looking for updates: {}{how_far}", busy.words),
        };
    }
    let mut told = Vec::new();
    match &state.ended {
        Some(ended) if !ended.ok => {
            told.push(format!("the last update didn't work: {}", ended.why))
        }
        Some(ended) if !ended.why.is_empty() => told.push(ended.why.clone()),
        Some(_) => told.push("the update is installed".into()),
        None => {}
    }
    let found = &state.found;
    if found.is_empty() {
        told.push(match (state.checked, state.problem.is_empty()) {
            (None, true) => "not looked for yet: set updates to check".into(),
            (_, true) => "everything is up to date".into(),
            _ => format!("the last look came to nothing: {}", state.problem),
        });
    } else {
        let download: u64 = [&found.skyarch, &found.system, &found.apps]
            .iter()
            .map(|p| p.download)
            .sum();
        let parts = [
            (found.skyarch.items.len(), "of skyarch"),
            (found.system.items.len(), "of the system"),
            (found.apps.items.len(), "of apps"),
        ];
        let parts = parts.iter().filter(|(count, _)| *count > 0);
        let parts: Vec<String> = parts.map(|(count, of)| format!("{count} {of}")).collect();
        told.push(format!(
            "there are updates: {}, {} MB to download",
            parts.join(", "),
            download.div_ceil(1_000_000)
        ));
        if let Some(hold) = &state.hold {
            told.push(format!("it is better to wait: {}", hold.why));
        }
    }
    if state.changing {
        told.push("a program is installing or removing packages right now".into());
    }
    match state.anew {
        Anew::Nothing => {}
        Anew::Session => told.push(format!(
            "the person has to log out and in for what is installed: {}",
            state.anew_why
        )),
        Anew::Computer => told.push(format!(
            "a restart is needed for what is installed: {}",
            state.anew_why
        )),
    }
    told.join("; ")
}

fn known() -> Result<Vec<network::Known>, Error> {
    let wifi = network::Manager::system()?.read()?.wifi;
    let wifi = wifi.ok_or("this computer has no Wi-Fi")?;
    let near = wifi
        .networks
        .into_iter()
        .filter_map(|network| network.known);
    Ok(near.chain(wifi.away).collect())
}

fn known_networks() -> Result<Vec<One>, Error> {
    Ok(known()?
        .into_iter()
        .map(|known| One::new(known.name.clone(), known.name))
        .collect())
}

/// Joins the known network `name`, or leaves the one in use for "none".
fn join(name: &str) -> Result<(), String> {
    let said = |e: skyarch_system::Error| e.to_string();
    let manager = network::Manager::system().map_err(said)?;
    let wifi = manager.read().map_err(said)?.wifi;
    let wifi = wifi.ok_or("this computer has no Wi-Fi")?;
    if name == "none" {
        return manager.leave(&wifi).map_err(said);
    }
    let (_going, stop) = network::stopper();
    let near = wifi
        .networks
        .iter()
        .find(|n| n.name == name && n.known.is_some());
    if let Some(network) = near {
        return manager
            .join(&wifi, network, None, &stop)
            .map_err(|e| e.to_string());
    }
    let away = wifi.away.iter().find(|known| known.name == name);
    let away = away.ok_or("that network isn't known any more")?;
    manager
        .join_known(&wifi, away, None, &stop)
        .map_err(|e| e.to_string())
}

/// Has a version built with the feature on or off, as the page Features does.
fn build(name: &str, on: bool) -> Result<Option<String>, Error> {
    let argument = format!("--{}={name}", if on { "on" } else { "off" });
    let waits = soon(
        "a version with that is being built, which takes some minutes; it is used after the next login, and the page \
         Features shows how it goes",
        move || {
            let done = Command::new("/usr/bin/skyarch")
                .args(["own", "features", "--apply", &argument])
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("it couldn't be started: {e}"))?;
            if done.status.success() {
                return Ok(());
            }
            let said = String::from_utf8_lossy(&done.stderr);
            let last = said.lines().last().unwrap_or("it didn't work");
            Err(last.trim_start_matches("skyarch: ").to_owned())
        },
    )?;
    Ok(waits.or_else(|| Some("it is used after the next login".into())))
}

/// The app that is `kind`'s now, by its ID; `kind` may be a file's ending.
fn kinds_app(apps: &Apps, kind: &str) -> Option<String> {
    if kind == "Terminal" {
        return apps.terminal().map(|app| app.id.clone());
    }
    let mime = match KINDS.iter().find(|one| one.name == kind) {
        Some(kind) => kind.types[0].to_owned(),
        None => type_of(kind)?,
    };
    apps.default_for(&mime).map(|app| app.id.clone())
}

/// The type that files with this ending have.
fn type_of(ending: &str) -> Option<String> {
    let ending = skyarch_apps::types::ending(ending)?;
    let types = skyarch_apps::types::Types::load();
    types.of(&ending).first().map(|mime| (*mime).to_owned())
}

/// `web browser Firefox`, `.py Zed`: the kind or the ending, and the app.
fn default_app_meant(said: &str) -> Result<String, Error> {
    let apps = Apps::load();
    let written = said.split_once(": ").map(|(_, id)| id);
    if written.is_some_and(|id| apps.by_id(id).is_some()) {
        return Ok(said.to_owned());
    }
    let text = said.trim().replace(':', " ");
    let lower = text.to_lowercase();
    let ways = |kind: &'static str| {
        let lower = kind.to_lowercase();
        let short = lower.split(' ').next_back().unwrap_or_default().to_owned();
        [lower, short]
    };
    let kinds = KINDS.iter().map(|kind| kind.name).chain(["Terminal"]);
    let kind = kinds
        .flat_map(|kind| ways(kind).map(|way| (kind, way)))
        // The whole name before a part of it: "video player" before "player".
        .filter(|(_, way)| lower.starts_with(&format!("{way} ")))
        .max_by_key(|(_, way)| way.len());
    let (kind, name) = match kind {
        Some((kind, way)) => (kind.to_owned(), text[way.len()..].trim().to_owned()),
        None => {
            let (ending, name) = text
                .split_once(' ')
                .ok_or("say the kind, and then the app")?;
            if !ending.starts_with('.') {
                let kinds: Vec<&str> = KINDS.iter().map(|kind| kind.name).collect();
                return Err(format!(
                    "say the kind first, and then the app. The kinds are: {}, Terminal, or an ending like .py",
                    kinds.join(", ")
                )
                .into());
            }
            (ending.to_owned(), name.trim().to_owned())
        }
    };
    let app = apps
        .named(&name)
        .or_else(|| apps.find(&name))
        .ok_or_else(|| format!("no app {name:?} is installed"))?;
    Ok(format!("{kind}: {}", app.id))
}

/// Makes the app `id` the one for `kind`, as the page Default apps does.
fn give(kind: &str, id: &str) -> Result<(), Error> {
    if kind == "Terminal" {
        return Ok(skyarch_apps::types::choose_terminal(id)?);
    }
    let apps = Apps::load();
    let app = apps.by_id(id).ok_or("this app isn't installed")?;
    let opens = |mime: &str| {
        app.mime_types
            .iter()
            .any(|one| one.eq_ignore_ascii_case(mime))
    };
    let types: Vec<String> = match KINDS.iter().find(|one| one.name == kind) {
        Some(kind) => {
            let main = kind.types[0];
            let owner = |mime: &str| apps.default_for(mime).map(|app| app.id.clone());
            let before = owner(main);
            let chosen = skyarch_apps::types::chosen();
            // Nothing it can't open, and nothing that was given to another app by itself.
            let given =
                |mime: &str| chosen.iter().any(|(one, _)| one == mime) && owner(mime) != before;
            let mut types: Vec<String> = kind
                .types
                .iter()
                .filter(|mime| **mime == main || opens(mime) && !given(mime))
                .map(|mime| (*mime).to_owned())
                .collect();
            if main == BROWSER && owner(PDF) == before && opens(PDF) {
                types.push(PDF.into());
            }
            if !opens(main) {
                return Err(format!(
                    "{} doesn't say that it can be the {}",
                    app.name,
                    kind.name.to_lowercase()
                )
                .into());
            }
            types
        }
        None => vec![type_of(kind).ok_or_else(|| format!("no type of file ends in {kind}"))?],
    };
    #[cfg(not(test))]
    for mime in &types {
        ran("gio", &["mime", mime, id])?;
    }
    #[cfg(test)]
    drop(types);
    Ok(())
}

/// Keys as people say them: "Cmd + shift s", "Super+Shift+S".
fn keys(said: &str) -> Result<Keys, Error> {
    let mut parts: Vec<String> = Vec::new();
    for part in said.split(|c: char| c == '+' || c.is_whitespace()) {
        let part = part.trim();
        let name = match part.to_lowercase().as_str() {
            "" | "and" => continue,
            "super" | "command" | "cmd" | "win" | "windows" | "meta" => "SUPER".to_owned(),
            "ctrl" | "control" => "CTRL".to_owned(),
            "alt" | "option" | "opt" => "ALT".to_owned(),
            "shift" => "SHIFT".to_owned(),
            "enter" => "Return".to_owned(),
            "esc" => "Escape".to_owned(),
            _ => part.to_owned(),
        };
        parts.push(name);
    }
    let text = parts.join(" + ");
    Keys::parse(&text)
        .ok_or_else(|| format!("{said:?} aren't keys. Write them like Super+Shift+S").into())
}

/// Where the keys begin in "take a screenshot Super+Shift+S": the last words that are keys, and nothing before them.
fn keys_apart(said: &str) -> Option<(&str, Keys)> {
    let is_modifier = |word: &str| {
        let first = word.split('+').next().unwrap_or_default().to_lowercase();
        [
            "super", "command", "cmd", "ctrl", "control", "alt", "option", "shift", "win",
        ]
        .contains(&first.as_str())
    };
    let mut at = 0;
    let begins = said.split_inclusive(' ').find_map(|word| {
        let here = at;
        at += word.len();
        is_modifier(word.trim()).then_some(here)
    });
    // One key alone, such as F9 or Print.
    let begins = begins.or_else(|| said.trim_end().rfind(' ').map(|at| at + 1))?;
    Some((said[..begins].trim(), keys(&said[begins..]).ok()?))
}

/// `name: keys; other: keys`: what is changed, each by its name in the configuration. `default` for skyarch's own.
fn bound(value: &str) -> Result<Bound, Error> {
    value
        .split("; ")
        .map(|part| {
            let (name, keys) = part.rsplit_once(": ").ok_or("that is no shortcut")?;
            Ok((
                name.to_owned(),
                (keys != "default").then(|| keys.to_owned()),
            ))
        })
        .collect()
}

fn bound_written(changes: impl Iterator<Item = (String, Option<String>)>) -> String {
    let parts =
        changes.map(|(name, keys)| format!("{name}: {}", keys.as_deref().unwrap_or("default")));
    parts.collect::<Vec<_>>().join("; ")
}

/// What "take a screenshot Super+Shift+S" changes. Keys that something else has are given up by it only with "instead".
fn shortcut_meant(said: &str, all: &Shortcuts, apps: &Apps) -> Result<String, Error> {
    let is_written = |changes: &Bound| {
        let known = |name: &String| all.find(name).is_some() || name.starts_with("open ");
        changes.keys().all(known)
    };
    if let Ok(changes) = bound(said)
        && is_written(&changes)
    {
        return Ok(said.to_owned());
    }
    let said = said.trim();
    if ["all default", "all: default", "reset all"].contains(&said.to_lowercase().as_str()) {
        let changes = all.reset_all();
        if changes.is_empty() {
            return Err("every shortcut has skyarch's own keys already".into());
        }
        return Ok(bound_written(changes.into_iter()));
    }
    let (said, instead) = match said.strip_suffix(" instead") {
        Some(rest) => (rest.trim(), true),
        None => (said, false),
    };
    for (word, keys) in [("default", None), ("none", Some("none".to_owned()))] {
        let Some(name) = said.strip_suffix(word) else {
            continue;
        };
        let one = found(name.trim().trim_end_matches(':'), all, apps)?;
        // An app's is gone without keys.
        let own = one.app().is_some();
        let changes = match (own, keys) {
            (false, None) => all.reset(&one.name),
            (true, _) => Bound::from([(one.name, None)]),
            (false, keys) => Bound::from([(one.name, keys)]),
        };
        all.with(&changes)?;
        return Ok(bound_written(changes.into_iter()));
    }
    let (name, keys) = keys_apart(said)
        .ok_or("say what the shortcut does, and then its keys, like Super+Shift+S")?;
    let one = found(name.trim_end_matches(':'), all, apps)?;
    let at = (!one.keys().is_empty()).then_some(0);
    match all.offer(&one.name, at, &keys) {
        Offer::Same => Err(format!("{} has those keys already", one.description).into()),
        Offer::Free(changes) => Ok(bound_written(changes.into_iter())),
        Offer::Swap { changes, .. } if instead => Ok(bound_written(changes.into_iter())),
        Offer::Swap { by, gets, .. } => Err(format!(
            "{} is used already: {by}. Ask the person whether to take the keys from it{}; if so, set the same value \
             with instead after it",
            keys.words(),
            match gets {
                Some(gets) => format!(", which then gets {}", gets.words()),
                None => ", which then has none".into(),
            }
        )
        .into()),
        Offer::Taken(why) | Offer::Refused(why) => Err(why.into()),
    }
}

/// The shortcut that `name` means, or a new one for the app of that name.
fn found(name: &str, all: &Shortcuts, apps: &Apps) -> Result<Shortcut, Error> {
    let choices: Vec<One> = (all.shortcuts.iter())
        .map(|one| One::new(one.name.clone(), one.description.clone()))
        .collect();
    let clear = pick::one("shortcut", name, &choices);
    if let Ok(one) = &clear
        && let Some(one) = all.find(&one.id)
    {
        return Ok(one.clone());
    }
    let app = name
        .strip_prefix("open ")
        .or(name.strip_prefix("Open "))
        .unwrap_or(name);
    if let Some(app) = apps.named(app)
        && let Some(id) = opening(&app.id)
    {
        return Ok(all.find(&id).cloned().unwrap_or(Shortcut {
            name: id,
            description: format!("Open {}", app.name),
            default: "none".into(),
            keys: "none".into(),
            ..Shortcut::default()
        }));
    }
    Err(clear
        .map(|_| "that shortcut isn't there any more".into())
        .unwrap_or_else(|e| e))
}

/// For the answer to a lookup: what is chosen from, those that `said` is about first.
pub fn chosen_from(said: &[String], choices: &[One], most: usize) -> Option<String> {
    if choices.is_empty() {
        return None;
    }
    let shares = |one: &One| {
        let its = words(&one.name);
        said.iter()
            .filter(|word| word.len() > 2 && its.iter().any(|w| pick::near(w, word)))
            .count()
    };
    let mut sorted: Vec<&One> = choices.iter().collect();
    sorted.sort_by_key(|one| std::cmp::Reverse(shares(one)));
    let names: Vec<&str> = sorted
        .iter()
        .take(most)
        .map(|one| one.name.as_str())
        .collect();
    let more = match choices.len().saturating_sub(most) {
        0 => String::new(),
        more => format!("; and {more} more, found by words"),
    };
    Some(format!("{}{more}", names.join("; ")))
}
