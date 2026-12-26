//! Installed applications: desktop entries, and finding an app by name or kind.
//!
//! Applications announce themselves with desktop entries (`.desktop` files) in the
//! `applications/` directory of each XDG data directory, as the freedesktop.org Desktop Entry
//! Specification describes. This crate reads them and answers "which app is `terminal`?" or
//! "which app is `firefox`?". Launching is the compositor's job (see `skyarch-hypr`).
//!
//! The user's default applications ("which app opens web links?") come from `mimeapps.list`
//! files, as the freedesktop.org MIME Applications Associations specification describes: see
//! [`Apps::default_for`]. The default terminal comes from `xdg-terminals.list` files, as the
//! proposed XDG Default Terminal Execution Specification (xdg-terminal-exec) describes: see
//! [`Apps::terminal`].
//!
//! Search is strict by default: names, kinds and keywords, whole or as they start, so that the
//! agent opens what was said. Search fields that show what they found before anything opens
//! (the Apps menu, the card's suggestions) also take loose matches, such as `vsc` for "Visual
//! Studio Code": see [`Apps::fuzzy_search`] and [`fuzzy`].

pub mod coding;
pub mod fuzzy;
pub mod kinds;
pub mod programs;
pub mod temporary;
pub mod types;
pub mod usage;

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// The desktop file ID of skyarch's link opener. It stands before the person's browser in their
/// `mimeapps.list` ([`types::open_links_here`]) and hands each link on to it, so it is never told as
/// the default app itself: see [`Apps::default_for`].
pub const LINK_OPENER: &str = "ai.skyarch.Links.desktop";
/// The program it runs.
const LINK_PROGRAM: &str = "skyarch-open-link";

/// An application from a desktop entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    /// The desktop file ID, for example `kitty.desktop` or `org.gnome.Nautilus.desktop`.
    pub id: String,
    /// Where the entry was read from.
    pub path: PathBuf,
    /// The display name.
    pub name: String,
    /// A generic name, for example "Web Browser".
    pub generic_name: Option<String>,
    /// The command line, with field codes (`%u` and so on) removed.
    pub exec: String,
    /// The command line as the entry has it, field codes and all: see [`App::command_for`].
    pub exec_template: String,
    /// The MIME types it opens, for example `text/html` or `x-scheme-handler/https`.
    pub mime_types: Vec<String>,
    /// Categories, for example `TerminalEmulator` or `WebBrowser`.
    pub categories: Vec<String>,
    /// Search keywords.
    pub keywords: Vec<String>,
    /// The window class the app's windows carry, if the entry says.
    pub startup_wm_class: Option<String>,
    /// The icon: a name in the icon theme, or an absolute path.
    pub icon: Option<String>,
    /// Hidden from menus (`NoDisplay=true`), but still launchable.
    pub no_display: bool,
    /// Runs in a terminal (`Terminal=true`).
    pub terminal: bool,
    /// The command line of its action `new-window`, field codes and all, if it has one.
    pub new_window: Option<String>,
    /// It says that it has one window and no more (`SingleMainWindow=true`).
    pub one_window: bool,
}

impl App {
    /// The command line that opens `target` (a URL or an absolute path) in this app: the entry's
    /// `%u`, `%U`, `%f` or `%F` becomes `target`, quoted for the shell the compositor runs the
    /// command with; other field codes are dropped. An entry with none of them gets `target`
    /// after its command.
    pub fn command_for(&self, target: &str) -> String {
        let quoted = format!("'{}'", target.replace('\'', r"'\''"));
        let mut placed = false;
        let mut words = Vec::new();
        for word in self.exec_template.split_whitespace() {
            match word {
                "%u" | "%U" | "%f" | "%F" if !placed => {
                    words.push(quoted.clone());
                    placed = true;
                }
                _ => {
                    let stripped = strip_field_codes(word);
                    if !stripped.is_empty() {
                        words.push(stripped);
                    }
                }
            }
        }
        if !placed {
            words.push(quoted);
        }
        words.join(" ")
    }

    /// The command that opens `target` in this app as arguments, for a start without a shell: as
    /// [`App::command_for`], with `flags` right before the target.
    pub fn arguments_for(&self, target: &str, flags: &[&str]) -> Vec<String> {
        arguments(&self.exec_template, target, flags)
    }

    /// The same for its action `new-window`, if that takes a target, or ends with the option `--new-window`
    /// where the app takes one: they go together (Text Editor, GNOME Web).
    pub fn new_window_for(&self, target: &str) -> Option<Vec<String>> {
        let template = self.new_window.as_deref()?;
        let takes = |template: &str| {
            let words = words(template);
            words.iter().any(|word| TARGETS.contains(&word.as_str()))
        };
        let an_option = words(template).last().is_some_and(|w| w == "--new-window");
        (takes(template) || an_option && takes(&self.exec_template))
            .then(|| arguments(template, target, &[]))
    }

    /// The command line that opens another window of it where it runs already: that of its action
    /// `new-window`, or the one that starts it.
    pub fn another_window(&self) -> String {
        (self.new_window.as_deref())
            .map(strip_field_codes)
            .filter(|command| !command.is_empty())
            .unwrap_or_else(|| self.exec.clone())
    }

    /// The window classes that are this app's own, of [`App::window_classes`]: not those of a program
    /// that starts others.
    pub fn own_classes(&self) -> Vec<String> {
        const STARTERS: [&str; 8] = [
            "flatpak", "env", "sh", "bash", "python3", "python", "electron", "java",
        ];
        let mut classes = self.window_classes();
        classes.retain(|class| !STARTERS.contains(&class.as_str()));
        classes
    }

    /// How well this app matches `query`, as [`Apps::search`] ranks it (higher is better), or
    /// `None` when it doesn't match.
    pub fn score(&self, query: &str) -> Option<i32> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return None;
        }
        score(self, &query)
    }

    /// [`App::score`], or when that doesn't match, a loose match ([`fuzzy`]) on the name or the
    /// last part of the desktop file ID, ranked under every strict match. For search fields that
    /// show what they found; queries under [`FUZZY_LEAST`] letters match only strictly.
    pub fn fuzzy_score(&self, query: &str) -> Option<i32> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return None;
        }
        score(self, &query).or_else(|| fuzzy_score(self, &query))
    }

    /// Window classes this app's windows are likely to have, lowercase: the entry's
    /// `StartupWMClass`, the desktop file ID without `.desktop`, its last dotted part, and the
    /// executable's name.
    pub fn window_classes(&self) -> Vec<String> {
        let mut classes = Vec::new();
        if let Some(class) = &self.startup_wm_class {
            classes.push(class.to_lowercase());
        }
        let stem = self.id.trim_end_matches(".desktop").to_lowercase();
        if let Some((_, last)) = stem.rsplit_once('.') {
            classes.push(last.to_owned());
        }
        classes.push(stem);
        if let Some(program) = self.exec.split_whitespace().next() {
            let program = program.trim_matches('"');
            let name = Path::new(program)
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase());
            classes.extend(name);
        }
        classes.dedup();
        classes
    }
}

