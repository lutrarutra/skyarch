//! What was chosen about the displays, the keyboard, the pointers and the night light, in
//! `$XDG_CONFIG_HOME/skyarch/settings.json`; [`kept`] says how it's treated.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use skyarch_hypr::Monitor;
use skyarch_system::desktop::{InputChange, Layout, Mode, When};
use skyarch_system::kept::{self, Has, understood};

use crate::desktop::Error;
use crate::input;

/// What is kept for one display: what was chosen.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Display {
    /// The connector it was last on; without one, its name in the file is that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connector: Option<String>,
    /// Who made it and its model, as it says them: another display on that connector has settings
    /// of its own, and this one keeps them on another connector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub make: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Its serial number, which tells two alike apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
    /// Its scale, if one was set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
    /// The display it mirrors, by connector name; empty where it was chosen that it mirrors none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<Mode>,
    /// Where its top left corner is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<(i32, i32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
    /// Whether the file has more about it than is understood.
    #[serde(skip)]
    more: bool,
}

/// How sure it is that something kept is about a monitor, the surest first.
const SURE: [fn(&Monitor, &str, &Display) -> bool; 5] = [
    |monitor, on, kept| monitor.name == on && kept.is_like(monitor) && kept.serial_is(monitor),
    |monitor, _, kept| {
        !monitor.serial.is_empty() && kept.is_like(monitor) && kept.serial_is(monitor)
    },
    |monitor, on, kept| monitor.name == on && kept.is_like(monitor) && kept.may_be(monitor),
    |monitor, _, kept| kept.is_like(monitor) && kept.may_be(monitor),
    // What an earlier skyarch kept for the connector.
    |monitor, on, kept| monitor.name == on && !kept.is_named(),
];

impl Display {
    /// Keeps what `asked` changed; the rest stays with Hyprland's config.
    fn keep(&mut self, before: &Layout, asked: &Layout) {
        fn put<T: PartialEq>(kept: &mut Option<T>, before: &T, asked: T) {
            if *before != asked {
                *kept = Some(asked);
            }
        }
        put(&mut self.on, &before.on, asked.on);
        put(&mut self.scale, &before.scale, asked.scale);
        put(&mut self.turn, &before.turn, asked.turn);
        if !asked.mode.is(&before.mode) {
            self.mode = Some(asked.mode);
        }
        if asked.mirror != before.mirror {
            self.mirror = Some(asked.mirror.clone().unwrap_or_default());
        }
        let place = |layout: &Layout| layout.placed().then_some((layout.x, layout.y));
        if place(asked).is_some() && place(asked) != place(before) {
            self.place = place(asked);
        }
    }

    /// Whether it's about a display of `monitor`'s make and model.
    fn is_like(&self, monitor: &Monitor) -> bool {
        let said = |kept: &Option<String>, said: &str| kept.as_deref().unwrap_or("") == said;
        self.is_named() && said(&self.make, &monitor.make) && said(&self.model, &monitor.model)
    }

    fn serial_is(&self, monitor: &Monitor) -> bool {
        self.serial.as_deref().unwrap_or("") == monitor.serial
    }

    /// Whether the serial numbers say nothing against it: one of them isn't known.
    fn may_be(&self, monitor: &Monitor) -> bool {
        self.serial.is_none() || monitor.serial.is_empty()
    }

    fn is_named(&self) -> bool {
        self.make.is_some() || self.model.is_some()
    }

    /// Which display it is, and nothing chosen about it.
    fn unchosen(&self) -> Display {
        Display {
            connector: self.connector.clone(),
            make: self.make.clone(),
            model: self.model.clone(),
            serial: self.serial.clone(),
            more: self.more,
            ..Display::default()
        }
    }

    /// Whether anything was chosen, of what is understood.
    fn is_chosen(&self) -> bool {
        *self != self.unchosen()
    }
}

/// The settings file: the displays' settings, each under some name, and the rest.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    /// To be found with [`display`](Saved::display).
    #[serde(default)]
    displays: BTreeMap<String, Display>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyboard_layout: Option<String>,
    /// The layout's variant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyboard_variant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyboard_options: Option<String>,
    /// The keys' repeating and the pointers; the layout is above.
    #[serde(default, skip_serializing_if = "input::nothing")]
    pub input: InputChange,
    /// The key to talk to the agent with, if it isn't Super + T.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub talk_key: Option<String>,
    /// The key to dictate with, if it isn't Super + D.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dictation_key: Option<String>,
    /// When the light is warm, and how warm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub night: Option<(When, u32)>,
    /// Whether updates are looked for once a day, if not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_updates: Option<bool>,
}

