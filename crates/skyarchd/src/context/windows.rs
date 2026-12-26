//! Windows on the other workspaces, and the hidden ones: the prompt shows only what is on the workspace
//! the user is on.

use std::collections::BTreeMap;

use skyarch_hypr::Window;

use super::{Line, Provider, World, has_phrase, words};

#[derive(Debug)]
pub struct Windows;

impl Provider for Windows {
    fn name(&self) -> &'static str {
        "windows"
    }

    fn about(&self) -> &'static str {
        "open windows on every workspace, with their titles"
    }

    /// "Other workspaces: 2: Firefox; 3: kitty, Files", when they have windows.
    fn status(&self, world: &World<'_>) -> Option<Line> {
        let mut by_workspace: BTreeMap<i64, Vec<String>> = BTreeMap::new();
        for w in elsewhere(world) {
            let names = by_workspace.entry(place(w)).or_default();
            let mut name = app_name(world, w);
            if hidden(w) {
                name += " (hidden)";
            }
            if !names.contains(&name) {
                names.push(name);
            }
        }
        if by_workspace.is_empty() {
            return None;
        }
        let list: Vec<String> = by_workspace
            .iter()
            .map(|(id, names)| format!("{id}: {}", names.join(", ")))
            .collect();
        Some(Line::new(
            self.name(),
            format!("Other workspaces: {}", list.join("; ")),
        ))
    }

    /// A window elsewhere of an app the request names: "Firefox is open on workspace 2: …".
    fn inject(&self, world: &World<'_>, words: &[String]) -> Vec<Line> {
        elsewhere(world)
            .filter(|w| has_phrase(words, &app_name(world, w).to_lowercase()))
            .map(|w| {
                Line::new(
                    self.name(),
                    format!("Open on workspace {}", describe(world, w)),
                )
            })
            .collect()
    }

    fn lookup(&self, world: &World<'_>, query: &str) -> Vec<Line> {
        let query = words(query);
        let mut found: Vec<&Window> = world
            .windows
            .iter()
            .filter(|w| w.mapped && place(w) > 0)
            // Parts of words count: "wiki" finds "ArchWiki".
            .filter(|w| {
                let text = format!("{} {} {}", app_name(world, w), w.class, w.title).to_lowercase();
                query.iter().all(|q| text.contains(q.as_str()))
            })
            .collect();
        found.sort_by_key(|w| (place(w), w.focus_history_id));
        found
            .into_iter()
            .map(|w| Line::new(self.name(), format!("Workspace {}", describe(world, w))))
            .collect()
    }
}

/// The number of the window's workspace, or of the one it was hidden from.
fn place(window: &Window) -> i64 {
    let workspace = &window.workspace;
    workspace.hidden_from().unwrap_or(workspace.id)
}

fn hidden(window: &Window) -> bool {
    window.workspace.hidden_from().is_some()
}

/// The windows on ordinary workspaces other than the user's, and the hidden ones of any.
fn elsewhere<'a>(world: &'a World<'_>) -> impl Iterator<Item = &'a Window> {
    world
        .windows
        .iter()
        .filter(|w| w.mapped && place(w) > 0 && w.workspace.id != world.workspace)
}

/// The window's app, by its name if it is installed, else its class.
fn app_name(world: &World<'_>, window: &Window) -> String {
    world
        .apps
        .for_window(&window.class)
        .map(|a| a.name.clone())
        .unwrap_or_else(|| window.class.clone())
}

/// "2: Firefox “Hyprland - ArchWiki — Mozilla Firefox”", or "2 (hidden): Firefox …" for a hidden one.
fn describe(world: &World<'_>, window: &Window) -> String {
    format!(
        "{}{}: {} “{}”",
        place(window),
        match window {
            w if hidden(w) => " (hidden)",
            w if w.fullscreen > 0 => " (maximized)",
            w if w.floating => " (floating)",
            _ => "",
        },
        app_name(world, window),
        window.title
    )
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use skyarch_apps::Apps;

    use super::*;

    fn window(workspace: i64, class: &str, title: &str) -> Window {
        serde_json::from_value(serde_json::json!({
            "address": "0x1",
            "mapped": true,
            "hidden": false,
            "at": [0, 0],
            "size": [100, 100],
            "workspace": { "id": workspace, "name": workspace.to_string() },
            "floating": false,
            "monitor": 0,
            "class": class,
            "title": title,
            "initialClass": class,
            "initialTitle": title,
            "pid": 1,
            "xwayland": false,
            "pinned": false,
            "fullscreen": 0,
            "fullscreenClient": 0,
            "grouped": [],
            "tags": [],
            "swallowing": "0x0",
            "focusHistoryID": 0,
            "inhibitingIdle": false,
        }))
        .unwrap()
    }

    #[test]
    fn other_workspaces_in_brief_and_by_name() {
        let apps = Apps::default();
        let windows = [
            window(1, "kitty", "~"),
            window(2, "firefox", "BBC News — Mozilla Firefox"),
            window(2, "firefox", "ArchWiki — Mozilla Firefox"),
            window(3, "kitty", "htop"),
            window(-98, "kitty", "scratchpad"),
        ];
        let world = World {
            apps: &apps,
            windows: &windows,
            workspace: 1,
            hyprland: None,
            settings: None,
            chats: &[],
            request: None,
            now: SystemTime::UNIX_EPOCH,
        };
        assert_eq!(
            Windows.status(&world).unwrap().text,
            "Other workspaces: 2: firefox; 3: kitty"
        );
        let injected = Windows.inject(&world, &words("switch to firefox"));
        assert_eq!(injected.len(), 2);
        assert_eq!(
            injected[0].text,
            "Open on workspace 2: firefox “BBC News — Mozilla Firefox”"
        );
        assert!(Windows.inject(&world, &words("open kitty")).len() == 1);
        let found = Windows.lookup(&world, "wiki");
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].text,
            "Workspace 2: firefox “ArchWiki — Mozilla Firefox”"
        );
        assert_eq!(Windows.lookup(&world, "").len(), 4);

        // A hidden one is told of too, also on the user's workspace.
        let mut away = window(0, "mpv", "Film");
        away.workspace.name = "special:hidden-1-18000004".into();
        let windows = [window(1, "kitty", "~"), away];
        let world = World {
            windows: &windows,
            ..world
        };
        let status = Windows.status(&world).unwrap().text;
        assert_eq!(status, "Other workspaces: 1: mpv (hidden)");
        let injected = Windows.inject(&world, &words("where is mpv"));
        assert_eq!(injected[0].text, "Open on workspace 1 (hidden): mpv “Film”");
    }
}
