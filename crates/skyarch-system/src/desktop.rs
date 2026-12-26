//! The displays, the keyboard and pointer, and the night light. skyarch's daemon has them: it
//! speaks with the compositor and keeps what was chosen, for the settings as for the agent, so
//! this is only what to ask it (`ai.skyarch.Desktop1`), and how displays are laid out.

use std::collections::BTreeMap;

use async_channel::Receiver;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use zbus::blocking::Connection;

use crate::Error;
use crate::bus::{self, Of, proxy};
use crate::shortcuts::{Changes, Shortcuts};

pub const SERVICE: &str = "ai.skyarch.Agent1";
pub const PATH: &str = "/ai/skyarch/Desktop1";
const INTERFACE: &str = "ai.skyarch.Desktop1";
const SETTINGS_PATH: &str = "/ai/skyarch/Settings1";
/// Who it is, where it doesn't run.
const NAME: &str = "The skyarch daemon";

/// A resolution, with how often a second the picture changes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub refresh: f64,
}

impl Mode {
    /// From Hyprland's list: `1920x1080@60.00Hz`.
    pub fn parse(text: &str) -> Option<Mode> {
        let (size, refresh) = text.trim_end_matches("Hz").split_once('@')?;
        let (width, height) = size.split_once('x')?;
        Some(Mode {
            width: width.parse().ok()?,
            height: height.parse().ok()?,
            refresh: refresh.parse().ok()?,
        })
    }

    /// Whether they are one mode: the list rounds the refresh rate, the mode in use doesn't.
    pub fn is(&self, other: &Mode) -> bool {
        (self.width, self.height) == (other.width, other.height)
            && (self.refresh - other.refresh).abs() < 0.02
    }

    /// The scales at which the picture has a whole number of points, from 1 to 3; the compositor
    /// takes no others. Wayland counts them in 120ths.
    pub fn scales(&self) -> Vec<f64> {
        (120..=360)
            .filter(|n| (self.width * 120).is_multiple_of(*n))
            .filter(|n| (self.height * 120).is_multiple_of(*n))
            .map(|n| f64::from(n) / 120.0)
            .collect()
    }
}

/// How a display is set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    /// Its connector: `eDP-1`.
    pub name: String,
    pub on: bool,
    pub mode: Mode,
    /// Where its top left corner is, in points.
    pub x: i32,
    pub y: i32,
    pub scale: f64,
    /// Quarter turns, 0 to 3; 4 more when mirrored (`wl_output.transform`).
    pub turn: u8,
    /// The display whose picture it shows, by connector.
    pub mirror: Option<String>,
}

impl Layout {
    /// How large it is, in points.
    pub fn size(&self) -> (i32, i32) {
        let points = |pixels: u32| (f64::from(pixels) / self.scale.max(0.1)).round() as i32;
        let (width, height) = (points(self.mode.width), points(self.mode.height));
        if self.turn.is_multiple_of(2) {
            (width, height)
        } else {
            (height, width)
        }
    }

    /// Whether it has a place of its own among the others.
    pub fn placed(&self) -> bool {
        self.on && self.mirror.is_none()
    }

    fn overlaps(&self, other: &Layout) -> bool {
        let ((w, h), (ow, oh)) = (self.size(), other.size());
        self.x < other.x + ow
            && other.x < self.x + w
            && self.y < other.y + oh
            && other.y < self.y + h
    }
}

/// A display that is plugged in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Display {
    /// What to call it: its maker and model, or that it's built in.
    pub title: String,
    pub modes: Vec<Mode>,
    pub now: Layout,
}

/// All displays.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Displays {
    pub displays: Vec<Display>,
    /// For how many seconds the last change stays unless it's kept.
    pub trying: Option<u32>,
    /// Whether skyarch keeps something about them, over Hyprland's own config.
    #[serde(default)]
    pub kept: bool,
    /// What is wrong with the file in which skyarch keeps what was chosen, as a sentence; else
    /// empty.
    #[serde(default)]
    pub problem: String,
}

impl Display {
    /// The resolutions it has, the largest first.
    pub fn sizes(&self) -> Vec<(u32, u32)> {
        let mut sizes: Vec<(u32, u32)> = self.modes.iter().map(|m| (m.width, m.height)).collect();
        sizes.sort_by_key(|(width, height)| {
            std::cmp::Reverse((u64::from(*width) * u64::from(*height), *width))
        });
        sizes.dedup();
        sizes
    }