/// The installed applications.
#[derive(Debug, Clone, Default)]
pub struct Apps {
    apps: Vec<App>,
    /// The `[Default Applications]` of each `mimeapps.list`, most important first: MIME type to
    /// desktop file IDs.
    defaults: Vec<HashMap<String, Vec<String>>>,
    /// The terminals the `xdg-terminals.list` files name, most important first, and those they
    /// exclude.
    terminals: Terminals,
    /// How the user uses them: a tiebreak when ranking (see [`usage`]).
    usage: usage::Usage,
}

#[derive(Debug, Clone, Default)]
struct Terminals {
    chosen: Vec<String>,
    excluded: Vec<String>,
}

impl Apps {
    /// Reads the desktop entries from the XDG data directories (`$XDG_DATA_HOME`, then
    /// `$XDG_DATA_DIRS`), and what Flatpak exports, which a session begun before Flatpak was there
    /// has in neither. An entry in an earlier directory hides one with the same ID in a later
    /// one, as the specification says. Hidden entries and entries whose `TryExec` program is
    /// missing are left out; unreadable files are skipped.
    pub fn load() -> Apps {
        let data_dirs = data_dirs();
        let dirs = entry_folders();
        let mut apps = Apps::load_from(dirs.clone());
        // mimeapps.list: the config directories (desktop-specific file first), then the data
        // directories' applications/.
        let config_home = config_home();
        let config_dirs = env::var("XDG_CONFIG_DIRS")
            .ok()
            .filter(|dirs| !dirs.is_empty())
            .unwrap_or_else(|| "/etc/xdg".into());
        let desktops = desktops();
        let mut lists = Vec::new();
        for dir in std::iter::once(config_home.clone())
            .chain(config_dirs.split(':').map(PathBuf::from))
            .chain(dirs)
        {
            for desktop in &desktops {
                lists.push(dir.join(format!("{desktop}-mimeapps.list")));
            }
            lists.push(dir.join("mimeapps.list"));
        }
        apps.defaults = lists
            .iter()
            .filter_map(|path| fs::read_to_string(path).ok())
            .map(|text| default_applications(&text))
            .collect();
        // xdg-terminals.list: the config directories, then the data directories'
        // xdg-terminal-exec/, each desktop-specific file first.
        let mut lists = Vec::new();
        for dir in std::iter::once(config_home)
            .chain(config_dirs.split(':').map(PathBuf::from))
            .chain(
                data_dirs
                    .split(':')
                    .map(|dir| PathBuf::from(dir).join("xdg-terminal-exec")),
            )
        {
            for desktop in &desktops {
                lists.push(dir.join(format!("{desktop}-xdg-terminals.list")));
            }
            lists.push(dir.join("xdg-terminals.list"));
        }
        for text in lists
            .iter()
            .filter_map(|path| fs::read_to_string(path).ok())
        {
            apps.terminals.read(&text);
        }
        apps.usage = usage::Usage::load();
        apps
    }

    /// The same apps, ranked with `usage` instead of the recorded use.
    pub fn with_usage(mut self, usage: usage::Usage) -> Apps {
        self.usage = usage;
        self
    }

    /// How the user uses their apps, as recorded.
    pub fn usage(&self) -> &usage::Usage {
        &self.usage
    }

    /// When `app` was last used, if it ever was (0 if not).
    fn last_used(&self, app: &App) -> u64 {
        self.usage.get(&app.id).map_or(0, |u| u.last_used)
    }

    /// The visible app of `category` used most recently, if any of them was ever used.
    fn recently_used_of(&self, category: &str) -> Option<&App> {
        self.apps
            .iter()
            .filter(|a| !a.no_display && a.categories.iter().any(|c| c == category))
            .filter(|a| self.last_used(a) > 0)
            .max_by_key(|a| self.last_used(a))
    }

    /// Reads the desktop entries from `dirs`, earlier directories first.
    pub fn load_from(dirs: impl IntoIterator<Item = PathBuf>) -> Apps {
        let mut seen: HashMap<String, ()> = HashMap::new();
        let mut apps = Vec::new();
        for dir in dirs {
            let mut files = Vec::new();
            collect_desktop_files(&dir, &mut files);
            files.sort();
            for path in files {
                let Some(id) = desktop_file_id(&dir, &path) else {
                    continue;
                };
                if seen.insert(id.clone(), ()).is_some() {
                    continue;
                }
                let Ok(text) = fs::read_to_string(&path) else {
                    continue;
                };
                if let Some(app) = parse(&id, &path, &text) {
                    apps.push(app);
                }
            }
        }
        Apps {
            apps,
            defaults: Vec::new(),
            terminals: Terminals::default(),
            usage: usage::Usage::default(),
        }
    }

    /// Adds one that has no desktop entry: a program's own, for its own lists.
    pub fn add(&mut self, app: App) {
        self.apps.push(app);
    }

    /// All applications.
    pub fn all(&self) -> &[App] {
        &self.apps
    }

    /// The default terminal: the first terminal emulator (`Categories=TerminalEmulator`) that the
    /// `xdg-terminals.list` files name, else the best match for "terminal" among those they don't
    /// exclude.
    pub fn terminal(&self) -> Option<&App> {
        let emulator = |app: &&App| app.categories.iter().any(|c| c == "TerminalEmulator");
        self.terminals
            .chosen
            .iter()
            .filter_map(|id| self.by_id(id))
            .find(emulator)
            .or_else(|| {
                self.search("terminal")
                    .into_iter()
                    .filter(emulator)
                    .find(|app| !self.terminals.excluded.contains(&app.id))
            })
    }

    /// The application with desktop file ID `id`, such as `firefox.desktop`.
    pub fn by_id(&self, id: &str) -> Option<&App> {
        self.apps.iter().find(|app| app.id == id)
    }

    /// The application a window of class `class` belongs to: the one whose `StartupWMClass` is
    /// the class, else one of whose [`App::window_classes`] it is, apps shown in menus first.
    pub fn for_window(&self, class: &str) -> Option<&App> {
        let class = class.to_lowercase();
        if class.is_empty() {
            return None;
        }
        let declared = |app: &&App| {
            app.startup_wm_class
                .as_ref()
                .is_some_and(|c| c.to_lowercase() == class)
        };
        let likely = |app: &&App| app.window_classes().contains(&class);
        let visible = |app: &&App| !app.no_display;
        let apps = || self.apps.iter();
        apps()
            .filter(visible)
            .find(declared)
            .or_else(|| apps().find(declared))
            .or_else(|| apps().filter(visible).find(likely))
            .or_else(|| apps().find(likely))
    }

    /// Whether an installed terminal emulator runs the program named `name` (`kitty`): a window of
    /// it is a terminal, though it was started with a class of its own.
    pub fn is_terminal_program(&self, name: &str) -> bool {
        self.apps.iter().any(|app| {
            app.categories.iter().any(|c| c == "TerminalEmulator")
                && program(&app.exec) == Some(name)
        })
    }