/// One change of the file at a time: the agent and the settings window may both make one. What is
/// wrong with it, as a sentence for the person, or empty.
static FILE: Mutex<Trouble> = Mutex::new(Trouble {
    said: String::new(),
    aside: None,
});

#[derive(Debug)]
struct Trouble {
    said: String,
    /// Where the file is that was moved aside.
    aside: Option<PathBuf>,
}

impl Trouble {
    fn say(&mut self, said: String) {
        if self.said != said {
            eprintln!("skyarchd: {said}");
            self.said = said;
        }
    }

    /// The file can be read. One moved aside is still to be looked at, while it's there.
    fn is_read(&mut self) {
        if self.aside.as_ref().is_none_or(|aside| !aside.exists()) {
            (self.said, self.aside) = (String::new(), None);
        }
    }
}

fn trouble() -> MutexGuard<'static, Trouble> {
    FILE.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Saved {
    /// Where it is kept: `$XDG_CONFIG_HOME/skyarch/settings.json`.
    pub fn path() -> Option<PathBuf> {
        if cfg!(test) {
            // Never the file of whoever runs the tests.
            let folder = format!("skyarch-saved-{}", std::process::id());
            return Some(std::env::temp_dir().join(folder).join("settings.json"));
        }
        kept::file("settings.json")
    }

    /// What is kept; nothing when there is no file or it can't be read, which
    /// [`problem`](Self::problem) says then.
    pub fn load() -> Saved {
        let Some(path) = Saved::path() else {
            return Saved::default();
        };
        let mut trouble = trouble();
        let problem = match kept::read(&path) {
            Ok(Has::Fields(fields)) => {
                trouble.is_read();
                return Saved::of(&fields);
            }
            Ok(Has::Nonsense(why)) => why,
            Err(e) => e.to_string(),
        };
        trouble.say(format!("{} can't be read: {problem}.", path.display()));
        Saved::default()
    }

    /// What was wrong with the file when it was last read, as a sentence, or where one that couldn't
    /// be read is; else empty.
    pub fn problem() -> String {
        trouble().said.clone()
    }

    /// Changes what is kept with `change`, and writes the file.
    pub fn change(change: impl FnOnce(&mut Saved)) -> Result<(), Error> {
        let path = Saved::path().ok_or("no home directory")?;
        let mut trouble = trouble();
        if let Some(aside) = kept::change(&path, Saved::of, change)? {
            let said = format!(
                "What was chosen before can't be read. It is in {} now.",
                aside.display()
            );
            trouble.say(said);
            trouble.aside = Some(aside);
        }
        Ok(())
    }

    /// Everything in `fields` that is understood.
    fn of(fields: &Map<String, Value>) -> Saved {
        let mut rest = fields.clone();
        let displays = rest.remove("displays");
        let input = rest.remove("input");
        let mut saved: Saved = understood(&Value::Object(rest));
        saved.input = input.as_ref().map(understood).unwrap_or_default();
        if let Some(Value::Object(displays)) = displays {
            saved.displays = displays
                .iter()
                .filter(|(_, display)| display.is_object())
                .map(|(name, fields)| {
                    let mut display: Display = understood(fields);
                    display.more = has_more(fields, &display);
                    (name.clone(), display)
                })
                .collect();
        }
        saved
    }

    /// Keeps the keyboard layout, without a variant: the one before belonged to another layout.
    pub fn update_keyboard(layout: Option<String>) -> Result<(), Error> {
        Saved::change(|saved| {
            saved.keyboard_layout = layout;
            saved.keyboard_variant = None;
        })
    }

    /// Whether anything is kept about a display.
    pub fn has_displays(&self) -> bool {
        self.displays.values().any(Display::is_chosen)
    }

    /// Whether anything is kept about the keyboard and the pointers.
    pub fn has_input(&self) -> bool {
        self.keyboard_layout.is_some() || !input::nothing(&self.input)
    }

    /// Leaves the displays to Hyprland's config. What isn't understood stays, with the display it's
    /// about.
    pub fn forget_displays(&mut self) {
        self.displays.retain(|_, display| {
            *display = display.unchosen();
            display.more
        });
    }

    /// Leaves the keyboard and the pointers to Hyprland's config.
    pub fn forget_input(&mut self) {
        self.keyboard_layout = None;
        self.keyboard_variant = None;
        self.keyboard_options = None;
        self.input = InputChange::default();
    }

    /// What is kept for displays that are none of `monitors`, with the connector each was last on.
    pub fn gone(&self, monitors: &[Monitor]) -> Vec<(&str, &Display)> {
        let there = self.matches(monitors);
        self.displays
            .iter()
            .filter(|(name, _)| !there.values().any(|taken| taken == name))
            .map(|(name, kept)| (kept.connector.as_ref().unwrap_or(name).as_str(), kept))
            .filter(|(connector, _)| !monitors.iter().any(|m| m.name == *connector))
            .collect()
    }

    /// What is kept for the display on `connector`, one of `monitors` or gone from them.
    pub fn display(&self, connector: &str, monitors: &[Monitor]) -> Option<&Display> {
        self.displays.get(self.name(connector, monitors)?)
    }

    /// Under which name that is.
    fn name(&self, connector: &str, monitors: &[Monitor]) -> Option<&String> {
        if monitors.iter().any(|m| m.name == connector) {
            return self.matches(monitors).remove(connector);
        }
        let mut on = self
            .displays
            .iter()
            .filter(|(name, kept)| kept.connector.as_ref().unwrap_or(name) == connector);
        on.next().map(|(name, _)| name)
    }

    /// Under which name each of `monitors` is kept, by its connector: one name for one monitor.
    /// The same display on another connector is still the same; of two alike without serial
    /// numbers, on other connectors both, the first stays the first.
    fn matches<'a, 'm>(&'a self, monitors: &'m [Monitor]) -> BTreeMap<&'m str, &'a String> {
        // DP-10 comes after DP-9.
        let order = |connector: &str| (connector.len(), connector.to_owned());
        let mut open: Vec<&Monitor> = monitors.iter().collect();
        open.sort_by_key(|monitor| order(&monitor.name));
        let mut free: Vec<(&String, &str, &Display)> = self
            .displays
            .iter()
            .map(|(name, kept)| (name, kept.connector.as_ref().unwrap_or(name).as_str(), kept))
            .collect();
        free.sort_by_key(|(_, on, _)| order(on));
        let mut found = BTreeMap::new();
        for is_it in SURE {
            open.retain(|monitor| {
                let its = free
                    .iter()
                    .position(|(_, on, kept)| is_it(monitor, on, kept));
                if let Some(its) = its {
                    found.insert(monitor.name.as_str(), free.remove(its).0);
                }
                its.is_none()
            });
        }
        found
    }

    /// Keeps what `asked` changed of how the displays were before; those it didn't change stay as
    /// they are kept.
    pub fn keep_displays(&mut self, before: &[Layout], asked: &[Layout], monitors: &[Monitor]) {
        for asked in asked {
            let Some(before) = before.iter().find(|b| b.name == asked.name) else {
                continue;
            };
            let mut changed = Display::default();
            changed.keep(before, asked);
            if changed.is_chosen() {
                self.change_display(&asked.name, monitors, |kept| kept.keep(before, asked));
            }
        }
    }

    /// Changes what is kept for the display on `connector`.
    pub fn change_display(
        &mut self,
        connector: &str,
        monitors: &[Monitor],
        change: impl FnOnce(&mut Display),
    ) {
        let name = self.name(connector, monitors).cloned().unwrap_or_else(|| {
            // Another's may have the connector's name.
            let mut names = (1..).map(|n| match n {
                1 => connector.to_owned(),
                n => format!("{connector} ({n})"),
            });
            names
                .find(|name| !self.displays.contains_key(name))
                .unwrap_or_default()
        });
        let display = self.displays.entry(name.clone()).or_default();
        change(display);
        if !display.is_chosen() && !display.more {
            self.displays.remove(&name);
        } else if let Some(monitor) = monitors.iter().find(|m| m.name == connector) {
            let said = |text: &str| Some(text.to_owned()).filter(|text| !text.is_empty());
            display.make = said(&monitor.make);
            display.model = said(&monitor.model);
            display.serial = said(&monitor.serial);
            display.connector = Some(connector.to_owned()).filter(|c| *c != name);
        }
    }
}

