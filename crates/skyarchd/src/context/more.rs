//! Smaller sources: what the user wrote about themselves, the installed packages, and the key
//! bindings.

use std::fs;
use std::path::{Path, PathBuf};

use skyarch_hypr::Bind;
use skyarch_system::super_key;

use super::{Line, Provider, World, words};

/// How much of `about.md` is in every prompt; the rest is looked up.
const ABOUT_ALWAYS: usize = 300;

/// `~/.config/skyarch/about.md`: what the user wants the agent to know about them ("I'm Anna; I
/// write in French; my editor is Zed"). The beginning is in every prompt.
#[derive(Debug)]
pub struct About;

fn about_text() -> Option<String> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| skyarch_files::home().map(|h| h.join(".config")))?;
    let text = fs::read_to_string(config.join("skyarch/about.md")).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The first `max` characters, cut at a word, and whether there is more.
fn beginning(text: &str, max: usize) -> (String, bool) {
    if text.chars().count() <= max {
        return (text.to_owned(), false);
    }
    let cut: String = text.chars().take(max).collect();
    let cut = cut
        .rsplit_once(char::is_whitespace)
        .map_or(cut.as_str(), |(a, _)| a);
    (cut.to_owned(), true)
}

impl Provider for About {
    fn name(&self) -> &'static str {
        "about"
    }

    fn about(&self) -> &'static str {
        "what the user wrote about themselves"
    }

    fn status(&self, _world: &World<'_>) -> Option<Line> {
        let text = about_text()?;
        let (start, more) = beginning(&text.replace('\n', " "), ABOUT_ALWAYS);
        let more = if more { " (more: lookup about)" } else { "" };
        let mut line = Line::new(self.name(), format!("About the user: {start}{more}"));
        line.sensitive = true;
        Some(line)
    }

    fn lookup(&self, _world: &World<'_>, _query: &str) -> Vec<Line> {
        about_text()
            .map(|text| {
                text.lines()
                    .filter(|l| !l.trim().is_empty())
                    .map(|l| {
                        let mut line = Line::new(self.name(), l);
                        line.sensitive = true;
                        line
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn max_lines(&self) -> usize {
        30
    }
}

/// The installed packages, from pacman's local database.
#[derive(Debug)]
pub struct Packages;

/// A package: name, version and description, from its `desc` file.
fn package(desc: &str) -> Option<(String, String, String)> {
    let mut fields = std::collections::HashMap::new();
    let mut lines = desc.lines();
    while let Some(line) = lines.next() {
        if let Some(key) = line.strip_prefix('%').and_then(|l| l.strip_suffix('%')) {
            fields.insert(key, lines.next().unwrap_or("").to_owned());
        }
    }
    Some((
        fields.remove("NAME")?,
        fields.remove("VERSION").unwrap_or_default(),
        fields.remove("DESC").unwrap_or_default(),
    ))
}

fn packages(db: &Path, query: &[String]) -> Vec<(String, String, String)> {
    let Ok(entries) = fs::read_dir(db) else {
        return Vec::new();
    };
    let mut found: Vec<(String, String, String)> = entries
        .flatten()
        .filter_map(|e| package(&fs::read_to_string(e.path().join("desc")).ok()?))
        .filter(|(name, _, desc)| {
            let text = format!("{name} {desc}").to_lowercase();
            query.iter().all(|q| text.contains(q.as_str()))
        })
        .collect();
    // Exact names first, then by name.
    found.sort_by(|a, b| {
        let exact = |p: &(String, String, String)| !query.contains(&p.0);
        exact(a).cmp(&exact(b)).then_with(|| a.0.cmp(&b.0))
    });
    found
}

impl Provider for Packages {
    fn name(&self) -> &'static str {
        "packages"
    }

    fn about(&self) -> &'static str {
        "installed software packages (pacman), by name or description"
    }

    fn lookup(&self, _world: &World<'_>, query: &str) -> Vec<Line> {
        packages(Path::new("/var/lib/pacman/local"), &words(query))
            .into_iter()
            .map(|(name, version, desc)| {
                Line::new(self.name(), format!("{name} {version}: {desc}"))
            })
            .collect()
    }
}

/// The compositor's key bindings.
#[derive(Debug)]
pub struct Keys;

impl Provider for Keys {
    fn name(&self) -> &'static str {
        "keys"
    }

    fn about(&self) -> &'static str {
        "the desktop's keyboard shortcuts"
    }

    /// "What's the shortcut to stop the agent?" brings the bindings that match the most words.
    fn inject(&self, world: &World<'_>, words: &[String]) -> Vec<Line> {
        if !words.iter().any(|w| ASKING.contains(&w.as_str())) {
            return Vec::new();
        }
        let lines = self.bindings(world);
        let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        let best = best_bindings(&texts, words);
        if best.is_empty() {
            return Vec::new();
        }
        vec![Line::new(
            self.name(),
            format!("Shortcuts: {}", best.join("; ")),
        )]
    }

    fn lookup(&self, world: &World<'_>, query: &str) -> Vec<Line> {
        let query = words(query);
        let lines = self.bindings(world);
        if lines.is_empty() {
            return vec![Line::new(self.name(), "the shortcuts can't be read")];
        }
        lines
            .into_iter()
            .filter(|l| {
                let text = l.text.to_lowercase();
                query.iter().all(|q| text.contains(q.as_str()))
            })
            .collect()
    }
}

