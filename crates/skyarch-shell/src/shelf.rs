//! What the bar and the dock hold, without GTK: the apps with windows on each workspace (the
//! bar), the pinned apps then the others with windows (the dock), each with its windows.
//!
//! The pins are desktop file IDs, one per line, in `$XDG_CONFIG_HOME/skyarch/dock` (or, until the
//! user changes them, the first `skyarch/dock` in `$XDG_CONFIG_DIRS`); the bar's Apps menu shows
//! them, and the dock when it is on. Without either file they are the default web browser, file
//! manager, terminal and text editor.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io;
use std::path::PathBuf;

use skyarch_apps::{App, Apps};
use skyarch_hypr::Window;

/// The default pins: these kinds of app, as the user's defaults name them.
const DEFAULT_KINDS: [Kind; 4] = [
    Kind::Default("x-scheme-handler/https"),
    Kind::Default("inode/directory"),
    Kind::Terminal,
    Kind::Default("text/plain"),
];

enum Kind {
    /// The default app for a MIME type.
    Default(&'static str),
    /// The default terminal (from `xdg-terminals.list`).
    Terminal,
}

/// One app in the dock, or on a workspace in the bar.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// The desktop file ID, or `class:` and the window class for windows of no known app.
    pub key: String,
    pub app: Option<App>,
    /// The name shown and spoken.
    pub name: String,
    pub pinned: bool,
    /// Its windows, most recently focused first, the hidden ones after the others.
    pub windows: Vec<Window>,
}

impl Entry {
    /// It has the focused window.
    pub fn focused(&self) -> bool {
        self.windows.first().is_some_and(Window::has_focus)
    }

    /// All its windows are hidden: in the bar those of an app are an entry of their own.
    pub fn hidden(&self) -> bool {
        !self.windows.is_empty() && self.visible().is_empty()
    }

    /// The windows that aren't hidden, and those that are.
    pub fn visible(&self) -> &[Window] {
        &self.windows[..self.first_hidden()]
    }

    pub fn put_away(&self) -> &[Window] {
        &self.windows[self.first_hidden()..]
    }

    fn first_hidden(&self) -> usize {
        self.windows.partition_point(|w| !is_hidden(w))
    }

    /// The window a click brings forward: the most recent one, or, when the app already has
    /// focus, the one it had longest ago, so clicks go round all of its windows. A hidden one only
    /// where no other is left to go to.
    pub fn next_window(&self) -> Option<&Window> {
        match self.visible() {
            [_, .., last] if self.focused() => Some(last),
            [_] if self.focused() => self.put_away().first().or(self.windows.first()),
            _ => self.windows.first(),
        }
    }

    /// The same with its windows on the workspace that window rules name `place`, the hidden ones too.
    pub fn on(&self, place: &str) -> Entry {
        let there = |w: &&Window| w.workspace.rule().as_deref() == Some(place);
        Entry {
            windows: self.windows.iter().filter(there).cloned().collect(),
            ..self.clone()
        }
    }

    fn sort(&mut self) {
        // Hyprland numbers windows by focus: 0 has it, 1 had it before, and so on.
        self.windows
            .sort_by_key(|w| (is_hidden(w), w.focus_history_id));
    }
}

/// Whether the person hid it (Super + M).
fn is_hidden(window: &Window) -> bool {
    window.workspace.hidden_from().is_some()
}