    /// The applications matching `query`, best first. A query matches the desktop file ID, the
    /// name, the generic name, keywords or categories: `kitty`, `Firefox`, `terminal`, `browser`.
    /// An entry that menus don't show (`NoDisplay`) matches only by its whole ID, name or program,
    /// unless it is a page of the settings app.
    pub fn search(&self, query: &str) -> Vec<&App> {
        self.ranked(query, score)
    }

    /// [`Apps::search`] and then loose matches ([`App::fuzzy_score`]), best first: for search
    /// fields that show what they found, not for choosing an app by itself.
    pub fn fuzzy_search(&self, query: &str) -> Vec<&App> {
        self.ranked(query, |app, query| {
            score(app, query).or_else(|| fuzzy_score(app, query))
        })
    }

    fn ranked(&self, query: &str, score: impl Fn(&App, &str) -> Option<i32>) -> Vec<&App> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        let mut scored: Vec<(i32, &App)> = self
            .apps
            .iter()
            .filter_map(|app| score(app, &query).map(|score| (score, app)))
            .collect();
        // Equal matches: the one used most recently first, then by name.
        scored.sort_by(|(a, app_a), (b, app_b)| {
            b.cmp(a)
                .then_with(|| self.last_used(app_b).cmp(&self.last_used(app_a)))
                .then_with(|| app_a.name.cmp(&app_b.name))
        });
        scored.into_iter().map(|(_, app)| app).collect()
    }

    /// The app that opens for `query`: the first of [`Apps::matches`].
    pub fn find(&self, query: &str) -> Option<&App> {
        self.matches(query).into_iter().next()
    }

    /// The applications `query` may mean, best first: the user's default app when `query` is a
    /// kind that has one ([`Apps::default_kind`]), then the search results.
    pub fn matches(&self, query: &str) -> Vec<&App> {
        let default = self.default_kind(query);
        let rest = self.search(query).into_iter();
        default
            .into_iter()
            .chain(rest.filter(|app| default.is_none_or(|d| d.id != app.id)))
            .collect()
    }

    /// The user's default app for a kind of app said in words: "terminal", "a web browser", "the
    /// file manager", "text editor". In skyarch "the terminal" is the default one, even when
    /// another is named "Terminal".
    pub fn default_kind(&self, query: &str) -> Option<&App> {
        let query = query.trim().to_lowercase();
        let kind = ["the ", "a ", "an ", "my "]
            .iter()
            .find_map(|article| query.strip_prefix(article))
            .unwrap_or(&query)
            .trim();
        // The kind's default, or else the app of its category the user used last.
        let (default, category) = match kind {
            "terminal" | "terminal emulator" | "console" | "shell" => {
                (self.terminal(), "TerminalEmulator")
            }
            "browser" | "web browser" | "internet browser" => {
                (self.default_for("x-scheme-handler/https"), "WebBrowser")
            }
            "file manager" | "files" | "file browser" => {
                (self.default_for("inode/directory"), "FileManager")
            }
            "text editor" | "editor" => (self.default_for("text/plain"), "TextEditor"),
            "email" | "mail" | "email client" | "mail client" => {
                (self.default_for("x-scheme-handler/mailto"), "Email")
            }
            "music player" | "audio player" => (self.default_for("audio/mpeg"), "Audio"),
            "video player" => (self.default_for("video/mp4"), "Video"),
            "calendar" => (None, "Calendar"),
            "ide" | "code editor" => (None, "IDE"),
            _ => return None,
        };
        default
            .filter(|app| !app.no_display)
            .or_else(|| self.recently_used_of(category))
    }

    /// The app called `query`: its desktop file ID or name is `query`, or its name starts with it.
    /// Not an app of that kind ("terminal") or with it in its name.
    pub fn named(&self, query: &str) -> Option<&App> {
        let query = query.trim().to_lowercase();
        self.apps
            .iter()
            .filter_map(|app| score(app, &query).map(|score| (score, app)))
            // Hidden entries lose 20 points in `score`; being hidden doesn't change a name.
            .filter(|(score, app)| score + if app.no_display { 20 } else { 0 } >= 70)
            .max_by(|(a, app_a), (b, app_b)| a.cmp(b).then_with(|| app_b.name.cmp(&app_a.name)))
            .map(|(_, app)| app)
    }

    /// The app `query` surely means, to open it without asking: the user's default app of that kind
    /// ([`Apps::default_kind`]), or one called that ([`Apps::named`]). The start of a name counts
    /// when it is whole words of it or at least four letters: "it" isn't iTerm.
    pub fn meant(&self, query: &str) -> Option<&App> {
        const LEAST: usize = 4;
        self.default_kind(query).or_else(|| {
            let query = query.trim().to_lowercase();
            self.named(&query).filter(|app| {
                app.name
                    .to_lowercase()
                    .strip_prefix(&query)
                    .is_none_or(|rest| {
                        query.chars().count() >= LEAST
                            || !rest.starts_with(|c: char| c.is_alphanumeric())
                            || score(app, &query).is_some_and(|s| s > 70)
                    })
            })
        })
    }

    /// The user's default app for `mime_type` (`x-scheme-handler/https` for web links,
    /// `inode/directory` for folders): the first installed one a `mimeapps.list` names as its
    /// default, or else an installed app that says it opens the type.
    pub fn default_for(&self, mime_type: &str) -> Option<&App> {
        let installed = |id: &String| {
            let app = self.apps.iter().find(|app| &app.id == id);
            app.filter(|app| !opens_links_for_others(app))
        };
        self.defaults
            .iter()
            .filter_map(|list| list.get(mime_type))
            .flat_map(|ids| ids.iter().filter_map(installed))
            .next()
            .or_else(|| {
                let mut candidates: Vec<&App> = self
                    .apps
                    .iter()
                    .filter(|app| app.mime_types.iter().any(|m| m == mime_type))
                    .filter(|app| !opens_links_for_others(app))
                    .collect();
                candidates.sort_by_key(|app| (app.no_display, app.name.clone()));
                candidates.into_iter().next()
            })
    }
}

impl Terminals {
    /// Takes in one `xdg-terminals.list`: a desktop file ID per line, perhaps with `:action`
    /// after it, `-` before an ID to exclude it and `+` to protect it; `#` starts a comment and
    /// `/` an implementation's directive.
    fn read(&mut self, text: &str) {
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') || line.starts_with('/') {
                continue;
            }
            let (excluded, line) = match line.strip_prefix('-') {
                Some(rest) => (true, rest),
                None => (false, line.trim_start_matches('+')),
            };
            let id = line.split(':').next().unwrap_or_default().to_owned();
            if !id.ends_with(".desktop") {
                continue;
            }
            let list = if excluded {
                &mut self.excluded
            } else {
                &mut self.chosen
            };
            if !list.contains(&id) {
                list.push(id);
            }
        }
    }
}

