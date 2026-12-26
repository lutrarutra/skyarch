//! Hyprland's JSON replies, reduced to the fields the agent uses.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A window's address: Hyprland's handle for it while it exists.
///
/// The JSON replies write it with a `0x` prefix (`0x55df520bf510`), the events without
/// (`55df520bf510`); both parse to the same value. Displayed with the prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Address(pub u64);

impl FromStr for Address {
    type Err = std::num::ParseIntError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let hex = s.strip_prefix("0x").unwrap_or(s);
        u64::from_str_radix(hex, 16).map(Address)
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#x}", self.0)
    }
}

impl<'de> Deserialize<'de> for Address {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

impl Serialize for Address {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// A workspace as windows and monitors refer to it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct WorkspaceRef {
    /// Numeric ID; negative or, since Hyprland leaves it out (0.57), 0 for special workspaces. Those are
    /// told apart by their names.
    #[serde(default)]
    pub id: i64,
    /// Name; the ID as text for ordinary workspaces.
    pub name: String,
}

impl WorkspaceRef {
    /// The number of the workspace that the window here was hidden from (Super + M): skyarch.lua puts each
    /// hidden one on a special workspace of its own, named `special:hidden-3-…` for workspace 3. None for
    /// any other workspace.
    pub fn hidden_from(&self) -> Option<i64> {
        let (from, _) = self.name.strip_prefix("special:hidden-")?.split_once('-')?;
        from.parse().ok().filter(|id| *id > 0)
    }

    /// Whether the window here was closed, and waits before it is asked to ("Closing a window" in skyarch.lua).
    pub fn is_closing(&self) -> bool {
        self.name.starts_with("special:closing-")
    }

    /// The numbered workspace that the window here was closed on, while it waits.
    pub fn closing_from(&self) -> Option<i64> {
        let (from, _) = self
            .name
            .strip_prefix("special:closing-")?
            .split_once('-')?;
        from.parse().ok().filter(|id| *id > 0)
    }

    /// Whether the person sees no window here, and doesn't think of one: it is hidden, or closed.
    pub fn is_away(&self) -> bool {
        self.hidden_from().is_some() || self.is_closing()
    }

    /// How Hyprland's `workspace` rule names it: a numbered one by its number (its name may be another), a
    /// special one by its `special:` name, a named one as `name:` and the name. That of a hidden window is the
    /// one it was hidden from: what is opened beside it isn't hidden. `None` when Hyprland gave neither.
    pub fn rule(&self) -> Option<String> {
        let name = &self.name;
        if self.id > 0 {
            Some(self.id.to_string())
        } else if let Some(from) = self.hidden_from() {
            Some(from.to_string())
        } else if name == "special" || name.starts_with("special:") {
            Some(name.clone())
        } else if name.is_empty() {
            None
        } else {
            Some(format!("name:{name}"))
        }
    }
}

/// A window (Hyprland calls them clients), from `j/clients` or `j/activewindow`.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    /// Hyprland's handle for the window.
    pub address: Address,
    /// Whether the window has been mapped (shown at least once).
    pub mapped: bool,
    /// Whether the window is hidden (for example a background tab of a group).
    pub hidden: bool,
    /// Top-left corner in layout coordinates, the space all monitors share.
    pub at: [i32; 2],
    /// Width and height in layout coordinates.
    pub size: [i32; 2],
    /// The workspace the window is on.
    pub workspace: WorkspaceRef,
    /// Whether the window floats instead of being tiled.
    pub floating: bool,
    /// ID of the monitor the window is on.
    pub monitor: i64,
    /// The application's class (Wayland app ID or X11 class), for example `kitty` or `firefox`.
    pub class: String,
    /// The current title.
    pub title: String,
    /// The class the window was created with.
    pub initial_class: String,
    /// The title the window was created with.
    pub initial_title: String,
    /// The client's process ID.
    pub pid: i64,
    /// Whether this is an X11 window through XWayland.
    pub xwayland: bool,
    /// Fullscreen state: 0 none, 1 maximized, 2 fullscreen.
    pub fullscreen: u8,
    /// Position in the focus history: 0 is the focused window, 1 the one before, and so on.
    #[serde(rename = "focusHistoryID")]
    pub focus_history_id: i64,
    /// A number of its own for as long as Hyprland runs, in hex: also its identifier in the
    /// `ext-foreign-toplevel-list` protocol.
    #[serde(default)]
    pub stable_id: String,
    /// The window it opened for without taking the focus, as a program worked in that one without the
    /// user ([`Version::opens_behind`]).
    #[serde(default, deserialize_with = "window_or_none")]
    pub opened_behind: Option<Address>,
    /// Its tags. Those that a rule sets end with `*`.
    #[serde(default)]
    pub tags: Vec<String>,
}