    /// The refresh rates it has at the resolution it's in, the fastest first.
    pub fn rates(&self) -> Vec<f64> {
        let now = self.now.mode;
        let same = |mode: &&Mode| (mode.width, mode.height) == (now.width, now.height);
        let mut rates: Vec<f64> = self.modes.iter().filter(same).map(|m| m.refresh).collect();
        rates.sort_by(|a, b| b.total_cmp(a));
        rates
    }

    /// `layout` at another resolution: as fast as it was if that can be, else as fast as it goes.
    fn resize(&self, layout: &mut Layout, (width, height): (u32, u32)) {
        let of_size = || {
            let same = |mode: &&Mode| (mode.width, mode.height) == (width, height);
            self.modes.iter().filter(same)
        };
        let before = layout.mode.refresh;
        let Some(mode) = of_size()
            .find(|mode| (mode.refresh - before).abs() < 0.5)
            .or_else(|| of_size().max_by(|a, b| a.refresh.total_cmp(&b.refresh)))
        else {
            return;
        };
        layout.mode = *mode;
        let off = |scale: &f64| (scale - layout.scale).abs();
        let scales = mode.scales();
        if let Some(near) = scales.iter().min_by(|a, b| off(a).total_cmp(&off(b))) {
            layout.scale = *near;
        }
    }
}

/// What the person changes about a display.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    On(bool),
    Size((u32, u32)),
    Refresh(f64),
    Scale(f64),
    Turn(u8),
    /// Beside [`Displays::before`].
    Side(Side),
    /// The same picture as another's.
    Mirror(String),
}

impl Displays {
    /// The layouts to ask for with `change` made to the display `name`: the others stay on their
    /// sides.
    pub fn with(&self, name: &str, change: Change) -> Vec<Layout> {
        let mut layouts: Vec<Layout> = self.displays.iter().map(|d| d.now.clone()).collect();
        let mut sides = sides(&layouts);
        let found = self.displays.iter().zip(&mut layouts);
        let Some((display, layout)) = found.into_iter().find(|(d, _)| d.now.name == name) else {
            return layouts;
        };
        let was = layout.placed();
        match change {
            Change::On(on) => {
                layout.on = on;
                layout.mirror = None;
            }
            Change::Size(size) => display.resize(layout, size),
            Change::Refresh(refresh) => layout.mode.refresh = refresh,
            Change::Scale(scale) => layout.scale = scale,
            Change::Turn(turn) => layout.turn = turn,
            Change::Side(side) => {
                layout.mirror = None;
                sides.insert(name.to_owned(), side);
            }
            Change::Mirror(source) => layout.mirror = Some(source),
        }
        let is = layout.placed();
        if !is {
            // There is no picture of its own to show elsewhere.
            for other in &mut layouts {
                if other.mirror.as_deref() == Some(name) {
                    other.mirror = None;
                }
            }
        }
        // One that gets a place comes after those that have theirs.
        layouts.sort_by_key(|layout| is && !was && layout.name == name);
        arrange(&mut layouts, &sides);
        layouts
    }

    /// The display from which it's said on which side `name` is, or would be; none for the first.
    pub fn before(&self, name: &str) -> Option<&Display> {
        let this = self.displays.iter().position(|d| d.now.name == name)?;
        let end = if self.displays[this].now.placed() {
            this
        } else {
            self.displays.len()
        };
        let mut before = self.displays[..end].iter();
        before.rfind(|d| d.now.placed())
    }

    /// On which side of [`before`](Self::before) it is.
    pub fn side(&self, name: &str) -> Option<Side> {
        let layouts: Vec<Layout> = self.displays.iter().map(|d| d.now.clone()).collect();
        sides(&layouts).get(name).copied()
    }
}

/// On which side of the display before it one is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Right,
    Left,
    Above,
    Below,
}

/// Where each display is, seen from the one before it. The first has none, nor has one without a
/// place of its own.
pub fn sides(layouts: &[Layout]) -> BTreeMap<String, Side> {
    let placed: Vec<&Layout> = layouts.iter().filter(|l| l.placed()).collect();
    placed
        .windows(2)
        .map(|pair| {
            let (before, this) = (pair[0], pair[1]);
            let (width, height) = before.size();
            let (own_width, own_height) = this.size();
            // How far beyond each edge; the furthest is the side.
            let side = [
                (this.x - (before.x + width), Side::Right),
                (before.x - (this.x + own_width), Side::Left),
                (before.y - (this.y + own_height), Side::Above),
                (this.y - (before.y + height), Side::Below),
            ]
            .into_iter()
            // The first of equals.
            .rev()
            .max_by_key(|(gap, _)| *gap)
            .map_or(Side::Right, |(_, side)| side);
            (this.name.clone(), side)
        })
        .collect()
}