/// The folders that desktop entries are read from, the first before the others.
pub fn entry_folders() -> Vec<PathBuf> {
    let data_home = data_home();
    let system = env::var_os("FLATPAK_SYSTEM_DIR")
        .map_or_else(|| PathBuf::from("/var/lib/flatpak"), PathBuf::from);
    let user =
        env::var_os("FLATPAK_USER_DIR").map_or_else(|| data_home.join("flatpak"), PathBuf::from);
    let dirs = data_dirs_with(data_home, &data_dirs(), [user, system]);
    dirs.iter().map(|dir| dir.join("applications")).collect()
}

/// The desktop entries below `folder`, whatever is in them.
pub fn entries_in(folder: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_desktop_files(folder, &mut files);
    files.sort();
    files
}

/// Every command in the desktop entry `text`, as it has them: its own and those of its actions, and all of several
/// in one group, of which programs don't take the same one.
pub fn commands_in(text: &str) -> Vec<String> {
    let commands = text.lines().filter_map(|line| {
        let (key, value) = line.trim().split_once('=')?;
        (key.trim() == "Exec").then(|| unescape(value.trim()))
    });
    commands.collect()
}

/// One of the person's own folders: what `variable` names, or else `usual` in their home folder.
fn own_folder(variable: &str, usual: &str) -> PathBuf {
    env::var_os(variable)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| {
            let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
            home.join(usual)
        })
}

pub fn data_home() -> PathBuf {
    own_folder("XDG_DATA_HOME", ".local/share")
}

pub fn config_home() -> PathBuf {
    own_folder("XDG_CONFIG_HOME", ".config")
}

/// The system's data directories, with colons between.
fn data_dirs() -> String {
    env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into())
}

/// Every data directory, the person's first.
fn data_folders() -> Vec<PathBuf> {
    std::iter::once(data_home())
        .chain(data_dirs().split(':').map(PathBuf::from))
        .collect()
}

/// The names of this desktop, in small letters, as its own lists have them.
fn desktops() -> Vec<String> {
    env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .filter(|d| !d.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// The `[Default Applications]` group of a `mimeapps.list`.
fn default_applications(text: &str) -> HashMap<String, Vec<String>> {
    let mut defaults = HashMap::new();
    let mut in_group = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_group = line == "[Default Applications]";
            continue;
        }
        if !in_group || line.starts_with('#') {
            continue;
        }
        if let Some((mime, ids)) = line.split_once('=') {
            let ids = ids
                .split(';')
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .collect();
            defaults.entry(mime.trim().to_owned()).or_insert(ids);
        }
    }
    defaults
}

/// The data directories, the user's first, with the exports of the `flatpak` installations where
/// Flatpak's own profile script puts them, unless they are among them already.
fn data_dirs_with(home: PathBuf, dirs: &str, flatpak: [PathBuf; 2]) -> Vec<PathBuf> {
    let dirs: Vec<PathBuf> = dirs.split(':').map(PathBuf::from).collect();
    let is_there = |export: &PathBuf| dirs.iter().any(|d| d.components().eq(export.components()));
    let exports: Vec<PathBuf> = flatpak
        .iter()
        .map(|installation| installation.join("exports/share"))
        .filter(|export| !is_there(export))
        .collect();
    std::iter::once(home).chain(exports).chain(dirs).collect()
}

fn score(app: &App, query: &str) -> Option<i32> {
    let id = app.id.trim_end_matches(".desktop").to_lowercase();
    let name = app.name.to_lowercase();
    let mut score = if id == query || id.rsplit('.').next() == Some(query) {
        100
    } else if program(&app.exec).is_some_and(|p| p.eq_ignore_ascii_case(query)) {
        // The program it runs: "gnome-calculator" is GNOME Calculator's.
        95
    } else if name == query {
        90
    } else if only_by_name(app) {
        // An entry that hides itself opens a file or a link for another one ("kitty URL Launcher"):
        // it is started when it is what was named, and never for a kind or a part of a name.
        return None;
    } else if name.starts_with(query) {
        70
    } else if app.keywords.iter().any(|k| k.to_lowercase() == query)
        || app.generic_name.as_ref().is_some_and(|g| {
            g.to_lowercase()
                .split_whitespace()
                .any(|word| word == query)
        })
        || app
            .categories
            .iter()
            .any(|c| c.to_lowercase().contains(query))
    {
        50
    } else if name.contains(query) {
        40
    } else {
        return None;
    };
    if app.no_display {
        score -= 20;
    }
    Some(score)
}

/// The field codes that stand for what is opened.
const TARGETS: [&str; 4] = ["%u", "%U", "%f", "%F"];

/// Whether `app` is skyarch's link opener, by whatever ID: it can't be the browser that it opens links in.
fn opens_links_for_others(app: &App) -> bool {
    app.id == LINK_OPENER || program(&app.exec) == Some(LINK_PROGRAM)
}

/// The words of an `Exec` value, as the specification quotes them: in double quotes, with a backslash
/// before `"`, `` ` ``, `$` and `\\` there.
pub fn words(exec: &str) -> Vec<String> {
    let (mut words, mut word, mut quoted) = (Vec::new(), None::<String>, false);
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            '\\' if quoted => word.get_or_insert_default().extend(chars.next()),
            c if c.is_whitespace() && !quoted => words.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

/// The arguments of the command `exec`, with `target` for its first field code of that kind, or at the end
/// where it has none, and `flags` right before it. Flatpak has its own marks (`@@u`) around the target, which
/// the flags stay out of.
fn arguments(exec: &str, target: &str, flags: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut at = None;
    for word in words(exec) {
        if TARGETS.contains(&word.as_str()) {
            if at.is_none() {
                at = Some(out.len());
                out.push(target.to_owned());
            }
            continue;
        }
        let plain = strip_codes(&word);
        if !plain.is_empty() || word.is_empty() {
            out.push(plain);
        }
    }
    let at = at.unwrap_or_else(|| {
        out.push(target.to_owned());
        out.len() - 1
    });
    let marked = at > 0 && matches!(out[at - 1].as_str(), "@@" | "@@u");
    let at = if marked { at - 1 } else { at };
    out.splice(at..at, flags.iter().map(|flag| (*flag).to_owned()));
    out
}

/// Whether `app` is matched only by its whole ID, name or program: an entry that menus hide. A page of
/// the settings app is hidden from them too, as it is found inside that app, but it is something to
/// look for: "resolution" is Displays.
fn only_by_name(app: &App) -> bool {
    let settings = |c: &String| c.eq_ignore_ascii_case("settings");
    app.no_display && !app.categories.iter().any(settings)
}

/// The program a command line runs, without its folder: `firefox` in `/usr/lib/firefox/firefox
/// %u`, `gnome-calculator` in `env GTK_THEME=x gnome-calculator`, in `sh -c "gnome-calculator"`
/// and in `flatpak run --command=gnome-calculator org.gnome.Calculator`. The last is what Flatpak
/// exports, in an entry that hides the distribution's of the same ID.
fn program(exec: &str) -> Option<&str> {
    let mut words = exec
        .split_whitespace()
        .map(|w| w.trim_matches(['"', '\'']))
        .peekable();
    loop {
        let name = words.next()?.rsplit('/').next()?;
        match name {
            "env" => {
                while words
                    .next_if(|w| w.contains('=') || w.starts_with('-'))
                    .is_some()
                {}
            }
            "sh" | "bash" if words.next_if_eq(&"-c").is_some() => {
                words.next_if_eq(&"exec");
            }
            "flatpak" => {
                return words
                    .find_map(|w| w.strip_prefix("--command="))
                    .and_then(|command| command.rsplit('/').next());
            }
            _ => return Some(name).filter(|p| !p.is_empty()),
        }
    }
}

/// The fewest letters a query needs to match loosely.
pub const FUZZY_LEAST: usize = 2;
/// Loose matches score from this, under every strict match (the least is 40, a name that has the
/// query in it)...
const FUZZY_LOW: i32 = 10;
/// ...up to this, for letters on word starts and side by side.
const FUZZY_HIGH: i32 = 35;

fn fuzzy_score(app: &App, query: &str) -> Option<i32> {
    if only_by_name(app) || query.chars().filter(|c| !c.is_whitespace()).count() < FUZZY_LEAST {
        return None;
    }
    let id = app.id.trim_end_matches(".desktop");
    let last = id.rsplit('.').next().unwrap_or(id);
    let found = [app.name.as_str(), last]
        .into_iter()
        .filter_map(|text| fuzzy::locate(text, query).map(|(found, _)| found))
        .max()?;
    let mut score = FUZZY_LOW + (FUZZY_HIGH - FUZZY_LOW) * found / fuzzy::most(query);
    if app.no_display {
        score -= 20;
    }
    Some(score)
}

fn collect_desktop_files(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_desktop_files(&path, files);
        } else if path.extension().is_some_and(|e| e == "desktop") {
            files.push(path);
        }
    }
}

