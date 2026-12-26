//! The installed apps: which there are, of which kind, which run, and which are the defaults.

use skyarch_apps::{App, Apps};

use super::{Line, Provider, World, has_phrase};

/// Kinds of default app, by the MIME type their app opens: what the model is told in every
/// prompt ("web browser Firefox"), and what a lookup marks as a default.
pub const DEFAULT_KINDS: [(&str, &str); 7] = [
    ("web browser", "x-scheme-handler/https"),
    ("file manager", "inode/directory"),
    ("text editor", "text/plain"),
    ("email", "x-scheme-handler/mailto"),
    ("image viewer", "image/png"),
    ("video player", "video/mp4"),
    ("PDF viewer", "application/pdf"),
];

/// Words of a request that ask for a kind of app, and the desktop entry category of that kind.
/// A plural ("editors") matches too.
const KINDS: [(&str, &str); 18] = [
    ("browser", "WebBrowser"),
    ("editor", "TextEditor"),
    ("ide", "IDE"),
    ("terminal", "TerminalEmulator"),
    ("email", "Email"),
    ("mail", "Email"),
    ("calendar", "Calendar"),
    ("music", "Audio"),
    ("player", "Player"),
    ("video", "Video"),
    ("photo", "Graphics"),
    ("image", "Graphics"),
    ("file manager", "FileManager"),
    ("files", "FileManager"),
    ("office", "Office"),
    ("spreadsheet", "Spreadsheet"),
    ("chat", "Chat"),
    ("game", "Game"),
];

#[derive(Debug)]
pub struct AppsProvider;

impl Provider for AppsProvider {
    fn name(&self) -> &'static str {
        "apps"
    }

    fn about(&self) -> &'static str {
        "installed apps by name or kind, which are running and which are defaults"
    }

    fn inject(&self, world: &World<'_>, words: &[String]) -> Vec<Line> {
        let mut lines = Vec::new();
        let mut seen = Vec::new();
        for (word, category) in KINDS {
            let named = has_phrase(words, word) || has_phrase(words, &format!("{word}s"));
            if !named || seen.contains(&category) {
                continue;
            }
            seen.push(category);
            let mut names: Vec<String> = of_category(world.apps, category)
                .map(|app| format!("{}{}", app.name, running(world, app)))
                .collect();
            names.sort();
            if !names.is_empty() {
                lines.push(Line::new(
                    self.name(),
                    format!("Installed apps for {word}: {}", names.join(", ")),
                ));
            }
        }
        lines
    }

    fn lookup(&self, world: &World<'_>, query: &str) -> Vec<Line> {
        let found: Vec<&App> = if query.is_empty() {
            world.apps.all().iter().filter(|a| !a.no_display).collect()
        } else {
            world
                .apps
                .matches(query)
                .into_iter()
                .filter(|a| !a.no_display)
                .collect()
        };
        found
            .into_iter()
            .map(|app| Line::new(self.name(), describe(world, app)))
            .collect()
    }
}

/// The visible apps of a category, in name order.
fn of_category<'a>(apps: &'a Apps, category: &'a str) -> impl Iterator<Item = &'a App> {
    apps.all()
        .iter()
        .filter(move |a| !a.no_display && a.categories.iter().any(|c| c == category))
}

/// " (running)" if a window of `app` is open.
fn running(world: &World<'_>, app: &App) -> &'static str {
    let classes = app.window_classes();
    if world
        .windows
        .iter()
        .any(|w| classes.contains(&w.class.to_lowercase()))
    {
        " (running)"
    } else {
        ""
    }
}

/// "Firefox, web browser (running; default web browser)".
fn describe(world: &World<'_>, app: &App) -> String {
    let mut text = app.name.clone();
    if let Some(kind) = &app.generic_name {
        text += &format!(", {}", kind.to_lowercase());
    }
    let mut notes = Vec::new();
    if !running(world, app).is_empty() {
        notes.push("running".to_owned());
    }
    for (kind, mime) in DEFAULT_KINDS {
        if world.apps.default_for(mime).is_some_and(|d| d.id == app.id) {
            notes.push(format!("default {kind}"));
        }
    }
    if world.apps.terminal().is_some_and(|t| t.id == app.id) {
        notes.push("default terminal".into());
    }
    if let Some(usage) = world.apps.usage().get(&app.id) {
        notes.push(format!(
            "last used {}",
            skyarch_files::human_age(usage.last_used(), world.now)
        ));
    }
    if !notes.is_empty() {
        text += &format!(" ({})", notes.join("; "));
    }
    text
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::SystemTime;

    use super::*;
    use crate::context::words;

    /// Three apps, from desktop entries written to a scratch directory (removed when done).
    fn apps() -> Apps {
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        let call = CALLS.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "skyarchd-context-apps-{}-{call}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let entry = |id: &str, name: &str, generic: &str, categories: &str| {
            fs::write(
                dir.join(format!("{id}.desktop")),
                format!(
                    "[Desktop Entry]\nType=Application\nName={name}\nGenericName={generic}\n\
                     Exec=sh\nCategories={categories}\n"
                ),
            )
            .unwrap();
        };
        entry(
            "org.gnome.TextEditor",
            "Text Editor",
            "Text Editor",
            "Utility;TextEditor;",
        );
        entry(
            "dev.zed.Zed",
            "Zed",
            "Text Editor",
            "Development;IDE;TextEditor;",
        );
        entry("firefox", "Firefox", "Web Browser", "Network;WebBrowser;");
        let apps = Apps::load_from([dir.clone()]);
        fs::remove_dir_all(&dir).unwrap();
        apps
    }

    fn world<'a>(apps: &'a Apps, windows: &'a [skyarch_hypr::Window]) -> World<'a> {
        World {
            apps,
            windows,
            workspace: 1,
            hyprland: None,
            settings: None,
            chats: &[],
            request: None,
            now: SystemTime::UNIX_EPOCH,
        }
    }

    #[test]
    fn a_kind_in_the_request_brings_its_apps() {
        let apps = apps();
        let world = world(&apps, &[]);
        let lines = AppsProvider.inject(&world, &words("open my editor"));
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Installed apps for editor: Text Editor, Zed");
        let plural = AppsProvider.inject(&world, &words("which editors do I have?"));
        assert_eq!(plural, lines);
        assert!(
            AppsProvider
                .inject(&world, &words("open the reply"))
                .is_empty()
        );
    }

    #[test]
    fn a_lookup_says_what_each_app_is() {
        let apps = apps();
        let world = world(&apps, &[]);
        let lines = AppsProvider.lookup(&world, "zed");
        assert_eq!(lines[0].text, "Zed, text editor");
        assert_eq!(AppsProvider.lookup(&world, "").len(), 3);
    }
}