/// The dock's entries: the pins in order, then the other apps with windows, in the order their
/// first windows opened.
pub fn entries(pins: &[String], apps: &Apps, windows: &[Window]) -> Vec<Entry> {
    let mut entries: Vec<Entry> = pins
        .iter()
        .filter_map(|id| apps.by_id(id))
        .map(|app| Entry {
            key: app.id.clone(),
            name: app.name.clone(),
            app: Some(app.clone()),
            pinned: true,
            windows: Vec::new(),
        })
        .collect();
    // Hyprland lists windows in the order they opened.
    for window in windows.iter().filter(|w| w.mapped && !w.class.is_empty()) {
        let app = apps.for_window(&window.class);
        let key = match app {
            Some(app) => app.id.clone(),
            None => format!("class:{}", window.class),
        };
        match entries.iter_mut().find(|e| e.key == key) {
            Some(entry) => entry.windows.push(window.clone()),
            None => entries.push(Entry {
                key,
                name: app.map_or_else(|| window.class.clone(), |a| a.name.clone()),
                app: app.cloned(),
                pinned: false,
                windows: vec![window.clone()],
            }),
        }
    }
    entries.iter_mut().for_each(Entry::sort);
    entries
}

/// What `window` alone is an entry of.
pub fn of_window(apps: &Apps, window: &Window) -> Option<Entry> {
    entries(&[], apps, std::slice::from_ref(window)).pop()
}

/// The apps with windows on each ordinary workspace (what is on a special one is left out), by
/// workspace ID: in each, the apps in the order their first windows there opened, each with its windows
/// there, most recently focused first. A hidden window still counts for the workspace it was hidden from.
/// An app's hidden ones are an entry of their own ([`Entry::hidden`]), after that of its others.
pub fn spaces(pins: &[String], apps: &Apps, windows: &[Window]) -> BTreeMap<i64, Vec<Entry>> {
    let mut spaces: BTreeMap<i64, Vec<Entry>> = BTreeMap::new();
    // Hyprland lists windows in the order they opened.
    let shown = windows
        .iter()
        .filter(|w| w.mapped && !w.class.is_empty())
        .map(|w| (w, w.workspace.hidden_from().unwrap_or(w.workspace.id)))
        .filter(|(_, id)| *id > 0);
    for (window, id) in shown {
        let app = apps.for_window(&window.class);
        let key = match app {
            Some(app) => app.id.clone(),
            None => format!("class:{}", window.class),
        };
        let entries = spaces.entry(id).or_default();
        match entries.iter_mut().find(|e| e.key == key) {
            Some(entry) => entry.windows.push(window.clone()),
            None => entries.push(Entry {
                pinned: pins.contains(&key),
                key,
                name: app.map_or_else(|| window.class.clone(), |a| a.name.clone()),
                app: app.cloned(),
                windows: vec![window.clone()],
            }),
        }
    }
    for entries in spaces.values_mut() {
        *entries = std::mem::take(entries)
            .into_iter()
            .flat_map(|mut entry| {
                entry.sort();
                let hidden = entry.windows.split_off(entry.first_hidden());
                let away = Entry {
                    windows: hidden,
                    ..entry.clone()
                };
                [entry, away].into_iter().filter(|e| !e.windows.is_empty())
            })
            .collect();
    }
    spaces
}

/// The pins: the user's file, else the system's, else the default apps.
pub fn load_pins(apps: &Apps) -> Vec<String> {
    let files = std::iter::once(user_file()).chain(system_files());
    for file in files.flatten() {
        if let Ok(text) = fs::read_to_string(&file) {
            return parse(&text);
        }
    }
    default_pins(apps)
}

/// Writes the pins to the user's file.
pub fn save_pins(pins: &[String]) -> io::Result<()> {
    let file = user_file().ok_or_else(|| io::Error::other("no home directory"))?;
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut text = String::from(
        "# The apps pinned in skyarch's Apps menu (and dock): desktop file IDs, in order.\n",
    );
    for pin in pins {
        text.push_str(pin);
        text.push('\n');
    }
    // Replaced in one rename, so a reader never sees half a file.
    let partial = file.with_extension("new");
    fs::write(&partial, text)?;
    fs::rename(partial, file)
}

fn parse(text: &str) -> Vec<String> {
    let mut pins: Vec<String> = Vec::new();
    for line in text.lines().map(str::trim) {
        if !line.is_empty() && !line.starts_with('#') && !pins.iter().any(|p| p == line) {
            pins.push(line.to_owned());
        }
    }
    pins
}