/// Places the displays edge to edge, each on its side of the one before it (right where `sides`
/// doesn't say), further out where another is already. The leftmost and topmost are at 0.
pub fn arrange(layouts: &mut [Layout], sides: &BTreeMap<String, Side>) {
    let mut done: Vec<Layout> = Vec::new();
    for layout in layouts.iter_mut().filter(|l| l.placed()) {
        if let Some(before) = done.last() {
            let side = sides.get(&layout.name).copied().unwrap_or(Side::Right);
            beside(layout, before, side);
            while let Some(other) = done.iter().find(|other| layout.overlaps(other)) {
                beside(layout, other, side);
            }
        }
        done.push(layout.clone());
    }
    let left = done.iter().map(|l| l.x).min().unwrap_or(0);
    let top = done.iter().map(|l| l.y).min().unwrap_or(0);
    for layout in layouts.iter_mut().filter(|l| l.placed()) {
        layout.x -= left;
        layout.y -= top;
    }
}

/// Moves `layout` to the side of `other`; along that edge it stays with the one it was placed by.
fn beside(layout: &mut Layout, other: &Layout, side: Side) {
    let ((width, height), (other_width, other_height)) = (layout.size(), other.size());
    match side {
        Side::Right => (layout.x, layout.y) = (other.x + other_width, other.y),
        Side::Left => (layout.x, layout.y) = (other.x - width, other.y),
        Side::Above => (layout.x, layout.y) = (other.x, other.y - height),
        Side::Below => (layout.x, layout.y) = (other.x, other.y + other_height),
    }
}

/// How the keyboard and the pointers are set.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Input {
    /// As xkb names them; several with commas, and then `variant` too.
    pub layout: String,
    pub variant: String,
    pub options: String,
    /// Letters a second while a key is held; 0 for none.
    pub repeat_rate: u32,
    /// Milliseconds until they start.
    pub repeat_delay: u32,
    /// From -1 to 1.
    pub speed: f64,
    /// Whether the pointer goes further when it is moved faster.
    pub acceleration: bool,
    pub left_handed: bool,
    /// The page moves with the fingers, not against them.
    pub natural_scroll: bool,
    /// None without one.
    pub touchpad: Option<Touchpad>,
    /// As [`Displays::kept`].
    #[serde(default)]
    pub kept: bool,
    /// As [`Displays::problem`].
    #[serde(default)]
    pub problem: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Touchpad {
    pub natural_scroll: bool,
    pub tap: bool,
    /// Off while a key is typed: a palm would move the pointer.
    pub off_while_typing: bool,
}

/// What to change of [`Input`]: what is there.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InputChange {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keyboard: Option<Keyboard>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repeat_rate: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repeat_delay: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acceleration: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left_handed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub natural_scroll: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub touchpad_natural_scroll: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub touchpad_tap: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub touchpad_off_while_typing: Option<bool>,
}

/// A keyboard layout with what belongs to it: a variant of one layout is none of another.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Keyboard {
    pub layout: String,
    #[serde(default)]
    pub variant: String,
    #[serde(default)]
    pub options: String,
}

impl Input {
    pub fn keyboard(&self) -> Keyboard {
        Keyboard {
            layout: self.layout.clone(),
            variant: self.variant.clone(),
            options: self.options.clone(),
        }
    }
}

/// When the light is warm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum When {
    #[default]
    Off,
    On,
    /// From sunset to sunrise.
    Night,
}

/// The night light.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Night {
    pub when: When,
    /// Of the warm light, in Kelvin.
    pub warmth: u32,
    /// Whether it's warm now.
    pub warm: bool,
    /// The city whose sunset it is: the time zone's. None when it has none.
    pub place: Option<String>,
    /// Why it can't be, or on which displays, as a sentence, also while it's off; else empty.
    pub problem: String,
}

/// The warmest and the least warm the night light goes, in Kelvin.
pub const WARMTH: std::ops::RangeInclusive<u32> = 2500..=6000;

/// The daemon's side of it.
#[derive(Debug, Clone)]
pub struct Desktop {
    bus: Connection,
}

impl Desktop {
    pub fn new(bus: Connection) -> Desktop {
        Desktop { bus }
    }

    /// Over the session bus.
    pub fn session() -> Result<Desktop, Error> {
        Ok(Desktop::new(Connection::session()?))
    }