impl Window {
    /// Whether it opened out of the person's sight, or was left in its first second, and hasn't had the focus
    /// and lost it since (`skyarch.lua`).
    pub fn is_unseen(&self) -> bool {
        self.tags.iter().any(|tag| tag == "skyarch-unseen")
    }

    /// Whether of its program's windows it is the one that opened last or had the focus since (`skyarch.lua`).
    pub fn is_latest(&self) -> bool {
        self.tags.iter().any(|tag| tag == "skyarch-latest")
    }
}

/// An address, where Hyprland gives 0 for none.
fn window_or_none<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Address>, D::Error> {
    let address = Address::deserialize(deserializer)?;
    Ok((address != Address(0)).then_some(address))
}

/// A key or mouse binding, from `j/binds`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Bind {
    /// The modifiers held, as a mask: shift 1, caps lock 2, ctrl 4, alt 8, mod2 16, mod3 32,
    /// super 64, mod5 128.
    #[serde(default)]
    pub modmask: u32,
    /// The key, as the config names it (`Q`, `Return`, `mouse:272`).
    #[serde(default)]
    pub key: String,
    /// The key by its number (XKB's), where the config names it so (`code:10`); 0 otherwise.
    #[serde(default)]
    pub keycode: u32,
    /// What it does, in the config's words, if it gives a description.
    #[serde(default)]
    pub description: String,
    /// The dispatcher it runs, and its argument.
    #[serde(default)]
    pub dispatcher: String,
    #[serde(default)]
    pub arg: String,
    /// The submap it belongs to; empty for the default one.
    #[serde(default)]
    pub submap: String,
    /// Whether the key goes on to what it was for.
    #[serde(default)]
    pub non_consuming: bool,
    /// Whether it happens as the key comes up.
    #[serde(default)]
    pub release: bool,
}

impl Bind {
    /// The combination as people write it: `Super+Shift+Q`, where the key with the logo is called `Super`, as `logo` says.
    pub fn combo(&self, logo: &str) -> String {
        let modifiers = [(64, logo), (4, "Ctrl"), (8, "Alt"), (1, "Shift")];
        let mut parts: Vec<&str> = modifiers
            .iter()
            .filter(|(bit, _)| self.modmask & bit != 0)
            .map(|(_, name)| *name)
            .collect();
        let is_super = ["super_l", "super_r"].contains(&self.key.to_ascii_lowercase().as_str());
        if self.release && is_super {
            return format!("{logo}, tapped");
        }
        // The digits' row, which is named by its places: 1 to 9, and 0.
        let place = match self.keycode {
            place @ 10..=19 => ((place - 9) % 10).to_string(),
            // With the key to talk with on it, it has no name any more.
            66 => "Caps Lock".into(),
            _ => String::new(),
        };
        parts.push(if self.key.is_empty() {
            &place
        } else {
            &self.key
        });
        parts.join("+")
    }
}

fn is_on() -> bool {
    true
}