/// Whether `fields` has any that aren't in `known`, or not like that.
fn has_more(fields: &Value, known: &Display) -> bool {
    let known = serde_json::to_value(known).unwrap_or_default();
    let mut fields = fields.as_object().into_iter().flatten();
    fields.any(|(name, value)| !value.is_null() && known.get(name).is_none())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io;
    use std::path::Path;

    use serde_json::json;

    use super::*;

    fn change_in(path: &Path, change: impl FnOnce(&mut Saved)) -> io::Result<Option<PathBuf>> {
        kept::change(path, Saved::of, change)
    }

    /// A folder of the test's own.
    fn folder(name: &str) -> PathBuf {
        let folder = format!("skyarch-saved-{}-{name}", std::process::id());
        let folder = std::env::temp_dir().join(folder);
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn fields(path: &Path) -> Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    fn louder(saved: &mut Saved) {
        saved.input.repeat_rate = Some(40);
    }

    #[test]
    fn a_change_leaves_what_it_does_not_know() {
        let folder = folder("unknown");
        let file = folder.join("settings.json");
        let mut kept = json!({
            "displays": {
                "DP-1": { "scale": "large", "turn": 1, "gamma": 2.2 },
                "DP-2": { "scale": 1.5 },
                "DP-3": 7,
                "DP-4": { "connector": "DP-5", "make": "Dell", "turn": 2, "gamma": 1.8 },
                "DP-6": { "make": "Dell", "scale": 2.0 },
            },
            "keyboard_layout": "de",
            "night": ["dusk", 3000],
            "input": { "speed": 0.5, "wheel": "fast", "left_handed": "yes" },
            "later": { "version": 9 },
        });
        fs::write(&file, kept.to_string()).unwrap();
        let Ok(Has::Fields(known)) = kept::read(&file) else {
            panic!("it is JSON");
        };
        let known = Saved::of(&known);
        assert_eq!(known.keyboard_layout.as_deref(), Some("de"));
        assert_eq!(known.displays["DP-1"].turn, Some(1));
        assert_eq!(known.displays["DP-2"].scale, Some(1.5));
        assert_eq!(known.input.speed, Some(0.5));
        assert_eq!((known.night, known.input.left_handed), (None, None));

        assert_eq!(change_in(&file, louder).unwrap(), None);
        kept["input"]["repeat_rate"] = json!(40);
        assert_eq!(fields(&file), kept);
        // Taking something back leaves the rest, too.
        let change = |saved: &mut Saved| {
            saved.input.speed = None;
            saved.displays.remove("DP-2");
            saved.displays.get_mut("DP-1").unwrap().scale = Some(2.0);
        };
        change_in(&file, change).unwrap();
        kept["input"].as_object_mut().unwrap().remove("speed");
        kept["displays"].as_object_mut().unwrap().remove("DP-2");
        kept["displays"]["DP-1"]["scale"] = json!(2.0);
        assert_eq!(fields(&file), kept);
        // One about which nothing is chosen anymore goes, unless there is more about it.
        change_in(&file, |saved| {
            saved.change_display("DP-5", &[], |kept| kept.turn = None);
            saved.change_display("DP-6", &[], |kept| kept.scale = None);
        })
        .unwrap();
        kept["displays"]["DP-4"]
            .as_object_mut()
            .unwrap()
            .remove("turn");
        kept["displays"].as_object_mut().unwrap().remove("DP-6");
        assert_eq!(fields(&file), kept);
        // Forgotten is what is understood of it.
        change_in(&file, |saved| {
            assert!(saved.has_displays() && saved.has_input());
            saved.forget_displays();
            saved.forget_input();
            assert!(!saved.has_displays() && !saved.has_input());
        })
        .unwrap();
        let left = fields(&file);
        let of_later = json!({ "connector": "DP-5", "make": "Dell", "gamma": 1.8 });
        assert_eq!(
            left["displays"],
            json!({ "DP-1": { "gamma": 2.2 }, "DP-3": 7, "DP-4": of_later })
        );
        assert_eq!(
            left["input"],
            json!({ "wheel": "fast", "left_handed": "yes" })
        );
        assert_eq!(left.get("keyboard_layout"), None);
        assert_eq!(
            (&left["night"], &left["later"]),
            (&kept["night"], &kept["later"])
        );
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_display_keeps_its_settings_on_another_connector() {
        let monitor = |name: &str, model: &str| -> Monitor {
            serde_json::from_value(json!({
                "id": 0, "name": name, "description": "", "width": 1920, "height": 1080,
                "refreshRate": 60.0, "x": 0, "y": 0, "scale": 1.0, "transform": 0,
                "focused": false, "disabled": false, "make": "Dell", "model": model,
                "activeWorkspace": { "id": 1, "name": "1" },
            }))
            .unwrap()
        };
        let mut saved = Saved::default();
        let scale = |saved: &Saved, name: &str, monitors: &[Monitor]| {
            saved.display(name, monitors).and_then(|kept| kept.scale)
        };
        let set = |saved: &mut Saved, name: &str, monitors: &[Monitor], scale: f64| {
            saved.change_display(name, monitors, |kept| kept.scale = Some(scale));
        };
        // What an earlier skyarch kept is for whatever is on the connector, until it's changed.
        saved.displays.insert(
            "DP-1".into(),
            Display {
                scale: Some(3.0),
                ..Display::default()
            },
        );
        let desk = [monitor("DP-1", "Desk")];
        assert_eq!(scale(&saved, "DP-1", &desk), Some(3.0));
        set(&mut saved, "DP-1", &desk, 1.5);
        assert_eq!(saved.displays.len(), 1);
        // Another one there has its own, and neither forgets.
        let hall = [monitor("DP-1", "Hall")];
        assert_eq!(scale(&saved, "DP-1", &hall), None);
        set(&mut saved, "DP-1", &hall, 2.0);
        assert_eq!(scale(&saved, "DP-1", &desk), Some(1.5));
        assert_eq!(scale(&saved, "DP-1", &hall), Some(2.0));
        // On another connector it's still the same, but not a second one like it.
        let moved = [monitor("HDMI-A-1", "Desk")];
        assert_eq!(scale(&saved, "HDMI-A-1", &moved), Some(1.5));
        let two = [monitor("DP-1", "Desk"), monitor("HDMI-A-1", "Desk")];
        assert_eq!(scale(&saved, "HDMI-A-1", &two), None);
        set(&mut saved, "HDMI-A-1", &two, 1.0);
        assert_eq!(scale(&saved, "DP-1", &two), Some(1.5));
        assert_eq!(scale(&saved, "HDMI-A-1", &two), Some(1.0));
        // Unplugged, it's known by its connector.
        assert_eq!(scale(&saved, "HDMI-A-1", &[]), Some(1.0));
        saved.change_display("HDMI-A-1", &two, |kept| kept.scale = None);
        assert_eq!(saved.displays.len(), 2);
    }

    #[test]
    fn two_alike_have_a_place_each() {
        let monitor = |name: &str, serial: &str| -> Monitor {
            serde_json::from_value(json!({
                "id": 0, "name": name, "description": "", "width": 1920, "height": 1080,
                "refreshRate": 60.0, "x": 0, "y": 0, "scale": 1.0, "transform": 0,
                "focused": false, "disabled": false, "make": "Dell", "model": "Desk",
                "serial": serial, "activeWorkspace": { "id": 1, "name": "1" },
            }))
            .unwrap()
        };
        let places = |saved: &Saved, monitors: &[Monitor]| -> Vec<Option<i32>> {
            let place = |m: &Monitor| Some(saved.display(&m.name, monitors)?.place?.0);
            monitors.iter().map(place).collect()
        };
        let placed = |monitors: &[Monitor]| {
            let mut saved = Saved::default();
            for (monitor, x) in monitors.iter().zip([0, 1920]) {
                saved.change_display(&monitor.name, monitors, |kept| kept.place = Some((x, 0)));
            }
            assert_eq!(places(&saved, monitors), [Some(0), Some(1920)]);
            saved
        };
        // The dock gives them other connectors: their serial numbers tell which is which.
        let saved = placed(&[monitor("DP-3", "A1"), monitor("DP-4", "B2")]);
        let docked = [monitor("DP-9", "B2"), monitor("DP-10", "A1")];
        assert_eq!(places(&saved, &docked), [Some(1920), Some(0)]);
        // Swapped, too; and a third one is none of them.
        let swapped = [monitor("DP-3", "B2"), monitor("DP-4", "C3")];
        assert_eq!(places(&saved, &swapped), [Some(1920), None]);
        assert_eq!(saved.gone(&docked), []);
        assert_eq!(saved.gone(&swapped[..1]).len(), 0);
        assert_eq!(saved.gone(&[]).len(), 2);

        // Without any, or with the same, each has its own still.
        for serial in ["", "0x01010101"] {
            let saved = placed(&[monitor("DP-3", serial), monitor("DP-4", serial)]);
            let docked = [monitor("DP-10", serial), monitor("DP-9", serial)];
            assert_eq!(places(&saved, &docked), [Some(1920), Some(0)]);
            let one_stays = [monitor("DP-1", serial), monitor("DP-3", serial)];
            assert_eq!(places(&saved, &one_stays), [Some(1920), Some(0)]);
        }

        // Kept without a serial number, it gets the one that is on its connector.
        let mut saved = placed(&[monitor("DP-3", ""), monitor("DP-4", "")]);
        let now = [monitor("DP-3", "A1"), monitor("DP-4", "B2")];
        assert_eq!(places(&saved, &now), [Some(0), Some(1920)]);
        saved.change_display("DP-4", &now, |kept| kept.turn = Some(1));
        assert_eq!(saved.displays.len(), 2);
        let swapped = [monitor("DP-3", "B2"), monitor("DP-4", "A1")];
        assert_eq!(places(&saved, &swapped), [Some(1920), Some(0)]);
    }

    #[test]
    fn keeping_leaves_the_displays_that_did_not_change() {
        let layout = |name: &str| Layout {
            name: name.into(),
            on: true,
            mode: Mode::parse("1920x1080@60.00Hz").unwrap(),
            x: 0,
            y: 0,
            scale: 1.0,
            turn: 0,
            mirror: None,
        };
        let folder = folder("unchanged");
        let file = folder.join("settings.json");
        // Neither of a later skyarch, nor empty, are they this one's to delete.
        let mut kept = json!({
            "displays": { "DP-1": { "gamma": 2.2 }, "DP-2": { "scale": null }, "DP-3": {} },
        });
        fs::write(&file, kept.to_string()).unwrap();
        let before = ["DP-1", "DP-2", "DP-3", "DP-4"].map(layout);
        let mut asked = before.clone();
        asked[3].scale = 2.0;
        change_in(&file, |saved| saved.keep_displays(&before, &asked, &[])).unwrap();
        kept["displays"]["DP-4"] = json!({ "scale": 2.0 });
        assert_eq!(fields(&file), kept);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_warning_goes_with_what_it_is_about() {
        let folder = folder("warning");
        let aside = folder.join("aside");
        let mut trouble = Trouble {
            said: "can't be read".into(),
            aside: None,
        };
        trouble.is_read();
        assert_eq!(trouble.said, "");
        fs::write(&aside, "{").unwrap();
        (trouble.said, trouble.aside) = ("It is there now.".into(), Some(aside.clone()));
        trouble.is_read();
        assert_eq!(trouble.said, "It is there now.");
        fs::remove_file(&aside).unwrap();
        trouble.is_read();
        assert_eq!(trouble.said, "");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn what_is_no_json_is_moved_aside() {
        let folder = folder("aside");
        let file = folder.join("settings.json");
        let broken = r#"{ "keyboard_layout": "de", }"#;
        for name in ["settings.json.unreadable", "settings.json.unreadable-2"] {
            fs::write(&file, broken).unwrap();
            let aside = change_in(&file, louder).unwrap();
            assert_eq!(aside, Some(folder.join(name)));
            assert_eq!(fs::read_to_string(folder.join(name)).unwrap(), broken);
            assert_eq!(fields(&file), json!({ "input": { "repeat_rate": 40 } }));
        }
        // Nor is one overwritten that can't be opened: here a folder.
        let taken = folder.join("taken.json");
        fs::create_dir(&taken).unwrap();
        assert!(change_in(&taken, louder).is_err());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_link_stays_one() {
        let folder = folder("link");
        let (link, file) = (folder.join("settings.json"), folder.join("dotfiles/s.json"));
        // Also to a file that isn't there yet.
        std::os::unix::fs::symlink("dotfiles/s.json", &link).unwrap();
        for _ in 0..2 {
            change_in(&link, louder).unwrap();
            assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
            assert_eq!(fields(&file)["input"]["repeat_rate"], 40);
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