    pub fn displays(&self) -> Result<Displays, Error> {
        self.read("Displays")
    }

    /// Sets the displays, all at once, for as many seconds as it returns; they go back unless
    /// [`keep`](Self::keep) comes until then.
    pub fn try_displays(&self, layouts: &[Layout]) -> Result<u32, Error> {
        self.call("TryDisplays", &(json(&layouts)?,))
    }

    pub fn keep(&self) -> Result<(), Error> {
        self.call("KeepDisplays", &())
    }

    pub fn revert(&self) -> Result<(), Error> {
        self.call("RevertDisplays", &())
    }

    /// Leaves the displays to Hyprland's own config: what was chosen is forgotten.
    pub fn forget_displays(&self) -> Result<(), Error> {
        self.call("Forget", &("displays",))
    }

    /// The same for the keyboard and the pointers.
    pub fn forget_input(&self) -> Result<(), Error> {
        self.call("Forget", &("input",))
    }

    pub fn input(&self) -> Result<Input, Error> {
        self.read("Input")
    }

    pub fn set_input(&self, change: &InputChange) -> Result<(), Error> {
        self.call("SetInput", &(json(change)?,))
    }

    pub fn night(&self) -> Result<Night, Error> {
        self.read("Night")
    }

    pub fn set_night(&self, when: When, warmth: u32) -> Result<(), Error> {
        self.call("SetNight", &(json(&(when, warmth))?,))
    }

    /// The displays and the night light, now and after every change.
    pub fn watch_displays(&self) -> Receiver<Result<(Displays, Night), Error>> {
        let desktop = self.clone();
        bus::watch(&self.bus, SOURCES, move || {
            Ok((desktop.displays()?, desktop.night()?))
        })
    }

    /// The keyboard and the pointers, now and after every change.
    pub fn watch_input(&self) -> Receiver<Result<Input, Error>> {
        let desktop = self.clone();
        bus::watch(&self.bus, SOURCES, move || desktop.input())
    }

    pub fn shortcuts(&self) -> Result<Shortcuts, Error> {
        self.read("Shortcuts")
    }

    /// Gives shortcuts other keys, all of them or none. Only skyarch's settings may.
    pub fn change_shortcuts(&self, changes: &Changes) -> Result<(), Error> {
        self.call("ChangeShortcuts", &(json(changes)?,))
    }

    /// Keys are being chosen, for the next seconds, or no more. Only skyarch's settings may say so.
    pub fn choosing(&self, on: bool) -> Result<(), Error> {
        self.call("Choosing", &(on,))
    }

    /// The shortcuts, now and after every change.
    pub fn watch_shortcuts(&self) -> Receiver<Result<Shortcuts, Error>> {
        let desktop = self.clone();
        bus::watch(&self.bus, SOURCES, move || desktop.shortcuts())
    }

    fn read<T: DeserializeOwned>(&self, method: &str) -> Result<T, Error> {
        let text: String = self.call(method, &())?;
        serde_json::from_str(&text)
            .map_err(|e| Error::Failed(format!("The skyarch daemon is of another version: {e}.")))
    }

    fn call<R>(
        &self,
        method: &str,
        body: &(impl Serialize + zbus::zvariant::DynamicType),
    ) -> Result<R, Error>
    where
        R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
    {
        proxy(&self.bus, SERVICE, PATH, INTERFACE)
            .and_then(|daemon| bus::get(&daemon, method, body))
            .map_err(|error| Error::of(error, NAME))
    }
}

/// The agent changes some of these through its settings.
const SOURCES: &[Of] = &[
    Of::Object(SERVICE, PATH),
    Of::Object(SERVICE, SETTINGS_PATH),
];