/// A monitor, from `j/monitors`.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Monitor {
    /// Numeric ID, as windows refer to it.
    pub id: i64,
    /// Connector name, for example `DP-1` or `Virtual-1`.
    pub name: String,
    /// Make, model and serial as one string; may be empty.
    pub description: String,
    /// Width in pixels of the current mode.
    pub width: u32,
    /// Height in pixels of the current mode.
    pub height: u32,
    /// Refresh rate in Hz.
    pub refresh_rate: f64,
    /// Left edge in layout coordinates.
    pub x: i32,
    /// Top edge in layout coordinates.
    pub y: i32,
    /// Scale factor: layout size is the pixel size divided by this.
    pub scale: f64,
    /// Space kept free at the edges by layer surfaces that reserve it (bars, docks, panels), in
    /// layout pixels: left, top, right, bottom.
    #[serde(default)]
    pub reserved: [i32; 4],
    /// Rotation and flip, as `wl_output.transform` (0 is none).
    pub transform: u8,
    /// Whether this monitor has focus.
    pub focused: bool,
    /// Whether the monitor is disabled.
    pub disabled: bool,
    /// Whether it is on: dark, it still has its windows and layers.
    #[serde(default = "is_on", rename = "dpmsStatus")]
    pub on: bool,
    /// The workspace shown on it.
    pub active_workspace: WorkspaceRef,
    /// The special workspace shown over it; its name is empty when none is.
    #[serde(default)]
    pub special_workspace: WorkspaceRef,
    /// The monitor it mirrors, by ID, or `none`.
    #[serde(default)]
    pub mirror_of: String,
    /// Who made it, as it says itself; may be empty.
    #[serde(default)]
    pub make: String,
    /// Its model, as it says itself; may be empty.
    #[serde(default)]
    pub model: String,
    /// Its serial number, as it says itself; may be empty, and some makers give all the same.
    #[serde(default)]
    pub serial: String,
    /// The modes it offers, as `1920x1080@60.00Hz`.
    #[serde(default)]
    pub available_modes: Vec<String>,
}

impl Monitor {
    /// Whether it shows another monitor's picture.
    pub fn mirrors(&self) -> bool {
        !self.mirror_of.is_empty() && self.mirror_of != "none"
    }
}

/// A layer surface (a bar, a dock, a notification, an overlay), from `j/layers`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Layer {
    /// The monitor it is on, by connector name.
    pub monitor: String,
    /// Its layer: 0 background, 1 bottom (both under windows), 2 top, 3 overlay (over them).
    pub level: u8,
    /// Top-left corner in layout coordinates.
    pub at: [i32; 2],
    /// Width and height in layout coordinates.
    pub size: [i32; 2],
    /// What the client calls it (`skyarch-bar`); clients choose it, so it proves nothing.
    pub namespace: String,
    /// The client's process ID.
    pub pid: i64,
}

impl Layer {
    /// Whether the layer is drawn over windows.
    pub fn over_windows(&self) -> bool {
        self.level >= 2
    }

    /// Whether the point, in layout coordinates, is on it.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        contains(self.at, self.size, x, y)
    }
}

impl Window {
    /// Whether it has the focus, or had it last while no window has. One that was hidden had it last too,
    /// and is no window to go on in.
    pub fn has_focus(&self) -> bool {
        self.focus_history_id == 0 && !self.workspace.is_away()
    }

    /// Whether the point, in layout coordinates, is on it.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        contains(self.at, self.size, x, y)
    }
}

pub(crate) fn contains([left, top]: [i32; 2], [width, height]: [i32; 2], x: i32, y: i32) -> bool {
    x >= left && x < left + width && y >= top && y < top + height
}

/// Parses `j/layers`: monitors by name, each with its levels by number, each a list of surfaces.
pub(crate) fn parse_layers(json: &str) -> serde_json::Result<Vec<Layer>> {
    #[derive(Deserialize)]
    struct Output {
        levels: std::collections::BTreeMap<String, Vec<Surface>>,
    }
    #[derive(Deserialize)]
    struct Surface {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        namespace: String,
        pid: i64,
    }
    let outputs: std::collections::BTreeMap<String, Output> = serde_json::from_str(json)?;
    let mut layers = Vec::new();
    for (monitor, output) in outputs {
        for (level, surfaces) in output.levels {
            let level = level.parse().map_err(serde::de::Error::custom)?;
            layers.extend(surfaces.into_iter().map(|s| Layer {
                monitor: monitor.clone(),
                level,
                at: [s.x, s.y],
                size: [s.w, s.h],
                namespace: s.namespace,
                pid: s.pid,
            }));
        }
    }
    Ok(layers)
}