impl Keys {
    /// Every binding of the default submap, in words: "Super+C: close".
    fn bindings(&self, world: &World<'_>) -> Vec<Line> {
        let Some(binds) = world.hyprland.and_then(|h| h.binds().ok()) else {
            return Vec::new();
        };
        binds
            .iter()
            .filter(|b| b.submap.is_empty())
            .filter_map(|b| Some((b, held(b)?)))
            .map(|(b, keys)| {
                let what = if b.description.is_empty() {
                    action(&b.dispatcher, &b.arg)
                } else {
                    b.description.clone()
                };
                Line::new(self.name(), format!("{keys}: {what}"))
            })
            .collect()
    }
}

/// What is pressed for a binding, as people of this computer say it (`Command+C` on a Mac). None for one of the mouse that has no description: those
/// tell the shell what is pressed, or turn the wheel.
fn held(bind: &Bind) -> Option<String> {
    let button = match bind.key.as_str() {
        key if !key.starts_with("mouse") => return Some(bind.combo(super_key::word())),
        _ if bind.description.is_empty() => return None,
        "mouse:272" => "left",
        "mouse:273" => "right",
        "mouse:274" => "middle",
        _ => return None,
    };
    let dragged = Bind {
        key: format!("drag with the {button} mouse button"),
        ..bind.clone()
    };
    Some(dragged.combo(super_key::word()))
}

/// Words that ask for a shortcut.
const ASKING: [&str; 5] = [
    "shortcut",
    "shortcuts",
    "keybinding",
    "keybindings",
    "hotkey",
];

/// Words of a question about a shortcut that say nothing about which.
const FILLER: [&str; 26] = [
    "what",
    "whats",
    "s",
    "is",
    "the",
    "to",
    "a",
    "an",
    "for",
    "shortcut",
    "shortcuts",
    "keybinding",
    "keybindings",
    "hotkey",
    "key",
    "keys",
    "how",
    "do",
    "i",
    "which",
    "keyboard",
    "my",
    "can",
    "there",
    "use",
    "press",
];

/// Words people say for what a binding's description calls something else.
const SAID_AS: [(&str, &str); 2] = [("launcher", "apps"), ("kill", "stop")];

/// The bindings that match the most of the request's words, at most four. A word matches by its
/// stem ("opens" matches "Open the Apps menu").
fn best_bindings<'a>(bindings: &[&'a str], words: &[String]) -> Vec<&'a str> {
    let wanted: Vec<&str> = words
        .iter()
        .map(String::as_str)
        .filter(|w| !FILLER.contains(w))
        .map(|w| {
            SAID_AS
                .iter()
                .find(|(said, _)| *said == w)
                .map_or(w, |(_, meant)| meant)
        })
        .map(|w| {
            if w.len() > 3 {
                w.trim_end_matches('s')
            } else {
                w
            }
        })
        .collect();
    let scored: Vec<(usize, &str)> = bindings
        .iter()
        .map(|b| {
            let text = b.to_lowercase();
            let description = text.split_once(": ").map_or(text.as_str(), |(_, d)| d);
            let matched = wanted
                .iter()
                .filter(|w| {
                    description
                        .split(|c: char| !c.is_alphanumeric())
                        .any(|d| d.starts_with(*w))
                })
                .count();
            (matched, *b)
        })
        .collect();
    let best = scored.iter().map(|(m, _)| *m).max().unwrap_or(0);
    if best == 0 {
        return Vec::new();
    }
    scored
        .into_iter()
        .filter(|(m, _)| *m == best)
        .map(|(_, b)| b)
        .take(4)
        .collect()
}