fn default_pins(apps: &Apps) -> Vec<String> {
    let mut pins: Vec<String> = Vec::new();
    for kind in &DEFAULT_KINDS {
        let app = match kind {
            Kind::Default(mime) => apps.default_for(mime),
            Kind::Terminal => apps.terminal(),
        };
        // Apps hidden from menus (a helper that opens folders in a terminal) aren't pinned.
        if let Some(app) = app
            && !app.no_display
            && !pins.contains(&app.id)
        {
            pins.push(app.id.clone());
        }
    }
    pins
}

fn user_file() -> Option<PathBuf> {
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(config.join("skyarch/dock"))
}

fn system_files() -> Vec<Option<PathBuf>> {
    env::var("XDG_CONFIG_DIRS")
        .ok()
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/etc/xdg".into())
        .split(':')
        .filter(|dir| dir.starts_with('/'))
        .map(|dir| Some(PathBuf::from(dir).join("skyarch/dock")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Installed apps for a test, in a directory of its own (tests run at once).
    fn apps(test: &str) -> Apps {
        let dir = std::env::temp_dir().join(format!("skyarch-shelf-{}-{test}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let entry = |id: &str, name: &str, extra: &str| {
            let text =
                format!("[Desktop Entry]\nType=Application\nName={name}\nExec={id}\n{extra}");
            fs::write(dir.join(format!("{id}.desktop")), text).unwrap();
        };
        entry("firefox", "Firefox", "MimeType=x-scheme-handler/https;\n");
        entry("kitty", "kitty", "Categories=System;TerminalEmulator;\n");
        entry("org.gnome.Calculator", "Calculator", "");
        let apps = Apps::load_from([dir.clone()]);
        fs::remove_dir_all(dir).unwrap();
        apps
    }

    fn window(address: u64, class: &str, focus: i64) -> Window {
        on(1, address, class, focus)
    }

    fn on(workspace: i64, address: u64, class: &str, focus: i64) -> Window {
        serde_json::from_value(serde_json::json!({
            "address": format!("{address:#x}"), "mapped": true, "hidden": false,
            "at": [0, 0], "size": [100, 100],
            "workspace": { "id": workspace, "name": workspace.to_string() },
            "floating": false, "monitor": 0, "class": class, "title": class,
            "initialClass": class, "initialTitle": class, "pid": 1, "xwayland": false,
            "fullscreen": 0, "focusHistoryID": focus,
        }))
        .unwrap()
    }

    /// On a special workspace, which Hyprland gives no ID.
    fn named(workspace: &str, address: u64, class: &str, focus: i64) -> Window {
        let mut window = on(0, address, class, focus);
        window.workspace.name = workspace.into();
        window
    }

    #[test]
    fn hidden_windows_stay_on_their_workspace_as_an_entry_of_their_own() {
        let apps = apps("hidden");
        let windows = [
            named("special:hidden-2-1", 1, "kitty", 0),
            on(2, 2, "firefox", 4),
            on(2, 3, "kitty", 1),
            on(2, 4, "kitty", 2),
            named("special:hidden-2-5", 5, "kitty", 3),
            named("special:hidden-7-6", 6, "firefox", 5),
        ];
        let spaces = spaces(&[], &apps, &windows);
        assert_eq!(spaces.keys().copied().collect::<Vec<_>>(), [2, 7]);
        let said: Vec<_> = spaces[&2]
            .iter()
            .map(|e| (e.key.as_str(), e.hidden(), e.windows.len()))
            .collect();
        assert_eq!(
            said,
            [
                ("kitty.desktop", false, 2),
                ("kitty.desktop", true, 2),
                ("firefox.desktop", false, 1)
            ]
        );
        // The hidden one had the focus last; it hasn't got it.
        let (shown, away) = (&spaces[&2][0], &spaces[&2][1]);
        assert!(!shown.focused() && !away.focused());
        assert_eq!(shown.next_window().unwrap().address.0, 3);
        assert_eq!(away.next_window().unwrap().address.0, 1);
        // Workspace 7 has nothing else.
        assert!(spaces[&7][0].hidden());
    }

    #[test]
    fn the_dock_goes_to_a_hidden_window_when_no_other_is_left() {
        let apps = apps("dock-hidden");
        let next = |windows: &[Window]| {
            let kitty = entries(&[], &apps, windows).remove(0);
            assert!(kitty.windows.len() < 2 || !kitty.hidden());
            kitty.next_window().unwrap().address.0
        };
        let away = || named("special:hidden-1-1", 1, "kitty", 1);
        assert_eq!(next(&[away()]), 1);
        assert_eq!(next(&[away(), window(2, "kitty", 0)]), 1);
        assert_eq!(next(&[away(), window(2, "kitty", 2)]), 2);
        let both = [away(), window(2, "kitty", 0), window(3, "kitty", 2)];
        assert_eq!(next(&both), 3);
    }

    #[test]
    fn pins_first_then_running_apps() {
        let apps = apps("pins");
        assert_eq!(default_pins(&apps), ["firefox.desktop", "kitty.desktop"]);
        let pins = parse("# mine\nkitty.desktop\nnot-installed.desktop\nkitty.desktop\n");
        assert_eq!(pins, ["kitty.desktop", "not-installed.desktop"]);
        let windows = [
            window(1, "org.gnome.Calculator", 2),
            window(2, "kitty", 1),
            window(3, "kitty", 0),
            window(4, "Mystery", 3),
        ];
        let entries = entries(&pins, &apps, &windows);
        let keys: Vec<&str> = entries.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "kitty.desktop",
                "org.gnome.Calculator.desktop",
                "class:Mystery"
            ]
        );
        assert!(entries[0].pinned && !entries[1].pinned);
        assert_eq!(entries[2].name, "Mystery");
        assert!(entries[0].focused() && !entries[1].focused());
    }

    #[test]
    fn clicks_go_round_an_apps_windows() {
        let apps = apps("clicks");
        let pins = vec!["kitty.desktop".to_owned()];
        let focused = [
            window(2, "kitty", 0),
            window(3, "kitty", 1),
            window(4, "kitty", 4),
        ];
        let kitty = &entries(&pins, &apps, &focused)[0];
        assert_eq!(kitty.next_window().unwrap().address.0, 4);
        let elsewhere = [window(2, "kitty", 3), window(3, "kitty", 1)];
        let kitty = &entries(&pins, &apps, &elsewhere)[0];
        assert_eq!(kitty.next_window().unwrap().address.0, 3);
        assert!(entries(&pins, &apps, &[])[0].next_window().is_none());
    }

    #[test]
    fn workspaces_hold_their_own_apps() {
        let apps = apps("spaces");
        let pins = vec!["kitty.desktop".to_owned()];
        let windows = [
            on(2, 1, "firefox", 3),
            on(1, 2, "kitty", 2),
            on(2, 3, "kitty", 0),
            on(2, 4, "kitty", 1),
            on(-99, 5, "Mystery", 4),
            named("special:magic", 6, "Mystery", 5),
        ];
        let spaces = spaces(&pins, &apps, &windows);
        assert_eq!(spaces.keys().copied().collect::<Vec<_>>(), [1, 2]);
        let two: Vec<&str> = spaces[&2].iter().map(|e| e.key.as_str()).collect();
        assert_eq!(two, ["firefox.desktop", "kitty.desktop"]);
        let kitty = &spaces[&2][1];
        assert!(kitty.pinned && kitty.focused());
        assert_eq!(kitty.windows.len(), 2);
        assert_eq!(kitty.next_window().unwrap().address.0, 4);
        assert_eq!(spaces[&1][0].windows[0].address.0, 2);
    }
}