impl Monitor {
    /// Where it is in layout coordinates: x, y, width and height.
    pub(crate) fn area(&self) -> [i32; 4] {
        let size = |pixels: u32| (f64::from(pixels) / self.scale).round() as i32;
        let (width, height) = (size(self.width), size(self.height));
        // Turned by a quarter, its mode's width is its height.
        match self.transform % 2 {
            1 => [self.x, self.y, height, width],
            _ => [self.x, self.y, width, height],
        }
    }
}

/// What is under a point of the desktop, in layout coordinates.
#[derive(Debug, Clone, PartialEq)]
pub enum Under<'a> {
    /// A layer surface drawn over windows.
    Layer(&'a Layer),
    /// A window.
    Window(&'a Window),
    /// Nothing that takes input: the wallpaper, or off every monitor.
    Nothing,
}

/// The namespace of the agent's progress, shown while it works. Clicks pass through it
/// ([`passes_through`]).
pub const PASS_THROUGH: &str = "skyarch-progress";

/// The namespace of the sign that the microphone is open, on every monitor while it is. Clicks pass
/// through it, too.
pub const SIGN: &str = "skyarch-microphone";

/// The namespace of the words that are heard while a request is spoken. Clicks pass through them.
pub const HEARING: &str = "skyarch-hearing";

/// Another one: how loud or bright it is now, shown for a moment after a key changed it.
pub const LEVEL: &str = "skyarch-level";

/// What the user takes a picture of the screen on, over all of each monitor. The names of the other layers of
/// that begin with this one too: none of them is ever in such a picture.
pub const SCREENSHOT: &str = "skyarch-screenshot";

/// Whether clicks go through skyarch's layer of this name: it has an empty input region. Hyprland doesn't
/// list those, so it is known by its name.
pub fn passes_through(namespace: &str) -> bool {
    [PASS_THROUGH, SIGN, HEARING, LEVEL, crate::AGENT_POINTER].contains(&namespace)
}

/// What a click at the point would land on, as far as Hyprland's lists tell: a layer over
/// windows (not one that clicks pass through, [`passes_through`]), else the window shown there (the special workspace's over the monitor's workspace,
/// floating over tiled, then the one focused most recently), else nothing.
///
/// An approximation: Hyprland gives no stacking order, and puts a fullscreen window over the top
/// layer, so a point on a bar is answered with the bar even under a fullscreen window.
pub fn under<'a>(
    monitors: &[Monitor],
    windows: &'a [Window],
    layers: &'a [Layer],
    x: i32,
    y: i32,
) -> Under<'a> {
    let Some(monitor) = monitor_at(monitors, x, y) else {
        return Under::Nothing;
    };
    if let Some(layer) = layer_at(layers, monitor, x, y) {
        return Under::Layer(layer);
    }
    windows
        .iter()
        .filter(|w| shown_on(w, monitor) && w.contains(x, y))
        .min_by_key(|w| (!w.floating, w.focus_history_id))
        .map_or(Under::Nothing, Under::Window)
}

fn monitor_at(monitors: &[Monitor], x: i32, y: i32) -> Option<&Monitor> {
    monitors.iter().find(|m| {
        let size = [
            (f64::from(m.width) / m.scale).round() as i32,
            (f64::from(m.height) / m.scale).round() as i32,
        ];
        !m.disabled && contains([m.x, m.y], size, x, y)
    })
}

/// The layer over windows that a click at the point lands on.
fn layer_at<'a>(layers: &'a [Layer], monitor: &Monitor, x: i32, y: i32) -> Option<&'a Layer> {
    // Overlay before top: higher levels are drawn last.
    layers
        .iter()
        .filter(|l| {
            l.monitor == monitor.name
                && l.over_windows()
                && !passes_through(&l.namespace)
                && l.contains(x, y)
        })
        .max_by_key(|l| l.level)
}

pub(crate) fn shown_on(window: &Window, monitor: &Monitor) -> bool {
    let special = &monitor.special_workspace.name;
    window.mapped
        && !window.hidden
        && if special.is_empty() {
            window.workspace.name == monitor.active_workspace.name
        } else {
            window.workspace.name == *special
        }
}

/// Where Hyprland takes a press of a button for one on the edge of a window, and resizes that
/// (`general:resize_on_border`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Edges {
    /// How far the edge reaches from what the window shows.
    pub reach: f64,
    /// The radius of its corners: what is cut off there is the edge too.
    pub rounding: f64,
}