/// What a binding without a description does, as well as its dispatcher says. A Lua config's
/// dispatchers read `HL.Dispatcher(exec_cmd)` with a handle for an argument, which means nothing
/// to the model: only the dispatcher's name is kept.
fn action(dispatcher: &str, arg: &str) -> String {
    match dispatcher
        .strip_prefix("HL.Dispatcher(")
        .and_then(|d| d.strip_suffix(')'))
    {
        Some("exec_cmd") => "runs a command".into(),
        Some(name) => name.replace('_', " "),
        None => format!("{dispatcher} {arg}").trim().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortcut_question_finds_the_binding_it_names() {
        let binds = [
            "Super+Ctrl+BackSpace: Stop the agent (kill switch)",
            "Super+space: Show or hide the conversation with the agent",
            "Super+a: Open the Apps menu",
            "Super+y: Approve the agent's waiting action",
            "Super+C: Close the window",
            "Super+drag with the left mouse button: Move the window to where it is dropped",
            "Super+drag with the right mouse button: Resize the window",
        ];
        let ask = |text: &str| best_bindings(&binds, &words(text));
        assert_eq!(ask("what is the shortcut to stop the agent?"), [binds[0]]);
        assert_eq!(ask("which shortcut opens the launcher"), [binds[2]]);
        assert_eq!(ask("keyboard shortcut to close a window"), [binds[4]]);
        assert!(ask("what is the shortcut for coffee").is_empty());
        assert_eq!(ask("shortcut to move a window"), [binds[5]]);
        assert_eq!(ask("is there a shortcut to resize windows"), [binds[6]]);
    }

    #[test]
    fn a_binding_of_the_mouse_is_said_as_a_drag() {
        let bind = |key: &str, description: &str| Bind {
            modmask: 64,
            key: key.into(),
            keycode: 0,
            description: description.into(),
            dispatcher: String::new(),
            arg: String::new(),
            submap: String::new(),
            non_consuming: false,
            release: false,
        };
        let said = |key, description| held(&bind(key, description));
        super_key::as_on_mac(true);
        assert_eq!(said("C", "").as_deref(), Some("Command+C"));
        super_key::as_on_mac(false);
        assert_eq!(said("C", "").as_deref(), Some("Super+C"));
        assert_eq!(
            said("mouse:273", "Resize the window").as_deref(),
            Some("Super+drag with the right mouse button")
        );
        assert_eq!(said("mouse:272", ""), None);
        assert_eq!(said("mouse_down", ""), None);
    }

    #[test]
    fn a_binding_without_description_says_its_dispatcher() {
        assert_eq!(action("HL.Dispatcher(exec_cmd)", "6"), "runs a command");
        assert_eq!(action("HL.Dispatcher(close)", "9"), "close");
        assert_eq!(action("workspace", "3"), "workspace 3");
    }

    #[test]
    fn the_beginning_is_cut_at_a_word() {
        assert_eq!(beginning("short", 10), ("short".into(), false));
        assert_eq!(
            beginning("I write in French and use Zed", 12),
            ("I write in".into(), true)
        );
    }

    #[test]
    fn reads_pacmans_database() {
        let db = std::env::temp_dir().join(format!("skyarchd-pacman-{}", std::process::id()));
        let add = |dir: &str, name: &str, version: &str, desc: &str| {
            let path = db.join(dir);
            fs::create_dir_all(&path).unwrap();
            fs::write(
                path.join("desc"),
                format!(
                    "%NAME%\n{name}\n\n%VERSION%\n{version}\n\n%DESC%\n{desc}\n\n%ARCH%\nx86_64\n"
                ),
            )
            .unwrap();
        };
        add(
            "ffmpeg-2:8.0-1",
            "ffmpeg",
            "2:8.0-1",
            "Complete solution to record, convert and stream audio and video",
        );
        add(
            "ffmpegthumbnailer-2.2.3-1",
            "ffmpegthumbnailer",
            "2.2.3-1",
            "Lightweight video thumbnailer",
        );
        add(
            "kitty-0.45.0-1",
            "kitty",
            "0.45.0-1",
            "A modern, hackable, featureful, OpenGL-based terminal emulator",
        );
        let found = packages(&db, &words("ffmpeg"));
        let names: Vec<&str> = found.iter().map(|p| p.0.as_str()).collect();
        assert_eq!(names, ["ffmpeg", "ffmpegthumbnailer"]);
        assert_eq!(found[0].1, "2:8.0-1");
        assert_eq!(packages(&db, &words("terminal")).len(), 1);
        let _ = fs::remove_dir_all(&db);
    }
}