fn json(value: &impl Serialize) -> Result<String, Error> {
    serde_json::to_string(value).map_err(|e| Error::Failed(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(name: &str, width: u32, height: u32, x: i32, y: i32) -> Layout {
        Layout {
            name: name.into(),
            on: true,
            mode: Mode {
                width,
                height,
                refresh: 60.0,
            },
            x,
            y,
            scale: 1.0,
            turn: 0,
            mirror: None,
        }
    }

    fn at(layouts: &[Layout]) -> Vec<(i32, i32)> {
        layouts.iter().map(|l| (l.x, l.y)).collect()
    }

    #[test]
    fn modes_and_the_scales_they_allow() {
        let mode = Mode::parse("1920x1080@59.95Hz").unwrap();
        assert_eq!((mode.width, mode.height, mode.refresh), (1920, 1080, 59.95));
        assert!(mode.is(&Mode {
            refresh: 59.951,
            ..mode
        }));
        assert_eq!(Mode::parse("preferred"), None);
        let scales = mode.scales();
        for scale in [1.0, 1.25, 1.5, 2.0] {
            assert!(scales.contains(&scale), "{scale}");
        }
        // 1920 / 1.75 isn't whole.
        assert!(!scales.contains(&1.75));
        let small = Mode {
            width: 1366,
            height: 768,
            refresh: 60.0,
        };
        assert_eq!(small.scales(), [1.0, 2.0]);
    }

    #[test]
    fn displays_stay_on_their_side_when_one_changes_its_size() {
        let mut both = [
            layout("eDP-1", 2560, 1600, 1920, 0),
            layout("DP-1", 1920, 1080, 0, 0),
        ];
        let kept = sides(&both);
        assert_eq!(kept["DP-1"], Side::Left);
        both[0].scale = 2.0;
        both[1].turn = 1;
        arrange(&mut both, &kept);
        assert_eq!(at(&both), [(1080, 0), (0, 0)]);
        for (side, places) in [
            (Side::Right, [(0, 0), (1280, 0)]),
            (Side::Above, [(0, 1920), (0, 0)]),
            (Side::Below, [(0, 0), (0, 800)]),
        ] {
            arrange(&mut both, &BTreeMap::from([("DP-1".into(), side)]));
            assert_eq!(at(&both), places);
            assert_eq!(sides(&both)["DP-1"], side);
        }
    }

    #[test]
    fn a_change_leaves_the_rest_as_it_was() {
        let display = |name: &str, x| Display {
            title: name.into(),
            modes: [
                "1920x1080@60.00Hz",
                "1920x1080@143.98Hz",
                "1366x768@59.79Hz",
                "1280x720@50.00Hz",
            ]
            .iter()
            .filter_map(|mode| Mode::parse(mode))
            .collect(),
            now: Layout {
                scale: 1.25,
                ..layout(name, 1920, 1080, x, 0)
            },
        };
        let mut all = Displays {
            displays: vec![display("eDP-1", 1536), display("DP-1", 0)],
            trying: None,
            kept: false,
            problem: String::new(),
        };
        assert_eq!(
            all.displays[0].sizes(),
            [(1920, 1080), (1366, 768), (1280, 720)]
        );
        assert_eq!(all.displays[0].rates(), [143.98, 60.0]);
        assert_eq!(all.before("eDP-1"), None);
        assert_eq!(all.before("DP-1").unwrap().title, "eDP-1");
        assert_eq!(all.side("DP-1"), Some(Side::Left));

        // The nearest rate, and the nearest scale that it allows.
        let small = all.with("DP-1", Change::Size((1366, 768)));
        assert_eq!((small[1].mode.refresh, small[1].scale), (59.79, 1.0));
        assert_eq!(at(&small), [(1366, 0), (0, 0)]);
        let slow = all.with("DP-1", Change::Size((1280, 720)));
        assert_eq!(slow[1].mode.refresh, 50.0);

        let mirrored = all.with("eDP-1", Change::Mirror("DP-1".into()));
        assert_eq!(mirrored[1].x, 0);
        all.displays[0].now = mirrored[0].clone();
        assert_eq!(all.before("eDP-1").unwrap().title, "DP-1");
        assert_eq!(all.before("DP-1"), None);
        let below = all.with("eDP-1", Change::Side(Side::Below));
        assert_eq!((below[1].name.as_str(), below[1].y), ("eDP-1", 864));
        // What it mirrors goes off: its own picture again.
        let off = all.with("DP-1", Change::On(false));
        assert!(off[0].placed() && !off[1].on);
    }

    #[test]
    fn no_two_displays_overlap_and_some_have_no_place() {
        let mut four = [
            layout("A", 1000, 1000, 0, 0),
            layout("B", 1000, 1000, 0, 0),
            layout("C", 1000, 1000, 0, 0),
            layout("D", 1000, 1000, 70, 70),
        ];
        four[3].on = false;
        // C is left of B, where A is.
        let sides = BTreeMap::from([("B".into(), Side::Right), ("C".into(), Side::Left)]);
        arrange(&mut four, &sides);
        assert_eq!(at(&four), [(1000, 0), (2000, 0), (0, 0), (70, 70)]);
        four[1].mirror = Some("A".into());
        arrange(&mut four, &BTreeMap::new());
        assert_eq!((four[0].x, four[2].x), (0, 1000));
    }
}