/// The window whose edge is at the point, where a press resizes it and reaches no application. None on a layer over
/// the windows. A tile never has it inside another; a floating window has it over what is under that.
///
/// An approximation, as [`under`] is one. It takes the corners of all windows to be alike, and doesn't know of
/// popups, on which a press is a click.
pub fn edge_at<'a>(
    monitors: &[Monitor],
    windows: &'a [Window],
    layers: &[Layer],
    edges: Edges,
    x: i32,
    y: i32,
) -> Option<&'a Window> {
    let monitor = monitor_at(monitors, x, y)?;
    if layer_at(layers, monitor, x, y).is_some() {
        return None;
    }
    windows
        .iter()
        .filter(|w| shown_on(w, monitor) && edges.near(w, x, y))
        .min_by_key(|w| {
            let beside = !w.floating && !w.contains(x, y);
            (!w.floating, beside, w.focus_history_id)
        })
        .filter(|w| w.fullscreen == 0)
        .filter(|w| !w.contains(x, y) || edges.cut_off(w, x, y))
}

impl Edges {
    /// Whether the point is in the window or on its edge.
    fn near(&self, window: &Window, x: i32, y: i32) -> bool {
        [x, y].into_iter().enumerate().all(|(i, at)| {
            let (at, begin) = (f64::from(at), f64::from(window.at[i]));
            let end = begin + f64::from(window.size[i]);
            at >= begin - self.reach && at < end + self.reach
        })
    }

    /// Whether the point is outside the curve of one of the window's corners.
    fn cut_off(&self, window: &Window, x: i32, y: i32) -> bool {
        // How far it is into the square of a corner, from the middle of its curve.
        let into = |i: usize, at: i32| {
            let (at, begin) = (f64::from(at), f64::from(window.at[i]));
            let end = begin + f64::from(window.size[i]);
            (begin + self.rounding - at)
                .max(at - (end - self.rounding))
                .max(0.0)
        };
        into(0, x).hypot(into(1, y)) > self.rounding
    }
}

/// A workspace, from `j/workspaces` or `j/activeworkspace`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    /// Numeric ID; special workspaces are negative, or 0 when Hyprland leaves the ID out (0.57
    /// does for a special workspace such as `special:magic`).
    #[serde(default)]
    pub id: i64,
    /// Name; the ID as text for ordinary workspaces.
    pub name: String,
    /// Name of the monitor it is on.
    pub monitor: String,
    /// ID of the monitor it is on.
    #[serde(rename = "monitorID")]
    pub monitor_id: i64,
    /// Number of windows on it.
    pub windows: u32,
    /// Whether a window on it is fullscreen.
    #[serde(rename = "hasfullscreen")]
    pub has_fullscreen: bool,
    /// The layout of its tiles, `dwindle` by itself.
    #[serde(default, rename = "tiledLayout")]
    pub tiled_layout: String,
}

/// Hyprland's version, from `j/version`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Version {
    /// Release version, for example `0.57.2`.
    pub version: String,
    /// Git commit of the build.
    pub commit: String,
    /// Git tag of the build, for example `v0.57.2`.
    pub tag: String,
    /// How it was built, in words: some of its own, and what skyarch's patches add.
    #[serde(default)]
    pub flags: Vec<String>,
}

impl Version {
    /// Whether a popup takes the keyboard only in the window that has it already. Hyprland's own gives
    /// it to any popup that asks, whatever window the user is in; the patch in `hyprland-skyarch` says
    /// that it doesn't.
    pub fn popup_grabs_need_focus(&self) -> bool {
        self.flags.iter().any(|f| f == "popup grabs need focus")
    }

    /// Whether `hl.dsp.send_click` is there, which clicks in a window and leaves the user's pointer and
    /// focus alone: another patch of `hyprland-skyarch`.
    pub fn clicks_in_windows(&self) -> bool {
        self.flags.iter().any(|f| f == "clicks in windows")
    }