/// The desktop file ID: the path below `applications/` with `/` replaced by `-`.
fn desktop_file_id(dir: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(dir).ok()?;
    Some(relative.to_string_lossy().replace('/', "-"))
}

/// In skyarch's entries for the developer agents, in place of `TryExec`: the program that has to be there, the
/// person's own or skyarch's copy ([`programs`]).
const CODING_AGENT: &str = "X-Skyarch-CodingAgent";

/// Parses the `text` of the desktop entry `id` at `path`. `None` for entries that aren't launchable applications: not
/// `Type=Application`, `Hidden=true`, no `Exec`, or a `TryExec` program (or developer agent) that isn't installed.
pub fn parse(id: &str, path: &Path, text: &str) -> Option<App> {
    let (mut in_entry, mut in_new_window) = (false, false);
    let mut values: HashMap<&str, String> = HashMap::new();
    let mut new_window = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            in_new_window = line == "[Desktop Action new-window]";
            continue;
        }
        if in_new_window
            && new_window.is_none()
            && let Some(("Exec", exec)) = line.split_once('=').map(|(k, v)| (k.trim(), v))
        {
            new_window = Some(unescape(exec.trim()));
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        // Localized keys (`Name[de]`) are skipped; the untranslated value is used.
        if key.contains('[') {
            continue;
        }
        values.entry(key).or_insert_with(|| unescape(value.trim()));
    }
    let flag = |key: &str| values.get(key).is_some_and(|v| v == "true");
    let list = |key: &str| {
        values
            .get(key)
            .map(|v| {
                v.split(';')
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };
    if values.get("Type").map(String::as_str) != Some("Application") || flag("Hidden") {
        return None;
    }
    // Where these are, a session's PATH doesn't say.
    let is_there = match (values.get(CODING_AGENT), values.get("TryExec")) {
        (Some(agent), _) => programs::is_there(agent),
        (None, Some(program)) => program_exists(program),
        (None, None) => true,
    };
    if !is_there {
        return None;
    }
    let exec_template = values.get("Exec")?.clone();
    let exec = strip_field_codes(&exec_template);
    if exec.is_empty() {
        return None;
    }
    Some(App {
        id: id.to_owned(),
        path: path.to_owned(),
        name: values.get("Name")?.clone(),
        generic_name: values.get("GenericName").cloned(),
        exec,
        exec_template,
        mime_types: list("MimeType"),
        categories: list("Categories"),
        keywords: list("Keywords"),
        startup_wm_class: values.get("StartupWMClass").cloned(),
        icon: values.get("Icon").filter(|i| !i.is_empty()).cloned(),
        no_display: flag("NoDisplay"),
        terminal: flag("Terminal"),
        // One that isn't among its actions isn't offered.
        new_window: new_window.filter(|_| list("Actions").iter().any(|a| a == "new-window")),
        one_window: flag("SingleMainWindow"),
    })
}

/// Resolves the escapes the specification allows in string values.
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                // Not a string escape: keep it (Exec uses its own quoting on top).
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Removes the field codes (`%f`, `%U`, `%i` and so on) from an `Exec` value: a launch without
/// files or URLs needs none of them. `%%` stays a literal `%`.
pub fn strip_field_codes(exec: &str) -> String {
    strip_codes(exec)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn strip_codes(exec: &str) -> String {
    let mut out = String::with_capacity(exec.len());
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        if c == '%' {
            // `%%` is a literal percent sign; any other code is dropped with its letter.
            if chars.next() == Some('%') {
                out.push('%');
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Whether `program` names an executable file, directly or through `$PATH`.
fn program_exists(program: &str) -> bool {
    if program.contains('/') {
        return programs::is_program(Path::new(program));
    }
    env::var_os("PATH")
        .map(|paths| env::split_paths(&paths).any(|dir| programs::is_program(&dir.join(program))))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KITTY: &str = "\
[Desktop Entry]
Version=1.0
Type=Application
Name=kitty
GenericName=Terminal emulator
Comment=Fast, feature-rich, GPU based terminal
TryExec=sh
Exec=kitty
Icon=kitty
Categories=System;TerminalEmulator;
";

    const FIREFOX: &str = "\
[Desktop Entry]
Version=1.0
Name=Firefox
Name[de]=Firefox
GenericName=Web Browser
Keywords=Internet;WWW;Browser;Web;Explorer;
Exec=/usr/lib/firefox/firefox %u
Icon=firefox
MimeType=text/html;x-scheme-handler/http;x-scheme-handler/https;
Terminal=false
Type=Application
Categories=GTK;Network;WebBrowser;
StartupWMClass=firefox

[Desktop Action new-private-window]
Name=New Private Window
Exec=/usr/lib/firefox/firefox --private-window %u
";

    const HIDDEN: &str = "[Desktop Entry]\nType=Application\nName=Gone\nExec=gone\nHidden=true\n";
    const MISSING: &str = "[Desktop Entry]\nType=Application\nName=Missing\nExec=x\nTryExec=no-such-program-skyarch\n";

    fn apps() -> Apps {
        let entries = [
            ("kitty.desktop", KITTY),
            ("firefox.desktop", FIREFOX),
            ("gone.desktop", HIDDEN),
            ("missing.desktop", MISSING),
        ];
        Apps {
            apps: entries
                .iter()
                .filter_map(|(id, text)| parse(id, Path::new(id), text))
                .collect(),
            defaults: Vec::new(),
            terminals: Terminals::default(),
            usage: usage::Usage::default(),
        }
    }

    #[test]
    fn an_entry_of_a_coding_agent_shows_only_with_its_program() {
        // Their own programs may be anywhere on this computer, so this one is made up.
        let entry = |agent: &str| {
            format!(
                "[Desktop Entry]\nType=Application\nName=A\nExec=skyarch agent open a\nTerminal=true\n\
                 TryExec=sh\n{CODING_AGENT}={agent}\n"
            )
        };
        let read = |agent: &str| parse("a.desktop", Path::new("/a.desktop"), &entry(agent));
        assert!(read("no-such-agent-skyarch").is_none());
        assert!(read("sh").unwrap().terminal);
    }

    #[test]
    fn every_command_of_an_entry_is_told() {
        let twice = "[Desktop Entry]\nExec=one %u\nExec = two\\sthree\n#Exec=no\nTryExec=no\n\
                     [Desktop Action more]\nExec=four\n";
        assert_eq!(commands_in(twice), ["one %u", "two three", "four"]);
    }

    #[test]
    fn a_kind_means_the_default_app() {
        let apps = apps();
        assert_eq!(apps.find("the terminal").unwrap().id, "kitty.desktop");
        assert_eq!(apps.find("a web browser").unwrap().id, "firefox.desktop");
        assert!(apps.default_kind("kitty").is_none());
        assert!(apps.default_kind("file manager").is_none());
    }

    #[test]
    fn the_terminal_comes_from_xdg_terminals_lists() {
        let mut apps = apps();
        assert_eq!(apps.terminal().unwrap().id, "kitty.desktop");
        apps.terminals
            .read("# mine\n/execarg_compat\nfirefox.desktop\n-kitty.desktop\n");
        // Firefox is no terminal emulator, and kitty is excluded from the fallback.
        assert!(apps.terminal().is_none());
        apps.terminals.read("+kitty.desktop:new-window\n");
        assert_eq!(apps.terminals.chosen, ["firefox.desktop", "kitty.desktop"]);
        assert_eq!(apps.terminal().unwrap().id, "kitty.desktop");
    }

    #[test]
    fn opens_a_target_in_the_command() {
        let apps = apps();
        let firefox = apps.find("firefox").unwrap();
        assert_eq!(
            firefox.command_for("https://example.com/?q=it's"),
            r"/usr/lib/firefox/firefox 'https://example.com/?q=it'\''s'"
        );
        let kitty = apps.find("kitty").unwrap();
        assert_eq!(kitty.command_for("/tmp"), "kitty '/tmp'");
    }

    #[test]
    fn names_are_not_kinds() {
        let apps = apps();
        assert_eq!(apps.named("Firefox").unwrap().id, "firefox.desktop");
        assert_eq!(apps.named("fire").unwrap().id, "firefox.desktop");
        assert!(apps.named("browser").is_none());
        assert!(apps.named("arch linux wiki").is_none());
    }

    #[test]
    fn a_word_that_only_fits_an_app_is_not_what_it_is_called() {
        let apps = apps();
        assert_eq!(apps.meant("terminal").unwrap().id, "kitty.desktop");
        assert_eq!(apps.meant("Firefox").unwrap().id, "firefox.desktop");
        assert_eq!(apps.meant("fire").unwrap().id, "firefox.desktop");
        for query in [
            "f",
            "fir",
            "it",
            "e",
            "same command there a second time",
            "",
        ] {
            assert!(apps.meant(query).is_none(), "{query:?}");
        }
    }

    #[test]
    fn a_page_of_the_settings_app_is_found_though_menus_hide_it() {
        let mut apps = apps();
        for (id, entry) in [
            (
                "gnome-display-panel.desktop",
                "Name=Displays\nExec=gnome-control-center display\nKeywords=Panel;Resolution;",
            ),
            (
                "gnome-sound-panel.desktop",
                "Name=Sound\nExec=gnome-control-center sound\nKeywords=Volume;Audio;",
            ),
        ] {
            let entry = format!(
                "[Desktop Entry]\nType=Application\nNoDisplay=true\nCategories=GNOME;Settings;\n{entry}\n"
            );
            apps.apps.extend(parse(id, Path::new(id), &entry));
        }
        for (query, name) in [
            ("disp", "Displays"),
            ("displays", "Displays"),
            ("resolution", "Displays"),
            ("volume", "Sound"),
            ("audio", "Sound"),
        ] {
            assert_eq!(apps.find(query).unwrap().name, name, "{query}");
            let page = apps.all().iter().find(|app| app.name == name).unwrap();
            assert!(page.score(query).is_some(), "{query}");
        }
        let sound = apps.find("sound").unwrap();
        assert!(sound.score("snd").is_none() && sound.fuzzy_score("snd").is_some());
        assert_eq!(apps.named("disp").unwrap().name, "Displays");
    }

    #[test]
    fn an_entry_that_menus_hide_is_started_only_by_its_own_name() {
        let mut apps = apps();
        // As kitty installs it: it opens files and links that something else hands it.
        let opener = "[Desktop Entry]\nType=Application\nName=kitty URL Launcher\nGenericName=\
                      Terminal emulator\nExec=kitty +open %U\nNoDisplay=true\nCategories=System;\
                      TerminalEmulator;\nMimeType=inode/directory;\n";
        let id = "kitty-open.desktop";
        apps.apps.extend(parse(id, Path::new(id), opener));
        for query in [
            "terminal",
            "the terminal",
            "emulator",
            "kitty",
            "file manager",
            "files",
            "launcher",
            "kitty url",
        ] {
            let found = apps.find(query).map(|app| app.id.as_str());
            assert_ne!(found, Some(id), "{query}");
            let loosely = apps.fuzzy_search(query).into_iter().next();
            assert_ne!(loosely.map(|app| app.id.as_str()), Some(id), "{query}");
        }
        for query in ["kitty URL Launcher", "kitty-open"] {
            assert_eq!(apps.find(query).unwrap().id, id, "{query}");
            assert_eq!(apps.named(query).unwrap().id, id, "{query}");
        }
        // It still is what opens a folder, where nothing else does.
        assert_eq!(apps.default_for("inode/directory").unwrap().id, id);
    }

    #[test]
    fn an_app_is_found_by_the_program_it_runs() {
        let mut apps = apps();
        let calculator =
            "[Desktop Entry]\nType=Application\nName=Calculator\nExec=gnome-calculator\n";
        apps.apps.extend(parse(
            "org.gnome.Calculator.desktop",
            Path::new("org.gnome.Calculator.desktop"),
            calculator,
        ));
        assert_eq!(
            apps.named("gnome-calculator").unwrap().id,
            "org.gnome.Calculator.desktop"
        );
        assert_eq!(program("/usr/lib/firefox/firefox %u"), Some("firefox"));
        assert_eq!(
            program("env GTK_THEME=x gnome-calculator"),
            Some("gnome-calculator")
        );
        assert_eq!(program(""), None);
        assert_eq!(program("sh -c \"exec /opt/x/tool %u\""), Some("tool"));
        assert_eq!(program("sh"), Some("sh"));
        assert_eq!(program("flatpak run org.gnome.Calculator"), None);
    }

    #[test]
    fn a_flatpak_that_hides_a_package_is_found_by_its_program_too() {
        // The entries of GNOME Calculator, from Flathub in the user's home and from Arch.
        let dir = env::temp_dir().join(format!("skyarch-apps-flatpak-{}", std::process::id()));
        let id = "org.gnome.Calculator.desktop";
        let dirs = [
            ("home", "/usr/bin/flatpak run --branch=stable --arch=x86_64 --command=gnome-calculator org.gnome.Calculator"),
            ("usr", "gnome-calculator"),
        ]
        .map(|(name, exec)| {
            let dir = dir.join(name);
            fs::create_dir_all(&dir).unwrap();
            let entry = format!("[Desktop Entry]\nType=Application\nName=Calculator\nExec={exec}\n");
            fs::write(dir.join(id), entry).unwrap();
            dir
        });
        let apps = Apps::load_from(dirs);
        fs::remove_dir_all(&dir).unwrap();
        let found = apps.find("gnome-calculator").unwrap();
        assert_eq!(found.id, id);
        assert!(found.exec.starts_with("/usr/bin/flatpak run"), "the first");
        assert_eq!(apps.matches("gnome-calculator"), [found]);
    }

    #[test]
    fn the_first_match_is_the_app_that_opens() {
        let apps = apps();
        for query in ["terminal", "the browser", "firefox", "kitty", "nothing"] {
            let matches = apps.matches(query);
            assert_eq!(matches.first().copied(), apps.find(query), "{query}");
            let mut ids: Vec<&str> = matches.iter().map(|a| a.id.as_str()).collect();
            ids.sort_unstable();
            ids.dedup();
            assert_eq!(ids.len(), matches.len(), "{query}: each once");
        }
    }

    #[test]
    fn links_opener_is_never_the_browser() {
        let entry = |name: &str, exec: &str, more: &str| {
            format!("[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\n{more}")
        };
        let web = "MimeType=x-scheme-handler/https;\n";
        let mut apps = apps();
        apps.apps = [
            (LINK_OPENER, entry("Links", "skyarch-open-link %u", web)),
            ("a.desktop", entry("A", "/x/skyarch-open-link %u", web)),
            ("brave.desktop", entry("Brave", "brave %U", web)),
        ]
        .iter()
        .filter_map(|(id, text)| parse(id, Path::new(id), text))
        .collect();
        let browser = |apps: &Apps| {
            apps.default_for("x-scheme-handler/https")
                .unwrap()
                .id
                .clone()
        };
        assert_eq!(browser(&apps), "brave.desktop");
        let list = format!(
            "[Default Applications]\nx-scheme-handler/https={LINK_OPENER};a.desktop;brave.desktop;\n"
        );
        apps.defaults = vec![default_applications(&list)];
        assert_eq!(browser(&apps), "brave.desktop");
    }

    #[test]
    fn a_link_is_one_argument_whatever_is_in_it() {
        let link = "https://example.com/?a='$(x)'&b=\"`";
        let flatpak =
            "/usr/bin/flatpak run --command=brave --file-forwarding com.brave.Browser @@u %U @@";
        assert_eq!(
            arguments(flatpak, link, &["--new-window"]),
            [
                "/usr/bin/flatpak",
                "run",
                "--command=brave",
                "--file-forwarding",
                "com.brave.Browser",
                "--new-window",
                "@@u",
                link,
                "@@"
            ]
        );
        assert_eq!(arguments("firefox %u", link, &[]), ["firefox", link]);
        assert_eq!(
            arguments(r#""/opt/a b/web" --x="1 \"2\"" %i --p=%%"#, link, &["-n"]),
            ["/opt/a b/web", r#"--x=1 "2""#, "--p=%", "-n", link]
        );
    }

    #[test]
    fn another_window_is_the_action_for_it() {
        let action = "[Desktop Entry]\nType=Application\nName=F\nExec=f %u\nActions=new-window;\n\
                      [Desktop Action new-window]\nName=New\nExec=f --new-window %u\n";
        let app = parse("f.desktop", Path::new("f.desktop"), action).unwrap();
        assert_eq!(app.another_window(), "f --new-window");
        let link = "https://example.com";
        assert_eq!(
            app.new_window_for(link).unwrap(),
            ["f", "--new-window", link]
        );
        // As an option it goes with the address the app takes. One that is something else doesn't get
        // any, and one that isn't listed isn't there.
        let app = action.replace("window %u", "window");
        let app = parse("f.desktop", Path::new("f.desktop"), &app).unwrap();
        assert_eq!(
            app.new_window_for(link).unwrap(),
            ["f", "--new-window", link]
        );
        for other in ["f new", "f --new-window --blank"] {
            let app = action.replace("f --new-window %u", other);
            let app = parse("f.desktop", Path::new("f.desktop"), &app).unwrap();
            assert!(app.new_window_for(link).is_none());
        }
        let app = action.replace("f %u", "f").replace("window %u", "window");
        let app = parse("f.desktop", Path::new("f.desktop"), &app).unwrap();
        assert!(app.new_window_for(link).is_none());
        let app = action.replace("Actions=new-window;\n", "");
        let app = parse("f.desktop", Path::new("f.desktop"), &app).unwrap();
        assert_eq!(app.another_window(), "f");
    }

    #[test]
    fn defaults_come_from_mimeapps_lists_then_from_what_apps_open() {
        let mut apps = apps();
        assert_eq!(
            apps.default_for("x-scheme-handler/https").unwrap().id,
            "firefox.desktop"
        );
        assert!(apps.default_for("inode/directory").is_none());
        let list = "[Added Associations]\ninode/directory=firefox.desktop;\n\n\
                    [Default Applications]\ninode/directory=nautilus.desktop;kitty.desktop;\n";
        apps.defaults = vec![default_applications(list)];
        // nautilus isn't installed: the next one is.
        assert_eq!(
            apps.default_for("inode/directory").unwrap().id,
            "kitty.desktop"
        );
    }

    #[test]
    fn parses_entries() {
        let apps = apps();
        assert_eq!(apps.all().len(), 2);
        let firefox = apps.find("firefox").unwrap();
        assert_eq!(firefox.name, "Firefox");
        assert_eq!(firefox.exec, "/usr/lib/firefox/firefox");
        assert_eq!(firefox.categories, vec!["GTK", "Network", "WebBrowser"]);
        assert!(firefox.window_classes().contains(&"firefox".to_owned()));
    }

    #[test]
    fn a_window_finds_its_app() {
        let apps = apps();
        assert_eq!(apps.for_window("firefox").unwrap().id, "firefox.desktop");
        assert_eq!(apps.for_window("kitty").unwrap().id, "kitty.desktop");
        assert!(apps.for_window("").is_none());
        assert!(apps.for_window("org.example.Nothing").is_none());
        // Started as `kitty --class notes`: its window is a terminal's all the same.
        assert!(apps.for_window("notes").is_none());
        assert!(apps.is_terminal_program("kitty"));
        assert!(!apps.is_terminal_program("firefox"));
        assert_eq!(apps.by_id("kitty.desktop").unwrap().name, "kitty");
    }

    #[test]
    fn use_breaks_ties_and_stands_in_for_a_missing_default() {
        let editor = |name: &str| {
            format!(
                "[Desktop Entry]\nType=Application\nName={name}\nGenericName=Text Editor\n\
                 Exec=sh\nCategories=Utility;TextEditor;\n"
            )
        };
        let (mousepad, featherpad) = (editor("Mousepad"), editor("FeatherPad"));
        let entries = [
            ("mousepad.desktop", mousepad.as_str()),
            ("featherpad.desktop", featherpad.as_str()),
        ];
        let apps = Apps {
            apps: entries
                .iter()
                .filter_map(|(id, text)| parse(id, Path::new(id), text))
                .collect(),
            defaults: Vec::new(),
            terminals: Terminals::default(),
            usage: usage::Usage::default(),
        };
        // Unused, equal matches go by name, and no default editor is set.
        assert_eq!(apps.search("editor")[0].name, "FeatherPad");
        assert!(apps.default_kind("my editor").is_none());
        let mut used = usage::Usage::default();
        let now = std::time::SystemTime::now();
        used.focused("mousepad.desktop", std::time::Duration::from_secs(60), now);
        let apps = apps.with_usage(used);
        assert_eq!(apps.search("editor")[0].name, "Mousepad");
        assert_eq!(apps.default_kind("my editor").unwrap().name, "Mousepad");
        assert_eq!(apps.find("editor").unwrap().name, "Mousepad");
    }

    #[test]
    fn loose_matches_only_in_fuzzy_search_and_under_strict_ones() {
        let entry = |name: &str, extra: &str| {
            format!("[Desktop Entry]\nType=Application\nName={name}\nExec=sh\n{extra}")
        };
        let code = entry("Visual Studio Code", "Keywords=vscode;\n");
        let visible = entry("Visible Scanner", "");
        let scanner = entry("vsc Scanner", "");
        let entries = [
            ("code.desktop", code.as_str()),
            ("visible.desktop", visible.as_str()),
            ("scanner.desktop", scanner.as_str()),
        ];
        let apps = Apps {
            apps: entries
                .iter()
                .filter_map(|(id, text)| parse(id, Path::new(id), text))
                .collect(),
            defaults: Vec::new(),
            terminals: Terminals::default(),
            usage: usage::Usage::default(),
        };
        let names = |found: Vec<&App>| {
            found
                .into_iter()
                .map(|a| a.name.clone())
                .collect::<Vec<_>>()
        };
        // Strict search is unchanged: only the name that starts with it.
        assert_eq!(names(apps.search("vsc")), ["vsc Scanner"]);
        assert!(apps.find("vscd").is_none());
        // Loose search adds the others under it, the better placed first.
        assert_eq!(
            names(apps.fuzzy_search("vsc")),
            ["vsc Scanner", "Visual Studio Code", "Visible Scanner"]
        );
        assert_eq!(names(apps.fuzzy_search("vscd")), ["Visual Studio Code"]);
        // One letter matches only strictly.
        assert!(apps.fuzzy_search("q").is_empty());
        let code = apps.by_id("code.desktop").unwrap();
        assert!(code.fuzzy_score("vsc").unwrap() < code.fuzzy_score("visual").unwrap());
        assert!(code.score("vsc").is_none());
    }

    #[test]
    fn finds_apps_by_kind() {
        let apps = apps();
        assert_eq!(apps.find("terminal").unwrap().id, "kitty.desktop");
        assert_eq!(apps.find("browser").unwrap().id, "firefox.desktop");
        assert_eq!(apps.find("Kitty").unwrap().id, "kitty.desktop");
        assert!(apps.find("gone").is_none());
        assert!(apps.find("spreadsheet").is_none());
    }

    #[test]
    fn field_codes_and_escapes() {
        assert_eq!(strip_field_codes("app --x %F --y %%"), "app --x --y %");
        assert_eq!(unescape(r"a\sb\\c\$d"), r"a b\c\$d");
    }

    #[test]
    fn earlier_directories_hide_later_ones_and_subdirectories_join_the_id() {
        let base = env::temp_dir().join(format!("skyarch-apps-{}", std::process::id()));
        let (first, second) = (base.join("first"), base.join("second"));
        fs::create_dir_all(first.join("vendor")).unwrap();
        fs::create_dir_all(&second).unwrap();
        fs::write(
            first.join("kitty.desktop"),
            KITTY.replace("Name=kitty", "Name=mine"),
        )
        .unwrap();
        fs::write(second.join("kitty.desktop"), KITTY).unwrap();
        fs::write(
            first.join("vendor/tool.desktop"),
            KITTY.replace("Name=kitty", "Name=tool"),
        )
        .unwrap();
        let apps = Apps::load_from([first, second]);
        let _ = fs::remove_dir_all(&base);
        let names: Vec<(&str, &str)> = apps
            .all()
            .iter()
            .map(|a| (a.id.as_str(), a.name.as_str()))
            .collect();
        assert_eq!(
            names,
            vec![("kitty.desktop", "mine"), ("vendor-tool.desktop", "tool")]
        );
    }

    #[test]
    fn what_flatpak_exports_is_found_in_any_session() {
        let flatpak = || {
            [
                PathBuf::from("/home/a/.local/share/flatpak"),
                PathBuf::from("/var/lib/flatpak"),
            ]
        };
        let home = || PathBuf::from("/home/a/.local/share");
        let paths = |dirs: Vec<PathBuf>| -> Vec<String> {
            let shown = dirs.iter().map(|d| d.display().to_string());
            shown.collect()
        };
        assert_eq!(
            paths(data_dirs_with(home(), "/usr/share", flatpak())),
            [
                "/home/a/.local/share",
                "/home/a/.local/share/flatpak/exports/share",
                "/var/lib/flatpak/exports/share",
                "/usr/share"
            ]
        );
        let set = "/var/lib/flatpak/exports/share/:/usr/share";
        assert_eq!(
            paths(data_dirs_with(home(), set, flatpak())),
            [
                "/home/a/.local/share",
                "/home/a/.local/share/flatpak/exports/share",
                "/var/lib/flatpak/exports/share/",
                "/usr/share"
            ]
        );
    }
}