    /// Whether `hl.dsp.open_behind` is there: what a window that a program works in opens then leaves the
    /// user's focus alone. Another patch of `hyprland-skyarch`.
    pub fn opens_behind(&self) -> bool {
        self.flags.iter().any(|f| f == "opens behind")
    }

    /// Whether it asks what is under the pointer and shows the hand there ([`crate::Instance::hand_over`]): also a
    /// patch of `hyprland-skyarch`.
    pub fn shows_hand(&self) -> bool {
        self.flags.iter().any(|f| f == "hand on request")
    }
}

/// The keyboard layout settings Hyprland compiles its key binding translation from
/// (`input:kb_rules`, `input:kb_model`, `input:kb_layout`, `input:kb_variant`, `input:kb_options`,
/// or a keymap file in `input:kb_file`). Empty strings mean XKB's defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct KeyboardLayout {
    /// XKB rules.
    pub rules: String,
    /// Keyboard model.
    pub model: String,
    /// Layouts, comma separated.
    pub layout: String,
    /// Variants, comma separated.
    pub variant: String,
    /// Options, comma separated.
    pub options: String,
    /// A keymap file used instead of the names, if set.
    pub file: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patched_hyprland_says_so() {
        let version = |flags: &str| -> Version {
            let json = format!(r#"{{"version":"0.57.2","commit":"a","tag":"v0.57.2"{flags}}}"#);
            serde_json::from_str(&json).unwrap()
        };
        assert!(!version("").popup_grabs_need_focus());
        assert!(!version(r#","flags":["debug"]"#).popup_grabs_need_focus());
        let patched = version(r#","flags":["popup grabs need focus"]"#);
        assert!(patched.popup_grabs_need_focus() && !patched.clicks_in_windows());
        assert!(version(r#","flags":["debug","clicks in windows"]"#).clicks_in_windows());
        assert!(!patched.opens_behind());
        assert!(version(r#","flags":["opens behind"]"#).opens_behind());
        assert!(!patched.shows_hand());
        assert!(version(r#","flags":["hand on request"]"#).shows_hand());
    }

    #[test]
    fn a_binding_says_its_keys() {
        let bind: Bind = serde_json::from_str(
            r#"{"locked":false,"mouse":false,"release":false,"repeat":false,"longPress":false,
                "non_consuming":false,"has_description":true,"modmask":65,"submap":"",
                "key":"Q","keycode":0,"catch_all":false,"description":"Close the window",
                "dispatcher":"killactive","arg":""}"#,
        )
        .unwrap();
        assert_eq!(bind.combo("Super"), "Super+Shift+Q");
        assert_eq!(bind.combo("Command"), "Command+Shift+Q");
        assert_eq!(bind.description, "Close the window");
        let named = |json: &str| serde_json::from_str::<Bind>(json).unwrap().combo("Super");
        assert_eq!(
            named(r#"{"modmask":5,"key":"","keycode":12}"#),
            "Ctrl+Shift+3"
        );
        assert_eq!(named(r#"{"modmask":64,"key":"","keycode":19}"#), "Super+0");
        let tap = r#"{"modmask":64,"key":"SUPER_L","release":true}"#;
        assert_eq!(named(tap), "Super, tapped");
    }

    const FIXTURES: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/hyprland-0.57.2"
    );

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!("{FIXTURES}/{name}.json")).unwrap()
    }

    #[test]
    fn parses_layers() {
        let layers = parse_layers(&fixture("layers")).unwrap();
        assert_eq!(layers.len(), 2);
        let dock = &layers[0];
        assert_eq!(dock.monitor, "Virtual-1");
        assert_eq!((dock.level, dock.namespace.as_str()), (2, "skyarch-dock"));
        assert_eq!((dock.at, dock.size), ([1195, 1134], [170, 60]));
        assert!(dock.over_windows() && dock.contains(1200, 1140));
        assert!(!dock.contains(1365, 1140));
    }

    #[test]
    fn a_point_is_on_a_layer_over_windows_else_the_window_shown() {
        let monitors: Vec<Monitor> = serde_json::from_str(&fixture("monitors")).unwrap();
        let windows: Vec<Window> = serde_json::from_str(&fixture("clients")).unwrap();
        let mut layers = vec![Layer {
            monitor: monitors[0].name.clone(),
            level: 2,
            at: [0, 0],
            size: [100, 30],
            namespace: "skyarch-bar".into(),
            pid: 1,
        }];
        assert!(matches!(
            under(&monitors, &windows, &layers, 40, 25),
            Under::Layer(_)
        ));
        assert!(
            matches!(under(&monitors, &windows, &layers, 40, 40), Under::Window(w) if w.class == "kitty")
        );
        assert_eq!(under(&monitors, &windows, &layers, 5, 5000), Under::Nothing);
        // Clicks pass through the agent's progress and the microphone's sign, to the window below.
        for name in [PASS_THROUGH, SIGN, HEARING, LEVEL, crate::AGENT_POINTER] {
            layers[0].namespace = name.into();
            assert!(matches!(
                under(&monitors, &windows, &layers, 40, 25),
                Under::Window(_)
            ));
        }
        layers[0].namespace = "skyarch-bar".into();
        // A layer under windows is not what a click lands on.
        layers[0].level = 0;
        assert!(matches!(
            under(&monitors, &windows, &layers, 40, 25),
            Under::Window(_)
        ));
        // Nor is a window on a workspace that isn't shown.
        let mut hidden = windows.clone();
        hidden[0].workspace.name = "2".into();
        assert_eq!(under(&monitors, &hidden, &layers, 40, 40), Under::Nothing);
    }

    #[test]
    fn a_press_beside_a_window_is_on_its_edge() {
        let monitors: Vec<Monitor> = serde_json::from_str(&fixture("monitors")).unwrap();
        let one = serde_json::from_str::<Vec<Window>>(&fixture("clients"))
            .unwrap()
            .remove(0);
        let window = |id: u64, at, size, floating| Window {
            address: Address(id),
            at,
            size,
            floating,
            focus_history_id: id as i64,
            ..one.clone()
        };
        // Two tiles with the gap of config/hypr/skyarch.lua, 5 and a border of 1 for each.
        let left = window(1, [11, 40], [600, 800], false);
        let right = window(2, [623, 40], [600, 800], false);
        let mut windows = vec![left, right];
        let edges = Edges {
            reach: 8.0,
            rounding: 12.0,
        };
        let edge = |windows: &[Window], layers: &[Layer], x, y| {
            edge_at(&monitors, windows, layers, edges, x, y).map(|w| w.address.0)
        };
        // All of the gap, and nothing of what the windows show: a scrollbar at the edge is clicked.
        assert!((611..623).all(|x| edge(&windows, &[], x, 400).is_some()));
        assert_eq!(edge(&windows, &[], 610, 400), None);
        assert_eq!(edge(&windows, &[], 623, 400), None);
        // But for what the round corner leaves out.
        assert_eq!(edge(&windows, &[], 624, 41), Some(2));
        assert_eq!(edge(&windows, &[], 610, 839), Some(1));
        assert_eq!(edge(&windows, &[], 628, 45), None);
        // Beside the outer ones as far as it reaches.
        assert_eq!(edge(&windows, &[], 3, 400), Some(1));
        assert_eq!(edge(&windows, &[], 2, 400), None);
        // On a bar there it isn't.
        let bar = Layer {
            monitor: monitors[0].name.clone(),
            level: 2,
            at: [0, 0],
            size: [3440, 36],
            namespace: "skyarch-bar".into(),
            pid: 1,
        };
        assert_eq!(edge(&windows, &[], 300, 35), Some(1));
        assert_eq!(edge(&windows, std::slice::from_ref(&bar), 300, 35), None);
        // Nor anywhere under the map of all workspaces.
        let map = Layer {
            level: 3,
            size: [3440, 1440],
            namespace: "skyarch-overview".into(),
            ..bar
        };
        assert!((611..623).all(|x| edge(&windows, std::slice::from_ref(&map), x, 400).is_none()));
        // A floating window has it over the tile, and in the gap that is under it nothing is an edge.
        windows.push(window(3, [300, 300], [500, 200], true));
        assert_eq!(edge(&windows, &[], 295, 400), Some(3));
        assert_eq!(edge(&windows, &[], 291, 400), None);
        assert_eq!(edge(&windows, &[], 615, 400), None);
        // One in front of that has its own.
        windows.push(window(0, [500, 350], [100, 100], true));
        assert_eq!(edge(&windows, &[], 495, 400), Some(0));
        // A full-screen window has none.
        let mut full = window(4, [0, 0], [3440, 1440], false);
        full.fullscreen = 2;
        assert_eq!(edge(&[full], &[], 0, 0), None);
    }

    #[test]
    fn address_parses_with_and_without_prefix() {
        let a: Address = "0x55df520bf510".parse().unwrap();
        let b: Address = "55df520bf510".parse().unwrap();
        assert_eq!(a, b);
        assert_eq!(a.to_string(), "0x55df520bf510");
    }

    #[test]
    fn parses_clients() {
        let windows: Vec<Window> = serde_json::from_str(&fixture("clients")).unwrap();
        assert_eq!(windows.len(), 1);
        let w = &windows[0];
        assert_eq!(w.address, Address(0x55df_520b_f510));
        assert_eq!(w.class, "kitty");
        assert_eq!(w.title, "~");
        assert_eq!((w.at, w.size), ([22, 22], [3396, 1396]));
        assert_eq!(w.workspace.id, 1);
        assert_eq!(w.focus_history_id, 0);
        assert!(!w.xwayland);
    }

    #[test]
    fn parses_monitors() {
        let monitors: Vec<Monitor> = serde_json::from_str(&fixture("monitors")).unwrap();
        let m = &monitors[0];
        assert_eq!(m.name, "Virtual-1");
        assert_eq!((m.width, m.height, m.scale), (3440, 1440, 1.0));
        assert_eq!(m.active_workspace.name, "1");
        assert_eq!(m.reserved, [0, 0, 0, 0]);
        assert!(m.focused);
    }

    #[test]
    fn parses_workspaces_and_version() {
        let workspaces: Vec<Workspace> = serde_json::from_str(&fixture("workspaces")).unwrap();
        assert_eq!(workspaces[0].monitor, "Virtual-1");
        let empty: Workspace = serde_json::from_str(&fixture("activeworkspace-empty")).unwrap();
        assert_eq!((empty.id, empty.windows), (2, 0));
        let version: Version = serde_json::from_str(&fixture("version")).unwrap();
        assert_eq!(version.version, "0.57.2");
    }

    #[test]
    fn a_hidden_windows_workspace_says_where_it_came_from() {
        let from = |name: &str| {
            let name = name.to_owned();
            WorkspaceRef { id: 0, name }.hidden_from()
        };
        assert_eq!(from("special:hidden-3-18000004"), Some(3));
        assert_eq!(from("special:hidden-12-1"), Some(12));
        let away = |name: &str| {
            WorkspaceRef {
                id: -98,
                name: name.into(),
            }
            .is_away()
        };
        assert!(away("special:hidden-3-18000004") && away("special:closing-3-18000004"));
        assert!(!away("special:magic") && !away("3"));
        let closed = |name: &str| {
            let name = name.into();
            WorkspaceRef { id: 0, name }.closing_from()
        };
        assert_eq!(closed("special:closing-3-18000004"), Some(3));
        assert_eq!(closed("special:closing-0-18000004"), None);
        assert_eq!(closed("special:hidden-3-18000004"), None);
        for other in [
            "3",
            "special:magic",
            "special:hidden",
            "special:hidden-3",
            "special:hidden-0-1",
            "hidden-3-1",
        ] {
            assert_eq!(from(other), None, "{other}");
        }
    }

    #[test]
    fn a_special_workspace_may_have_no_id() {
        // As Hyprland 0.57.2 lists one in j/workspaces, with a window in it.
        let special = r#"{"address": "special:magic", "type": "special", "name": "special:magic",
            "monitor": "Virtual-1", "monitorID": 0, "windows": 1, "hasfullscreen": false,
            "lastwindow": "0x5624d0b57bf0", "lastwindowtitle": "~", "ispersistent": false,
            "tiledLayout": "dwindle"}"#;
        let workspace: Workspace = serde_json::from_str(special).unwrap();
        assert_eq!(
            (workspace.id, workspace.name.as_str()),
            (0, "special:magic")
        );
    }
}
