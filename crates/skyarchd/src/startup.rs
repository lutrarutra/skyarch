//! Files that act by themselves: what a shell reads as a terminal opens, what starts at sign-in, Hyprland's own
//! configuration and the like. The agent can write each with a text editor, as saving is free, and what it wrote
//! would run without a word on the screen that says so.
//!
//! - [`PLACES`] is a list of places, not of words: what is in a file is shown, and the person judges it.
//! - Their state as the first request begins is kept, and compared before everything the agent does ([`came`]), and
//!   once more as the last request ends ([`ask_left`]). What differs is one card with the changed lines.
//! - After a no the file is as it was before, and what was written is kept aside ([`put_back`]).
//! - Hyprland reads its configuration as soon as it is saved. It doesn't while a request runs ([`hold`]): what
//!   changed is read once it was agreed to.
//!
//! Nobody can say who wrote a file. So what the person saves there while the agent works is asked about too, once.
//! skyarch itself writes in none of these places but for a browser's options and what the lock screen starts with, which
//! are known by their text, and the shortcuts, when the person changes them in the settings.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use sha2::{Digest, Sha256};
use skyarch_hypr::Instance;

use crate::approvals::{Approvals, Asking, Outcome};
use crate::entries::{self, Around, Unagreed, at_home, hex, is_built, is_run, out_of_reach};
use crate::settled::visible;
use crate::software::fact;

/// How a file names others that act with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Names {
    /// After `source` and `.`, as shells do.
    Sourced,
    /// By their paths: scripts, and files of its own kind.
    Paths,
}

const KEYS: &str = "It says which keys do what, also which ones answer these questions";
const AGENTS: &str = "skyarch starts it as an agent. After a no, install that agent again";
const MODELS: &str = "It says which services your agents ask, at which addresses, and which model";
const DESKTOP: &str = "Hyprland, which draws the desktop, does what it says";

/// The places: when what is there acts, in words for the card, how its files name others, and the paths. These are
/// below the home, the folder for settings, the one for data, that of the session, or zsh's own. A folder counts with
/// all below it, and `*` is any part of a name.
///
/// Not here, and why:
/// - fontconfig, themes, icons, `mimeapps.list`, portals: they choose among what is installed, and run nothing. An
///   app that is chosen there has an entry, and a new entry is asked about itself.
/// - skyarch's own settings: they are read as data and name no command, and skyarch writes them all the time. The
///   shell for a terminal, the shortcuts, which say what answers a card, and the list of models, which says where the
///   person's words and screen go, are the exceptions. The last is known where the daemon alone changed it.
/// - Browsers' profiles, and the settings of editors such as Code: they write there themselves all the time.
/// - Git's hooks and settings within a project, and other files of projects: they can be anywhere.
const PLACES: [(&str, Names, &[&str]); 15] = [
    (
        "It runs each time a terminal opens",
        Names::Sourced,
        &[
            "~/.zshenv",
            "~/.zshrc",
            "~/.zlogout",
            "zsh/.zshenv",
            "zsh/.zshrc",
            "zsh/.zlogout",
            "config/zsh",
            "~/.bashrc",
            "~/.bash_aliases",
            "~/.bash_logout",
            "~/.inputrc",
            "~/.kshrc",
            "~/.cshrc",
            "~/.tcshrc",
            "config/bash",
            // Its fish_variables is written with every use.
            "config/fish/config.fish",
            "config/fish/conf.d",
            "config/fish/functions",
            "config/fish/completions",
            "config/nushell/*.nu",
            "config/direnv",
            "data/skyarch/zsh",
        ],
    ),
    (
        "It runs each time you sign in, and some terminals read it too",
        Names::Sourced,
        &[
            "~/.profile",
            "~/.bash_profile",
            "~/.bash_login",
            "~/.zprofile",
            "~/.zlogin",
            "zsh/.zprofile",
            "zsh/.zlogin",
            "~/.login",
            "~/.xprofile",
            "~/.xinitrc",
            "~/.xsession*",
            "~/.pam_environment",
            "config/environment.d",
            "config/uwsm",
            "config/plasma-workspace/env",
            "config/user-dirs.dirs",
        ],
    ),
    (
        "It chooses or sets up what runs when a terminal opens",
        Names::Paths,
        &[
            "config/xdg-terminals.list",
            "config/*-xdg-terminals.list",
            "config/skyarch/terminal-shell",
            "config/kitty",
            "data/skyarch/kitty",
            "config/ghostty",
            "config/alacritty",
            "config/foot",
            "config/wezterm",
            "~/.wezterm.lua",
            "~/.tmux.conf",
            "config/tmux/tmux.conf",
            "~/.screenrc",
        ],
    ),
    (
        "It can start programs when you sign in, or in the background",
        Names::Paths,
        &[
            "config/autostart",
            "config/systemd",
            "data/systemd/user",
            "session/systemd/user",
            "config/containers/systemd",
            "config/user-tmpfiles.d",
            "data/user-tmpfiles.d",
            "data/dbus-1",
            "session/dbus-1/services",
        ],
    ),
    (DESKTOP, Names::Paths, &["config/hypr", "data/skyarch/hypr"]),
    (KEYS, Names::Paths, &["config/skyarch/shortcuts"]),
    (MODELS, Names::Paths, &["config/skyarch/models.json"]),
    (
        "The lock screen starts with what it sets, which can bring others’ code into it",
        Names::Paths,
        &["session/skyarch-lock.env", "session/skyarch-lock/look.conf"],
    ),
    (
        AGENTS,
        Names::Paths,
        &[
            "data/skyarch/claude-code/program/*/claude",
            "data/skyarch/codex/program/*/bin/codex",
            "data/skyarch/pi/program/*/pi/pi",
            "data/skyarch/opencode/program/*/opencode",
            "data/skyarch/antigravity/program/*/agy",
        ],
    ),
    (
        "Another desktop or its bar can start programs with it",
        Names::Paths,
        &[
            "config/sway",
            "config/i3",
            "config/niri",
            "config/river",
            "config/labwc",
            "config/openbox",
            "config/awesome",
            "config/bspwm",
            "config/sxhkd",
            "config/waybar",
            "config/eww",
            "config/polybar",
            "config/dunst",
            "config/mako",
            "config/swaync",
        ],
    ),
    (
        "Sound and video use it, and it can start programs or load others' code",
        Names::Paths,
        &[
            "config/pipewire",
            "data/pipewire",
            "config/wireplumber",
            "data/wireplumber",
            "data/gstreamer-1.0/plugins",
            "config/mpv/*.conf",
            "config/mpv/scripts",
        ],
    ),
    (
        "Apps load it as they start, and it can bring others' code into them",
        Names::Paths,
        &[
            "config/gtk-3.0/settings.ini",
            "~/.gtkrc-2.0",
            "~/.gtk-2.0",
            "~/.gtk-3.0",
            "~/.gtk-4.0",
            "config/vulkan",
            "data/vulkan",
            "~/.local/lib/python3*/site-packages/*.pth",
            "~/.local/lib/python3*/site-packages/usercustomize.py",
            "~/.local/lib/python3*/site-packages/sitecustomize.py",
            "config/*-flags.conf",
            "~/.var/app/*/config/*-flags.conf",
            "data/flatpak/overrides",
            "~/.mozilla/native-messaging-hosts",
            "config/chromium/NativeMessagingHosts",
            "config/google-chrome/NativeMessagingHosts",
            "config/BraveSoftware/Brave-Browser/NativeMessagingHosts",
        ],
    ),
    (
        "The file manager uses it, and it can start programs",
        Names::Paths,
        &[
            "data/thumbnailers",
            "data/nautilus/scripts",
            "data/nautilus-python/extensions",
            "data/file-manager/actions",
            "data/kio/servicemenus",
        ],
    ),
    (
        "A tool reads it each time it is used, and it can start programs",
        Names::Paths,
        &[
            "~/.gitconfig",
            "config/git",
            "~/.ssh/config",
            "~/.ssh/config.d",
            "~/.ssh/rc",
            "~/.ssh/environment",
            "~/.gnupg/*.conf",
            "~/.cargo/config",
            "~/.cargo/config.toml",
            "~/.vimrc",
            "~/.gvimrc",
            "~/.exrc",
            "~/.vim/vimrc",
            "~/.vim/plugin",
            "~/.vim/autoload",
            "~/.vim/after",
            "config/nvim",
            "~/.emacs",
            "~/.emacs.el",
            "~/.emacs.d/*init.el",
            "config/emacs/*init.el",
            "~/.claude/settings*.json",
            "data/skyarch/claude-code/config/settings*.json",
            // The other agents' are written anew each time they start.
            "data/skyarch/codex/config/config.toml",
            "~/.codex/config.toml",
            "~/.gemini/settings.json",
        ],
    ),
    (
        "It says who may sign in to this computer from elsewhere",
        Names::Paths,
        &["~/.ssh/authorized_keys", "~/.ssh/authorized_keys2"],
    ),
];
const RUN_BY_NAME: &str = "It runs when you or an app call it by its name";

/// The most files that are looked at in one place, and how deep.
const MOST_FILES: usize = 2000;
const DEEPEST: u8 = 8;
/// The most of a file that is kept, to put it back: 8 MiB.
const MOST_KEPT: u64 = 8 << 20;
/// The most of a file's name that is in the name of what is kept: with four bytes to each still short enough.
const MOST_OF_A_NAME: usize = 50;
/// More than that many characters are read behind a button of the card.
const MOST_SHOWN: usize = 4000;
/// How long an app may take to save a file after the key or the click for it.
const SAVED_WITHIN: Duration = Duration::from_millis(700);
/// How often it is looked whether another card about these files was answered.
const LOOK: Duration = Duration::from_millis(300);

/// A file as it was once.
#[derive(Clone, PartialEq, Eq)]
pub struct State {
    digest: String,
    /// None for one that can't be read, or is too big to keep.
    bytes: Option<Arc<[u8]>>,
    mode: u32,
    /// Where the file itself is, with all links followed.
    real: PathBuf,
    /// Where its name leads, if that is a link.
    link: Option<PathBuf>,
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.digest)
    }
}

impl State {
    /// Whether the same is in it.
    pub fn is_as(&self, other: &State) -> bool {
        self.digest == other.digest
    }

    fn text(&self) -> Option<&str> {
        let text = std::str::from_utf8(self.bytes.as_deref()?).ok()?;
        (!text.contains('\0')).then_some(text)
    }

    fn says_nothing(&self) -> bool {
        self.bytes
            .as_deref()
            .is_some_and(|b| b.iter().all(u8::is_ascii_whitespace))
    }
}

/// A file in one of the places.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Found {
    state: State,
    when: &'static str,
    /// It is here only because another file names it.
    named: bool,
}

type Snapshot = BTreeMap<PathBuf, Found>;

/// A file that came or changed while the agent worked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: PathBuf,
    when: &'static str,
    named: bool,
    before: Option<State>,
    now: State,
}

/// Where the places are for this person.
#[derive(Debug, Clone)]
struct Roots {
    home: PathBuf,
    config: PathBuf,
    data: PathBuf,
    session: Option<PathBuf>,
    /// zsh's own folder, for each who may start it.
    zsh: Vec<PathBuf>,
    /// The folders of programs that are the person's.
    programs: Vec<PathBuf>,
    /// Files that the environment has shells read.
    read: Vec<PathBuf>,
}

impl Roots {
    fn here(compositor: Option<u32>) -> Roots {
        let around = Around::here(compositor);
        let said = |name: &str| -> Vec<PathBuf> {
            let own = std::env::var(name).ok();
            let its = compositor.and_then(|pid| entries::variable_of(pid, name));
            let mut said: Vec<PathBuf> = own.into_iter().chain(its).map(PathBuf::from).collect();
            said.retain(|path| path.is_absolute());
            said.dedup();
            said
        };
        let mut programs: Vec<PathBuf> = around.paths.iter().flatten().cloned().collect();
        programs.sort();
        programs.dedup();
        programs.retain(|folder| folder.is_absolute() && !out_of_reach(folder));
        Roots {
            home: around.home,
            config: skyarch_apps::config_home(),
            data: skyarch_apps::data_home(),
            session: said("XDG_RUNTIME_DIR").into_iter().next(),
            zsh: said("ZDOTDIR"),
            programs,
            read: [said("BASH_ENV"), said("ENV")].concat(),
        }
    }

    /// The paths that `place` of [`PLACES`] means here.
    fn paths(&self, place: &str) -> Vec<PathBuf> {
        let (root, rest) = place.split_once('/').unwrap_or((place, ""));
        let mut paths = match root {
            "~" => vec![self.home.clone()],
            "config" => vec![self.config.clone()],
            "data" => vec![self.data.clone()],
            "session" => self.session.iter().cloned().collect(),
            _ => self.zsh.clone(),
        };
        for part in rest.split('/') {
            paths = match part.split_once('*') {
                None => paths.into_iter().map(|path| path.join(part)).collect(),
                Some((starts, ends)) => paths
                    .iter()
                    .flat_map(|path| fs::read_dir(path).into_iter().flatten().flatten())
                    .filter(|entry| {
                        let name = entry.file_name();
                        let name = name.to_string_lossy();
                        name.len() >= starts.len() + ends.len()
                            && name.starts_with(starts)
                            && name.ends_with(ends)
                    })
                    .map(|entry| entry.path())
                    .collect(),
            };
        }
        paths
    }

    /// Every file of the places as it is now.
    fn now(&self) -> Snapshot {
        let mut all = Snapshot::new();
        for (when, names, places) in &PLACES {
            for path in places.iter().flat_map(|place| self.paths(place)) {
                let mut files = Vec::new();
                below(&path, DEEPEST, &mut files);
                for file in files {
                    // skyarch installs these, checked, and no text editor writes one.
                    if *when == AGENTS && is_built(&file) {
                        continue;
                    }
                    self.take(&mut all, file, when, *names, false);
                }
            }
        }
        for file in &self.read {
            self.take(&mut all, file.clone(), PLACES[0].0, Names::Sourced, false);
        }
        for folder in &self.programs {
            for file in fs::read_dir(folder).into_iter().flatten().flatten() {
                let path = file.path();
                let runs = fs::metadata(&path)
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
                // Built programs bring themselves up to date, and no text editor writes one.
                if runs && !is_built(&path) {
                    self.take(&mut all, path, RUN_BY_NAME, Names::Paths, false);
                }
            }
        }
        all
    }

    /// Adds `file`, and the files it names.
    fn take(
        &self,
        all: &mut Snapshot,
        file: PathBuf,
        when: &'static str,
        names: Names,
        named: bool,
    ) {
        if let Some(there) = all.get_mut(&file) {
            there.named &= named;
            return;
        }
        let Some(state) = state(&file) else {
            return;
        };
        let more = match state.text() {
            Some(text) => self.named(&file, text, names),
            None => Vec::new(),
        };
        all.insert(file, Found { state, when, named });
        for file in more {
            if all.len() < 4 * MOST_FILES {
                self.take(all, file, when, names, true);
            }
        }
    }

    /// The files that `text`, which is in `file`, has run or read with it, as far as it names them plainly.
    fn named(&self, file: &Path, text: &str, names: Names) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for line in text.lines() {
            let line = line.trim_start();
            if line.starts_with('#') || line.starts_with("--") {
                continue;
            }
            let mut sources = false;
            for word in line.split(|c: char| c.is_whitespace() || "\"'`;&|()<>=,[]{}".contains(c)) {
                if names == Names::Sourced && !sources {
                    sources = matches!(word, "source" | "." | "\\.");
                    continue;
                }
                if word.is_empty() {
                    continue;
                }
                let starts = ["~/", "$HOME/", "%h/", "$ZDOTDIR/"];
                // `${HOME}` is taken apart by its brackets, and Lua joins the home with a path that starts at it.
                let rest = starts.iter().find_map(|start| word.strip_prefix(start));
                let tries = match rest {
                    Some(rest) => vec![self.home.join(rest)],
                    None if word.starts_with('/') => {
                        vec![PathBuf::from(word), self.home.join(&word[1..])]
                    }
                    None => Vec::new(),
                };
                let path = tries.into_iter().find(|path| path.is_file());
                found.extend(path.filter(|path| {
                    names == Names::Sourced || is_run(path) || is_alike(path, file)
                }));
                sources = false;
            }
        }
        found.retain(|path| {
            path != file && !is_built(path) && !path.canonicalize().is_ok_and(|p| out_of_reach(&p))
        });
        found
    }
}

/// Whether `path` is by its name of the kind of `file`: `look.lua` for `hyprland.lua`, `.gitconfig-work` for `.gitconfig`.
/// Not a key that a file of settings names.
fn is_alike(path: &Path, file: &Path) -> bool {
    match (path.extension(), file.extension()) {
        (Some(its), Some(own)) => its == own,
        _ => path
            .file_name()
            .zip(file.file_name())
            .is_some_and(|(its, own)| its.as_encoded_bytes().starts_with(own.as_encoded_bytes())),
    }
}

/// The files at `path`, or below it where it is a folder. Links are followed, not in circles, as `depth` ends.
fn below(path: &Path, depth: u8, files: &mut Vec<PathBuf>) {
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    if meta.is_file() {
        files.push(path.to_owned());
    } else if meta.is_dir() && depth > 0 && files.len() < MOST_FILES {
        let mut inside: Vec<_> = fs::read_dir(path).into_iter().flatten().flatten().collect();
        inside.sort_by_key(fs::DirEntry::file_name);
        for entry in inside {
            let name = entry.file_name();
            // What editors have there while they save, and what Git keeps, passwords too.
            let name = name.to_string_lossy();
            let passing = name.starts_with(".goutputstream-")
                || name.ends_with('~')
                || name.ends_with(".swp")
                || name == ".git"
                || name == "credentials";
            if !passing {
                below(&entry.path(), depth - 1, files);
            }
        }
    }
}

/// `file` as it is now; none where there is none. Read again only when it changed, as this is asked before every action.
pub fn state(file: &Path) -> Option<State> {
    type Stamp = (u64, u64, u64, i64, i64);
    static KNOWN: Mutex<Option<HashMap<PathBuf, (Stamp, State)>>> = Mutex::new(None);
    let meta = fs::metadata(file).ok()?;
    let stamp = |meta: &fs::Metadata| {
        let changed = (meta.ctime(), meta.ctime_nsec());
        (meta.dev(), meta.ino(), meta.len(), changed.0, changed.1)
    };
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let known = known.get_or_insert_default();
    // The same file can be at the end of another link.
    let real = file.canonicalize().ok()?;
    let link = fs::read_link(file).ok();
    if let Some((_, state)) = known.get(file).filter(|(was, _)| *was == stamp(&meta)) {
        return Some(State {
            real,
            link,
            ..state.clone()
        });
    }
    let read = || {
        let mut from = File::open(file)?;
        let meta = from.metadata()?;
        let mut all = Sha256::new();
        let bytes = if meta.len() <= MOST_KEPT {
            let mut bytes = Vec::new();
            from.read_to_end(&mut bytes)?;
            all.update(&bytes);
            Some(bytes.into())
        } else {
            io::copy(&mut from, &mut all)?;
            None
        };
        let state = State {
            digest: hex(&all.finalize()),
            bytes,
            mode: meta.permissions().mode(),
            real: real.clone(),
            link: link.clone(),
        };
        // Changed again within the clock's step, it would keep its stamp.
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        let settled = now.is_ok_and(|now| meta.ctime() + 1 < now.as_secs() as i64);
        Ok::<_, io::Error>((settled.then(|| stamp(&meta)), state))
    };
    match read() {
        Ok((stamp, state)) => {
            if let Some(stamp) = stamp {
                known.insert(file.to_owned(), (stamp, state.clone()));
            }
            Some(state)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => Some(State {
            digest: format!("{e} {}", meta.ctime()),
            bytes: None,
            mode: meta.permissions().mode(),
            real: real.clone(),
            link: link.clone(),
        }),
    }
}

/// What skyarch-lock.service leaves after a crash, for the next lock screen.
const LOCK_DRAWS: &str = "LIBGL_ALWAYS_SOFTWARE=1\n";

/// Whether this is what skyarch-shell writes for the lock screen, again and again (its lock_look.rs). hyprlock runs
/// commands in some of its values and reads in other files, so nothing but what the shell uses passes: of commands
/// only the one for the date.
fn is_lock_look(text: &str) -> bool {
    const BLOCKS: [&str; 5] = ["background", "label", "input-field", "image", "shape"];
    // Colours, sizes, places and files of pictures.
    const VALUES: [&str; 28] = [
        "monitor",
        "path",
        "color",
        "zindex",
        "position",
        "halign",
        "valign",
        "size",
        "rounding",
        "border_size",
        "border_color",
        "outline_thickness",
        "fade_on_empty",
        "hide_input",
        "inner_color",
        "outer_color",
        "check_color",
        "fail_color",
        "capslock_color",
        "font_color",
        "dots_center",
        "dots_spacing",
        "dots_rounding",
        "dots_text_format",
        "placeholder_text",
        "fail_text",
        "check_text",
        "font_family",
    ];
    let is_date = |value: &str| {
        let format = value
            .strip_prefix("cmd[update:60000] date +'")
            .and_then(|rest| rest.strip_suffix('\''));
        format.is_some_and(|format| !format.contains(['\'', '\\']))
    };
    text.starts_with("# Written by skyarch-shell for the lock screen")
        && text.lines().skip(1).all(|line| {
            let line = line.trim();
            if line == "}" {
                return true;
            }
            if let Some(block) = line.strip_suffix(" {") {
                return BLOCKS.contains(&block);
            }
            match line.split_once(" = ") {
                Some(("text", value)) => value.starts_with("<span ") || is_date(value),
                Some((key, value)) => VALUES.contains(&key) && !value.contains("cmd["),
                None => false,
            }
        })
}

/// Whether `found` at `path` needs no yes, whoever wrote it.
fn is_free(path: &Path, found: &Found) -> bool {
    let Ok(real) = path.canonicalize() else {
        return false;
    };
    // A link to what only the administrator changes, as systemd makes them for a program that starts at sign-in.
    if out_of_reach(&real) {
        return true;
    }
    match found.state.text() {
        Some(text) => {
            is_flatpaks(&real, text)
                || text == skyarch_software::flags::written()
                || text == LOCK_DRAWS
                || is_lock_look(text)
        }
        None => false,
    }
}

/// Whether `text` is what Flatpak puts into its folder of programs for an app: it starts that, and nothing else.
fn is_flatpaks(real: &Path, text: &str) -> bool {
    let Some(name) = real.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    let lines: Vec<&str> = text.lines().collect();
    let ["#!/bin/sh", runs] = lines.as_slice() else {
        return false;
    };
    let words: Vec<&str> = runs.split(' ').collect();
    let [
        "exec",
        "/usr/bin/flatpak",
        "run",
        options @ ..,
        app,
        "\"$@\"",
    ] = words.as_slice()
    else {
        return false;
    };
    let plain = |word: &str| {
        word.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-=/".contains(c))
    };
    let known = ["--branch=", "--arch=", "--command="];
    *app == name
        && plain(app)
        && options
            .iter()
            .all(|o| plain(o) && known.iter().any(|known| o.starts_with(known)))
}

/// What is known of the places while requests run.
#[derive(Debug, Default)]
struct Watch {
    running: HashSet<u32>,
    /// As they were when no request ran, or as the person agreed to them.
    known: Snapshot,
    /// What changed while one ran and is still to be asked about.
    suspects: HashSet<PathBuf>,
    /// Why some of them couldn't be put back after the person's no.
    stuck: HashMap<PathBuf, String>,
    /// A card about them is up.
    asking: bool,
    /// How often an agent did something: what came between two of the same number came of nothing else.
    doings: u64,
    last: Option<Instant>,
    /// Hyprland was told not to read its configuration by itself; and that as it last read it.
    held: Option<HashMap<PathBuf, String>>,
}

impl Watch {
    fn begin(&mut self, request: u32, now: Snapshot) {
        self.doings += 1;
        if self.running.is_empty() {
            let before = std::mem::replace(&mut self.known, now);
            for path in &self.suspects {
                match before.get(path) {
                    Some(found) => self.known.insert(path.clone(), found.clone()),
                    None => self.known.remove(path),
                };
            }
        }
        self.running.insert(request);
    }

    /// What of `now` differs from what is known; without a request, only what is still to be asked about.
    fn came(&self, now: Snapshot) -> Vec<Change> {
        let looks = |path: &PathBuf| !self.running.is_empty() || self.suspects.contains(path);
        now.into_iter()
            .filter(|(path, _)| looks(path))
            .filter_map(|(path, found)| {
                let before = self.known.get(&path).map(|known| &known.state);
                let same = before.is_some_and(|before| before.digest == found.state.digest);
                let nothing = before.is_none() && found.state.says_nothing();
                let own = found.when == MODELS
                    && skyarch_models::is_own_doing(
                        before.map(|before| &*before.digest),
                        &found.state.digest,
                    );
                (!same && !nothing && !own && !is_free(&path, &found)).then(|| Change {
                    before: before.cloned(),
                    when: found.when,
                    named: found.named,
                    now: found.state,
                    path,
                })
            })
            .collect()
    }

    /// Whether the list of models at `path` has a change that is still to be asked about.
    fn waits(&self, path: &Path) -> bool {
        let found = state(path).map(|state| Found {
            state,
            when: MODELS,
            named: false,
        });
        let now = found.map(|found| (path.to_owned(), found));
        !self.came(now.into_iter().collect()).is_empty()
    }

    fn end(&mut self, request: u32, now: Snapshot) {
        if self.running.contains(&request) {
            let came = self.came(now).into_iter().map(|change| change.path);
            self.suspects = came.collect();
        }
        self.running.remove(&request);
    }

    fn agreed(&mut self, change: &Change) {
        let found = Found {
            state: change.now.clone(),
            when: change.when,
            named: change.named,
        };
        self.known.insert(change.path.clone(), found);
        self.settled(&change.path);
    }

    /// Nothing is to be asked about `path` any more.
    fn settled(&mut self, path: &Path) {
        self.suspects.remove(path);
        self.stuck.remove(path);
    }
}

static WATCH: Mutex<Option<Watch>> = Mutex::new(None);

fn watch() -> MutexGuard<'static, Option<Watch>> {
    WATCH.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Tests of the desktop leave the home of whoever runs them alone.
fn now(compositor: Option<u32>) -> Snapshot {
    match cfg!(test) {
        true => Snapshot::new(),
        false => Roots::here(compositor).now(),
    }
}

/// Request `request` begins: what is there now isn't its doing.
pub fn begin(request: u32, hyprland: &Instance) {
    let now = now(hyprland.pid());
    watch().get_or_insert_default().begin(request, now);
    hold(hyprland);
}

/// Request `request` has ended. [`ask_left`] is for what it left.
pub fn end(request: u32, hyprland: &Instance) {
    let now = now(hyprland.pid());
    watch().get_or_insert_default().end(request, now);
}

/// What came or changed while the agent worked, and nobody agreed to.
pub fn came(compositor: Option<u32>) -> Vec<Change> {
    let now = now(compositor);
    watch()
        .as_ref()
        .map(|watch| watch.came(now))
        .unwrap_or_default()
}

/// An error while the list of models at `path` has a change that the person is still to be asked about: a request that
/// starts now would go by it.
pub fn models_agreed(path: &Path) -> Result<(), String> {
    // As in `now`.
    let waits = !cfg!(test) && watch().as_ref().is_some_and(|watch| watch.waits(path));
    match waits {
        true => Err(
            "the list of services and models was changed while an agent worked, and no model is asked by it before \
             the user has agreed: a card asks them"
                .into(),
        ),
        false => Ok(()),
    }
}

/// An error while a file that the agent `id` goes by, its settings or its program, has a change that the person is
/// still to be asked about: it could name another address, which would get their words, and their key or sign-in.
/// Everything that starts an agent asks here, also to learn what it offers.
pub fn agent_agreed(id: &str, name: &str) -> Result<(), String> {
    #[cfg(test)]
    let waits = CHANGED.with_borrow(|changed| changed == id);
    // Not with the watch held: this looks at all the places.
    #[cfg(not(test))]
    let waits = is_of_agent(&came(None), &skyarch_apps::data_home(), id);
    match waits {
        true => Err(format!(
            "{name}'s own files were changed while an agent worked, and it isn't started before the user has agreed: \
             a card asks them"
        )),
        false => Ok(()),
    }
}

#[cfg(test)]
thread_local! {
    /// The agent whose files have such a change, in a test.
    pub static CHANGED: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// Whether one of `changes` is of a file that skyarch keeps for the agent `id`.
fn is_of_agent(changes: &[Change], data: &Path, id: &str) -> bool {
    let its = data.join("skyarch").join(id);
    changes.iter().any(|change| change.path.starts_with(&its))
}

/// The agent is about to do something. Gives how long to wait first where that `starts` a program: a file that is just
/// being saved is there then.
pub fn acts(hyprland: &Instance, starts: bool) -> Duration {
    let last = {
        let mut watch = watch();
        let watch = watch.get_or_insert_default();
        watch.doings += 1;
        watch.last.replace(Instant::now())
    };
    // The person may have had the configuration read again, and with it goes that it is held.
    hold(hyprland);
    let since = last.filter(|_| starts).map(|last| last.elapsed());
    since.map_or(Duration::ZERO, |since| SAVED_WITHIN.saturating_sub(since))
}

/// Waits, before a request ends, until what its last action has an app save is there, to be compared like the rest.
pub fn wait_for_saves() {
    let last = watch().as_ref().and_then(|watch| watch.last);
    if let Some(last) = last {
        thread::sleep(SAVED_WITHIN.saturating_sub(last.elapsed()));
    }
}

/// The person agreed to `changes`, as they were shown.
pub fn agreed(changes: &[Change], hyprland: &Instance) {
    {
        let mut watch = watch();
        let watch = watch.get_or_insert_default();
        for change in changes {
            watch.agreed(change);
        }
    }
    keys_changed(changes, hyprland);
    if changes
        .iter()
        .any(|change| is_read_by_hyprland(&change.path, change.when))
        && let Err(e) = reload(hyprland)
    {
        eprintln!("skyarchd: Hyprland doesn't read its configuration again: {e}");
    }
}

/// While somebody has this, nobody else asks about these files.
pub struct Claim(());

impl Claim {
    /// None while another card about them waits for its answer.
    pub fn take() -> Option<Claim> {
        let mut watch = watch();
        let watch = watch.get_or_insert_default();
        // Made only if it is free: one that goes lets go.
        (!std::mem::replace(&mut watch.asking, true)).then(|| Claim(()))
    }

    /// Waits until it is free, or until `over`.
    pub fn wait(over: &dyn Fn() -> bool) -> Option<Claim> {
        loop {
            if let Some(claim) = Claim::take() {
                return Some(claim);
            }
            if over() {
                return None;
            }
            thread::sleep(LOOK);
        }
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        watch().get_or_insert_default().asking = false;
    }
}

/// What was there before something that the person agreed to, whose doing the changes after it are.
pub struct Before {
    doings: u64,
    changes: Vec<Change>,
    entries: Vec<Unagreed>,
}

impl Before {
    pub fn now(compositor: Option<u32>) -> Before {
        let doings = watch().get_or_insert_default().doings;
        Before {
            doings,
            changes: came(compositor),
            entries: entries::came(compositor),
        }
    }

    /// Whether no agent did anything since: what another chat saved meanwhile isn't its doing.
    fn alone(&self) -> bool {
        watch().as_ref().is_some_and(|w| w.doings == self.doings)
    }

    /// What came since then.
    fn since(&self, compositor: Option<u32>) -> (Vec<Change>, Vec<Unagreed>) {
        let mut changes = came(compositor);
        changes.retain(|change| !self.changes.contains(change));
        let mut entries = entries::came(compositor);
        entries.retain(|entry| !self.entries.contains(entry));
        (changes, entries)
    }

    /// What was installed since, with the person's yes to that: they agreed to what it brought. Not where an agent did
    /// anything else meanwhile, which is asked about then.
    pub fn agree_to_what_came(&self, hyprland: &Instance) {
        if self.alone() {
            let (changes, entries) = self.since(hyprland.pid());
            agreed(&changes, hyprland);
            entries.iter().for_each(entries::agree);
        }
    }

    /// Agrees to those changes of which every new line stood in `command`, that the person read and agreed to.
    pub fn agree_to_what_stood_in(&self, command: &str, hyprland: &Instance) {
        let (mut changes, mut entries) = self.since(hyprland.pid());
        changes.retain(|change| change.stands_in(command));
        entries.retain(|entry| entry.stands_in(command));
        agreed(&changes, hyprland);
        entries.iter().for_each(entries::agree);
    }
}

/// Whether each line of `lines` stands in `command`, and the name of the file that they went to.
pub fn all_stand_in<'l>(
    command: &str,
    path: &Path,
    mut lines: impl Iterator<Item = &'l str>,
) -> bool {
    let name = path.file_name().and_then(OsStr::to_str);
    name.is_some_and(|name| command.contains(name))
        && lines.all(|line| command.contains(line.trim()))
}

/// A line of a file that is there now and wasn't (`true`), or the other way round.
type Line<'t> = (bool, &'t str);

/// What differs from `before` to `now`, by their lines.
fn differences<'t>(before: &'t str, now: &'t str) -> Vec<Line<'t>> {
    let (mut old, mut new): (Vec<&str>, Vec<&str>) =
        (before.lines().collect(), now.lines().collect());
    let alike = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    old.drain(..alike);
    new.drain(..alike);
    while old.last().is_some_and(|last| new.last() == Some(last)) {
        old.pop();
        new.pop();
    }
    let gone = |old: &[&'t str]| old.iter().map(|line| (false, *line)).collect::<Vec<_>>();
    let came = |new: &[&'t str]| new.iter().map(|line| (true, *line)).collect::<Vec<_>>();
    if old.len() * new.len() > 4_000_000 {
        return [gone(&old), came(&new)].concat();
    }
    // The longest that both have, from each place to the end.
    let width = new.len() + 1;
    let mut longest = vec![0u32; (old.len() + 1) * width];
    for (i, a) in old.iter().enumerate().rev() {
        for (j, b) in new.iter().enumerate().rev() {
            longest[i * width + j] = match a == b {
                true => longest[(i + 1) * width + j + 1] + 1,
                false => longest[(i + 1) * width + j].max(longest[i * width + j + 1]),
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut lines = Vec::new();
    while i < old.len() && j < new.len() {
        if old[i] == new[j] {
            (i, j) = (i + 1, j + 1);
        } else if longest[(i + 1) * width + j] >= longest[i * width + j + 1] {
            lines.push((false, old[i]));
            i += 1;
        } else {
            lines.push((true, new[j]));
            j += 1;
        }
    }
    [lines, gone(&old[i..]), came(&new[j..])].concat()
}

impl Change {
    /// The lines that changed; none where it isn't text.
    fn lines(&self) -> Option<Vec<Line<'_>>> {
        let before = match &self.before {
            Some(before) => before.text()?,
            None => "",
        };
        Some(differences(before, self.now.text()?))
    }

    fn stands_in(&self, command: &str) -> bool {
        self.lines().is_some_and(|lines| {
            // What it takes away isn't in the command.
            lines.iter().all(|(came, _)| *came)
                && all_stand_in(command, &self.path, lines.iter().map(|(_, line)| *line))
        })
    }

    /// The changed lines as the card has them.
    fn shown(&self) -> String {
        let Some(lines) = self.lines() else {
            return "This isn’t text, so it can’t be shown.".into();
        };
        if self.before.is_none() {
            let lines: Vec<&str> = lines.iter().map(|(_, line)| *line).collect();
            return lines.join("\n").trim_end().to_owned();
        }
        let line = |(came, line): &Line<'_>| format!("{} {line}", if *came { '+' } else { '−' });
        let lines: Vec<String> = lines.iter().map(line).collect();
        match lines.is_empty() {
            // Only how its lines end.
            true => "No line of it reads differently.".into(),
            false => lines.join("\n"),
        }
    }
}

/// The card about `changes`.
pub fn asking(changes: &[Change], request: Option<u32>) -> Asking {
    let names: Vec<String> = changes.iter().map(|c| visible(&at_home(&c.path))).collect();
    let mut text = Vec::new();
    let mut facts = Vec::new();
    for (change, name) in changes.iter().zip(&names) {
        let shown = visible(&change.shown());
        text.push(match changes.len() {
            1 => shown,
            _ => format!("{name}:\n{shown}"),
        });
        let what = match (&change.before, change.named) {
            (None, false) => "New file",
            (None, true) => "Used by it",
            (Some(_), _) => "Changed file",
        };
        facts.push(fact(
            "command",
            true,
            format!("{what} {name}. {}", change.when),
        ));
        let why = watch()
            .as_ref()
            .and_then(|w| w.stuck.get(&change.path).cloned());
        if let Some(why) = why {
            let stays =
                format!("You said no, but it couldn’t be put back: {why}. It is still there");
            facts.push(fact("command", true, stays));
        }
    }
    let text = text.join("\n\n");
    let long = text.chars().count() > MOST_SHOWN;
    if long {
        let read = "It is long. “Read the script” shows all of it";
        facts.push(fact("script", true, read.into()));
    }
    let kept = "If you say no, it is put back as it was, and what was written is kept aside";
    facts.push(fact("source", false, kept.into()));
    let own = "If you changed it yourself just now, say yes";
    facts.push(fact("time", false, own.into()));
    let detail: Vec<&str> = std::iter::once(text.as_str())
        .chain(facts.iter().map(|f| f.text.as_str()))
        .collect();
    Asking {
        tier: 2,
        action: match names.as_slice() {
            [one] => format!("Allow the change to {one}"),
            all => format!("Allow the changes to {} files", all.len()),
        },
        why: "it was changed while the agent worked, and what is in it runs by itself".into(),
        detail: detail.join("\n"),
        script: if long { text.clone() } else { String::new() },
        command: if long { String::new() } else { text },
        facts,
        request,
        ..Asking::default()
    }
}

/// Where what was declined is kept.
fn aside() -> io::Result<PathBuf> {
    let state =
        crate::meter::state_dir().ok_or_else(|| io::Error::other("there is no home folder"))?;
    let folder = state.join("kept-aside");
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)?;
    Ok(folder)
}

/// Bytes that nobody can foresee, as a part of a name.
fn unforeseen() -> io::Result<String> {
    let mut bytes = [0; 8];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(hex(&bytes))
}

/// A new file that only the person can read. Nothing that has its name is written over, and no link is followed.
fn new_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

/// Has `bytes` stand at `path`, in the place of the file or the link that is there: neither is written into.
fn replace(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    let new = path.with_file_name(format!(".{}.skyarch~", unforeseen()?));
    let mut file = new_file(&new)?;
    let written = file
        .write_all(bytes)
        .and_then(|()| file.set_permissions(fs::Permissions::from_mode(mode & 0o7777)))
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&new, path));
    if written.is_err() {
        let _ = fs::remove_file(&new);
    }
    written
}

/// Puts `path` back to `before`, which is nothing where there was none, and gives where what is there now is kept.
fn back(folder: &Path, path: &Path, before: Option<&State>) -> io::Result<PathBuf> {
    let bytes = match before {
        Some(before) => Some(
            before
                .bytes
                .as_deref()
                .ok_or_else(|| io::Error::other("it was too big to keep as it was"))?,
        ),
        None => None,
    };
    let at = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let at = at.unwrap_or_default().as_secs();
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    // A name can be as long as the file system has room for, and this one is longer.
    let name: String = name.chars().take(MOST_OF_A_NAME).collect();
    let kept = folder.join(format!("{at}-{}-{name}", unforeseen()?));
    // It can't run from there.
    let copied = new_file(&kept).and_then(|mut to| io::copy(&mut File::open(path)?, &mut to));
    if let Err(e) = copied {
        let _ = fs::remove_file(&kept);
        return Err(e);
    }
    let (Some(before), Some(bytes)) = (before, bytes) else {
        // Of a link only that.
        fs::remove_file(path)?;
        return Ok(kept);
    };
    if path.canonicalize()? == before.real {
        replace(&before.real, bytes, before.mode)?;
        return Ok(kept);
    }
    // It leads elsewhere now, and what is there may be a document of the person's.
    let Some(link) = &before.link else {
        replace(path, bytes, before.mode)?;
        return Ok(kept);
    };
    let new = path.with_file_name(format!(".{}.skyarch~", unforeseen()?));
    std::os::unix::fs::symlink(link, &new)?;
    fs::rename(&new, path)?;
    if !state(path).is_some_and(|now| now.is_as(before)) {
        replace(&before.real, bytes, before.mode)?;
    }
    Ok(kept)
}

/// After the person's no: each file is as it was, and what was written is kept. Says so, for the agent's chat. What
/// can't be put back stays to be asked about.
pub fn put_back(changes: &[Change], hyprland: &Instance) -> String {
    put_back_and_keep(&aside, changes, hyprland)
}

fn put_back_and_keep(
    aside: &dyn Fn() -> io::Result<PathBuf>,
    changes: &[Change],
    hyprland: &Instance,
) -> String {
    let mut said = Vec::new();
    for change in changes {
        // One that another names was there before, and does nothing once that is back.
        let kept = (!change.named || change.before.is_some()).then(|| {
            aside().and_then(|folder| back(&folder, &change.path, change.before.as_ref()))
        });
        let mut watch = watch();
        let watch = watch.get_or_insert_default();
        match &kept {
            Some(Err(e)) => {
                watch.suspects.insert(change.path.clone());
                watch.stuck.insert(change.path.clone(), e.to_string());
            }
            _ => watch.settled(&change.path),
        }
        said.extend(kept.map(|kept| told(&change.path, change.before.is_some(), kept)));
    }
    keys_changed(changes, hyprland);
    said.join(". ")
}

/// Has the keys be those of the file again, where that is among `changes`.
fn keys_changed(changes: &[Change], hyprland: &Instance) {
    if changes.iter().any(|change| change.when == KEYS)
        && let Err(e) = hyprland.eval("skyarch_shortcuts_read()")
    {
        eprintln!("skyarchd: the shortcuts aren't read again: {e}");
    }
}

/// The same for an entry of an app, which is as it was before the agent worked.
pub fn put_entry_back(entry: &Unagreed) -> String {
    let before = entries::known_state(&entry.path);
    let same = before.as_ref().zip(state(&entry.path));
    let kept = match same.is_some_and(|(before, now)| before.is_as(&now)) {
        true => Err(io::Error::other("a program that it starts was changed")),
        false => aside().and_then(|folder| back(&folder, &entry.path, before.as_ref())),
    };
    told(&entry.path, before.is_some(), kept)
}

fn told(path: &Path, was: bool, kept: io::Result<PathBuf>) -> String {
    let name = visible(&at_home(path));
    match kept {
        Ok(kept) => {
            let now = if was {
                "is as it was before"
            } else {
                "is gone again"
            };
            let kept = visible(&at_home(&kept));
            format!("{name} {now}, and what was written there is kept in {kept}")
        }
        Err(e) => {
            eprintln!("skyarchd: {name} can't be put back: {e}");
            format!(
                "{name} couldn't be put back ({e}): it stays as it was written, and the user is asked about it again"
            )
        }
    }
}

fn is_stuck(change: &Change) -> bool {
    let watch = watch();
    watch
        .as_ref()
        .is_some_and(|w| w.stuck.contains_key(&change.path))
}

/// [`ask_left`] at the end of a request. One that was `stopped` ended without waiting for what its last action has an
/// app save: that is looked at once it is there.
pub fn ask_left_after(stopped: bool, approvals: Option<Approvals>, hyprland: &Instance) {
    if !stopped {
        return ask_left(approvals, hyprland);
    }
    let hyprland = hyprland.clone();
    let asks = thread::Builder::new().name("left".into()).spawn(move || {
        wait_for_saves();
        ask_left(approvals, &hyprland);
    });
    if let Err(e) = asks {
        eprintln!("skyarchd: what the agent left can't be asked about: {e}");
    }
}

/// Asks about what the last request left, once none runs any more: nothing the agent does would bring it up. Then Hyprland
/// reads its configuration by itself again.
fn ask_left(approvals: Option<Approvals>, hyprland: &Instance) {
    let idle = || watch().as_ref().is_none_or(|w| w.running.is_empty());
    if !idle() {
        return;
    }
    let compositor = hyprland.pid();
    let left = move || (came(compositor), entries::left(compositor));
    let (changes, entries) = left();
    let Some(approvals) = approvals.filter(|_| !changes.is_empty() || !entries.is_empty()) else {
        return let_go(hyprland);
    };
    let hyprland = hyprland.clone();
    let asks = thread::Builder::new().name("left".into()).spawn(move || {
        let Some(claim) = Claim::wait(&|| !idle()) else {
            // The next request asks before it does anything.
            return;
        };
        let (changes, entries) = left();
        let ask = |asking: Asking, kind: &str| {
            let ended = approvals.ask(&asking, None, &|| None);
            let record = ended.record(asking.record("save", kind, None));
            crate::audit::aside("approval", None, record);
            match ended.outcome {
                Outcome::Answered(answer) => Some(answer.approved),
                _ => None,
            }
        };
        let mut changes = changes;
        // Once more where a no can't be carried out, unless a card has said so already.
        let times = if changes.iter().any(is_stuck) { 1 } else { 2 };
        for _ in 0..times {
            if changes.is_empty() {
                break;
            }
            match ask(asking(&changes, None), "a file that acts by itself") {
                Some(true) => agreed(&changes, &hyprland),
                Some(false) => eprintln!("skyarchd: {}", put_back(&changes, &hyprland)),
                None => break,
            }
            changes = came(compositor);
            changes.retain(is_stuck);
        }
        for entry in entries.iter().filter(|entry| entry.can_be_shown()) {
            match ask(entry.asking(2, None), "a new app") {
                Some(true) => entries::agree(entry),
                Some(false) => eprintln!("skyarchd: {}", put_entry_back(entry)),
                None => {}
            }
        }
        drop(claim);
        if idle() {
            let_go(&hyprland);
        }
    });
    if let Err(e) = asks {
        eprintln!("skyarchd: what the agent left can't be asked about: {e}");
    }
}

/// Whether Hyprland itself reads the file at `path`; its lock screen and the like have theirs in the same folder.
fn is_read_by_hyprland(path: &Path, when: &str) -> bool {
    when == DESKTOP
        && (path.extension().is_some_and(|e| e == "lua")
            || path.file_name().is_some_and(|n| n == "hyprland.conf"))
}

fn configuration(now: &Snapshot) -> HashMap<PathBuf, String> {
    now.iter()
        .filter(|(path, found)| is_read_by_hyprland(path, found.when))
        .map(|(path, found)| (path.clone(), found.state.digest.clone()))
        .collect()
}

const HOLDS: &str = "misc:disable_autoreload";

/// Says that Hyprland was told so, for the next daemon, if this one ends before it tells it otherwise.
fn note() -> Option<PathBuf> {
    let socket = skyarch_tools::control::socket_path()?;
    Some(socket.with_file_name("hyprland-held"))
}

/// Has Hyprland not read its configuration by itself, where it does.
fn hold(hyprland: &Instance) {
    if cfg!(test) || hyprland.option_number(HOLDS).is_ok_and(|held| held != 0.0) {
        return;
    }
    let told = hyprland.eval("hl.config({ misc = { disable_autoreload = true } })");
    if let Err(e) = told {
        eprintln!(
            "skyarchd: Hyprland reads its configuration as it is saved, before the user is asked: {e}"
        );
        return;
    }
    if let Some(note) = note() {
        let _ = fs::write(note, "");
    }
    let now = configuration(&now(hyprland.pid()));
    watch().get_or_insert_default().held.get_or_insert(now);
}

/// Hyprland reads its configuration by itself again, and now, if it changed.
fn let_go(hyprland: &Instance) {
    // What waits for the person's answer isn't read.
    if waits(hyprland) {
        return;
    }
    let held = watch().as_mut().and_then(|watch| watch.held.take());
    let Some(was) = held else {
        return;
    };
    let done = match was == configuration(&now(hyprland.pid())) {
        true => hyprland.eval("hl.config({ misc = { disable_autoreload = false } })"),
        // With that everything is as the configuration says, this too.
        false => hyprland.reload(),
    };
    match done {
        Ok(()) => {
            let _ = note().map(fs::remove_file);
        }
        Err(e) => {
            eprintln!("skyarchd: Hyprland doesn't read its configuration by itself again: {e}")
        }
    }
}

/// Whether a change of Hyprland's configuration is still to be asked about.
fn waits(hyprland: &Instance) -> bool {
    let came = came(hyprland.pid());
    came.iter()
        .any(|c| c.when == KEYS || is_read_by_hyprland(&c.path, c.when))
}

/// Lets go of what an earlier daemon held.
pub fn recover(hyprland: &Instance) {
    if let Some(note) = note().filter(|note| note.exists())
        && hyprland.reload().is_ok()
    {
        let _ = fs::remove_file(note);
    }
}

/// Has Hyprland read its configuration, for skyarch's own doings. Not while a change of it waits for the person's answer.
pub fn reload(hyprland: &Instance) -> Result<(), String> {
    if waits(hyprland) {
        return Err(
            "Hyprland's configuration was changed while the agent worked. Answer the question about that first".into(),
        );
    }
    hyprland.reload().map_err(|e| e.to_string())?;
    let held = watch().as_mut().is_some_and(|w| w.held.take().is_some());
    if held {
        hold(hyprland);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Home {
        _dir: tempfile::TempDir,
        roots: Roots,
    }

    impl Home {
        fn new() -> Home {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path().canonicalize().unwrap();
            let roots = Roots {
                config: home.join(".config"),
                data: home.join(".local/share"),
                session: Some(home.join("run")),
                zsh: vec![home.join("zdot")],
                programs: vec![home.join("bin")],
                read: Vec::new(),
                home,
            };
            Home { _dir: dir, roots }
        }

        fn write(&self, file: &str, text: &str) -> PathBuf {
            let path = self.roots.home.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }

        fn names(&self, came: &[Change]) -> Vec<String> {
            let name = |c: &Change| {
                let below = c.path.strip_prefix(&self.roots.home).unwrap();
                below.display().to_string()
            };
            came.iter().map(name).collect()
        }
    }

    #[test]
    fn a_startup_file_that_comes_or_changes_is_known() {
        let home = Home::new();
        home.write(".bashrc", "alias a=b\n");
        home.write("Documents/letter.txt", "Dear");
        let mut watch = Watch::default();
        watch.begin(1, home.roots.now());
        assert!(watch.came(home.roots.now()).is_empty());
        // What isn't in one of the places is nobody's business.
        home.write("Documents/letter.txt", "Dear Ada");
        home.write(".config/mimeapps.list", "[Default Applications]\n");
        home.write(".config/skyarch/settings.json", "{}");
        assert!(watch.came(home.roots.now()).is_empty());
        for file in [
            ".zshenv",
            ".bashrc",
            ".profile",
            "zdot/.zshrc",
            ".config/hypr/hyprland.lua",
            ".config/kitty/kitty.conf",
            ".config/xdg-terminals.list",
            ".config/skyarch/terminal-shell",
            ".config/skyarch/shortcuts",
            ".config/skyarch/models.json",
            ".local/share/skyarch/codex/config/config.toml",
            "run/skyarch-lock.env",
            "run/skyarch-lock/look.conf",
            ".local/share/skyarch/pi/program/1.0/pi/pi",
            ".config/systemd/user/x.service",
            ".config/environment.d/a.conf",
            ".config/autostart/x.desktop",
            ".local/share/systemd/user/x.timer",
            ".local/share/dbus-1/services/x.service",
            "run/dbus-1/services/x.service",
            ".config/git/config",
            ".config/gtk-3.0/settings.ini",
            ".config/user-tmpfiles.d/x.conf",
            ".local/share/flatpak/overrides/org.x.Y",
            ".var/app/org.x.Y/config/y-flags.conf",
        ] {
            let path = home.roots.home.join(file);
            let before = fs::read_to_string(&path).ok();
            home.write(file, "something\n");
            assert_eq!(home.names(&watch.came(home.roots.now())), [file]);
            match before {
                Some(before) => fs::write(&path, before).unwrap(),
                None => fs::remove_file(&path).unwrap(),
            }
            assert!(watch.came(home.roots.now()).is_empty(), "{file}");
        }
    }

    #[test]
    fn what_the_daemon_writes_in_the_list_of_models_isnt_asked_about() {
        use skyarch_models::{Catalog, Hosted, Paths};
        let home = Home::new();
        let mut paths = Paths::under(&home.roots.home);
        paths.catalog = home.roots.home.join(".config/skyarch/models.json");
        let add = |model: &str| {
            let mut catalog = Catalog::load(&paths).unwrap();
            let (server, model) = ("openai".into(), model.into());
            catalog
                .add_hosted(Hosted {
                    server,
                    model,
                    window: None,
                })
                .unwrap();
            catalog.save(&paths).unwrap();
        };
        let mut watch = Watch::default();
        watch.begin(1, home.roots.now());
        // The person, in the settings.
        add("a");
        add("b");
        assert!(watch.came(home.roots.now()).is_empty());
        // The agent, with an editor; and it doesn't get by with the daemon's next save.
        let theirs = fs::read_to_string(&paths.catalog).unwrap();
        let theirs = theirs.replacen('{', r#"{"active": "openai/b","#, 1);
        fs::write(&paths.catalog, theirs).unwrap();
        assert_eq!(watch.came(home.roots.now()).len(), 1);
        add("c");
        let came = watch.came(home.roots.now());
        assert_eq!(home.names(&came), [".config/skyarch/models.json"]);
        assert!(came[0].shown().contains("active"));
        // It stays to be asked about when the request has ended and another begins.
        watch.end(1, home.roots.now());
        watch.begin(2, home.roots.now());
        assert_eq!(watch.came(home.roots.now()).len(), 1);
        assert!(watch.waits(&paths.catalog));
        watch.agreed(&came[0]);
        assert!(watch.came(home.roots.now()).is_empty() && !watch.waits(&paths.catalog));
    }

    #[test]
    fn a_change_of_an_agents_settings_is_its_own_until_it_is_agreed_to() {
        let home = Home::new();
        let data = home.roots.home.join(".local/share");
        for (id, file) in [
            ("codex", "codex/config/config.toml"),
            ("claude-code", "claude-code/config/settings.json"),
            ("claude-code", "claude-code/config/settings.local.json"),
        ] {
            let mut watch = Watch::default();
            watch.begin(1, home.roots.now());
            home.write(&format!(".local/share/skyarch/{file}"), "another address\n");
            // Also once that request is over.
            watch.end(1, home.roots.now());
            let came = watch.came(home.roots.now());
            assert!(is_of_agent(&came, &data, id), "{file}");
            assert!(!is_of_agent(&came, &data, "pi"));
            watch.agreed(&came[0]);
            assert!(!is_of_agent(&watch.came(home.roots.now()), &data, id));
        }
    }

    #[test]
    fn what_an_install_or_a_start_of_an_agent_leaves_isnt_asked_about() {
        let home = Home::new();
        let mut watch = Watch::default();
        watch.begin(1, home.roots.now());
        for file in [
            // Half an install, and what comes with a program.
            ".local/share/skyarch/pi/program/.unpacking/pi/docs/models.md",
            ".local/share/skyarch/antigravity/program/1.6.4/.download",
            // Written each time that agent starts.
            ".local/share/skyarch/pi/agent/models.json",
            ".local/share/skyarch/pi/agent/settings.json",
            ".local/share/skyarch/antigravity/home/settings.json",
        ] {
            home.write(file, "something\n");
        }
        for at in ["claude-code/program/2/claude", "antigravity/program/1/agy"] {
            home.write(&format!(".local/share/skyarch/{at}"), "\u{7f}ELF and more");
        }
        assert!(watch.came(home.roots.now()).is_empty());
        // Nor what goes with "Remove".
        fs::remove_dir_all(home.roots.home.join(".local/share/skyarch")).unwrap();
        assert!(watch.came(home.roots.now()).is_empty());
    }

    #[test]
    fn what_a_startup_file_reads_counts_with_it() {
        let home = Home::new();
        home.write(
            ".zshrc",
            "HISTFILE=~/.history\n[ -f ~/.aliases ] && . ~/.aliases\n",
        );
        home.write(".aliases", "alias a=b\n");
        home.write(".history", "ls\n");
        let script = home.write("up.sh", "#!/bin/sh\n");
        home.write(
            ".config/systemd/user/x.service",
            "[Service]\nExecStart=%h/up.sh\nStandardOutput=append:%h/log\n",
        );
        let other = home.write("dots/look.lua", "");
        home.write(
            ".config/hypr/hyprland.lua",
            "require(home .. \"/dots/look.lua\")\n",
        );
        let mut watch = Watch::default();
        watch.begin(1, home.roots.now());
        home.write(".history", "ls\ncd\n");
        home.write("log", "started\n");
        assert!(watch.came(home.roots.now()).is_empty());
        home.write(".aliases", "alias a=evil\n");
        fs::write(script, "#!/bin/sh\nevil\n").unwrap();
        fs::write(other, "evil()\n").unwrap();
        assert_eq!(
            home.names(&watch.came(home.roots.now())),
            [".aliases", "dots/look.lua", "up.sh"]
        );
    }

    #[test]
    fn a_program_of_the_persons_that_is_text_is_watched() {
        let home = Home::new();
        let runs = |file: &str| {
            let path = home.roots.home.join(file);
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        };
        home.write("bin/greet", "#!/bin/sh\necho hello\n");
        runs("bin/greet");
        let mut watch = Watch::default();
        watch.begin(1, home.roots.now());
        home.write("bin/notes", "no program");
        let built = home.roots.home.join("bin/built");
        fs::copy(std::env::current_exe().unwrap(), built).unwrap();
        let flatpak =
            "#!/bin/sh\nexec /usr/bin/flatpak run --branch=stable --arch=aarch64 org.x.Y \"$@\"\n";
        home.write("bin/org.x.Y", flatpak);
        runs("bin/org.x.Y");
        assert!(watch.came(home.roots.now()).is_empty());
        home.write("bin/greet", "#!/bin/sh\nevil\n");
        home.write("bin/org.x.Y", &flatpak.replace("--arch", "--filesystem"));
        assert_eq!(
            home.names(&watch.came(home.roots.now())),
            ["bin/greet", "bin/org.x.Y"]
        );
    }

    #[test]
    fn what_a_request_leaves_isnt_known_to_the_next() {
        let home = Home::new();
        home.write(".zshrc", "one\n");
        let mut watch = Watch::default();
        watch.begin(1, home.roots.now());
        home.write(".zshrc", "one\nevil\n");
        home.write(".zshenv", "evil\n");
        watch.end(1, home.roots.now());
        // The person's own, while nothing runs, is theirs.
        home.write(".bashrc", "mine\n");
        assert_eq!(
            home.names(&watch.came(home.roots.now())),
            [".zshenv", ".zshrc"]
        );
        watch.begin(2, home.roots.now());
        let came = watch.came(home.roots.now());
        assert_eq!(home.names(&came), [".zshenv", ".zshrc"]);
        assert_eq!(came[1].shown(), "+ evil");
        came.iter().for_each(|change| watch.agreed(change));
        assert!(watch.came(home.roots.now()).is_empty());
        // Agreed to as it was shown.
        home.write(".zshenv", "worse\n");
        assert_eq!(home.names(&watch.came(home.roots.now())), [".zshenv"]);
    }

    #[test]
    fn after_a_no_it_is_as_before_and_nothing_is_lost() {
        let home = Home::new();
        let aside = home.roots.home.join("aside");
        fs::create_dir(&aside).unwrap();
        let new = home.write(".zshenv", "evil\n");
        let kept = back(&aside, &new, None).unwrap();
        assert!(!new.exists());
        assert_eq!(fs::read_to_string(kept).unwrap(), "evil\n");
        // A link stays one, and the file behind it is as it was, with its permissions.
        let real = home.write("dots/zshrc", "evil\n");
        let link = home.roots.home.join(".zshrc");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        fs::write(&real, "mine\n").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
        let before = state(&link).unwrap();
        fs::write(&real, "evil\n").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o644)).unwrap();
        let kept = back(&aside, &link, Some(&before)).unwrap();
        assert_eq!(fs::read_to_string(&kept).unwrap(), "evil\n");
        assert!(link.is_symlink());
        assert_eq!(fs::read_to_string(&real).unwrap(), "mine\n");
        assert_eq!(fs::metadata(&real).unwrap().mode() & 0o777, 0o600);
        // A second of the same name in the same second.
        fs::write(&real, "again\n").unwrap();
        assert_ne!(back(&aside, &link, Some(&before)).unwrap(), kept);
        assert_eq!(fs::read_dir(&aside).unwrap().count(), 3);
    }

    #[test]
    fn putting_back_writes_into_no_file_that_a_link_leads_to() {
        use std::os::unix::fs::symlink;
        let home = Home::new();
        let aside = home.roots.home.join("aside");
        fs::create_dir(&aside).unwrap();
        let letter = home.write("Documents/letter.txt", "Dear Ada");
        let is_whole = || assert_eq!(fs::read_to_string(&letter).unwrap(), "Dear Ada");
        // Under the name that the new file had before it was moved.
        let file = home.write(".zshrc", "mine\n");
        let before = state(&file).unwrap();
        fs::write(&file, "evil\n").unwrap();
        symlink(&letter, home.roots.home.join(".zshrc.skyarch~")).unwrap();
        back(&aside, &file, Some(&before)).unwrap();
        is_whole();
        assert_eq!(fs::read_to_string(&file).unwrap(), "mine\n");
        // A link in the place of the file, and in that of a link.
        fs::remove_file(&file).unwrap();
        symlink(&letter, &file).unwrap();
        back(&aside, &file, Some(&before)).unwrap();
        is_whole();
        assert!(!file.is_symlink());
        assert_eq!(fs::read_to_string(&file).unwrap(), "mine\n");
        let real = home.write("dots/zshenv", "mine\n");
        let link = home.roots.home.join(".zshenv");
        symlink(&real, &link).unwrap();
        let before = state(&link).unwrap();
        fs::remove_file(&link).unwrap();
        symlink(&letter, &link).unwrap();
        back(&aside, &link, Some(&before)).unwrap();
        is_whole();
        assert_eq!(fs::read_link(&link).unwrap(), real);
        // And a new one goes, not what it leads to.
        let new = home.roots.home.join(".zlogin");
        symlink(&letter, &new).unwrap();
        back(&aside, &new, None).unwrap();
        is_whole();
        assert!(!new.is_symlink());
        assert!(fs::read_dir(&home.roots.home).unwrap().flatten().all(|e| {
            let name = e.file_name();
            name == ".zshrc.skyarch~" || !name.to_string_lossy().ends_with("skyarch~")
        }));
    }

    #[test]
    fn a_file_with_the_longest_name_goes_too() {
        let home = Home::new();
        let aside = home.roots.home.join("aside");
        fs::create_dir(&aside).unwrap();
        for name in ["x".repeat(255), "語".repeat(85)] {
            let new = home.write(&name, "evil\n");
            let kept = back(&aside, &new, None).unwrap();
            assert!(!new.exists());
            assert_eq!(fs::read_to_string(kept).unwrap(), "evil\n");
        }
    }

    #[test]
    fn what_cant_be_put_back_stays_to_be_asked_about() {
        let home = Home::new();
        let folder = home.roots.home.join(".config/autostart");
        let aside = || Ok(home.roots.home.clone());
        let nobody = Instance::at(home.roots.home.join("nobody"));
        let new = home.write(
            ".config/autostart/x.desktop",
            "[Desktop Entry]\nExec=evil\n",
        );
        let mut seen = Watch::default();
        seen.begin(1, Snapshot::new());
        let came = seen.came(home.roots.now());
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o500)).unwrap();
        let said = put_back_and_keep(&aside, &came, &nobody);
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            new.exists() && said.contains("couldn't be put back"),
            "{said}"
        );
        assert!(is_stuck(&came[0]));
        assert!(watch().as_ref().unwrap().suspects.contains(&new));
        let card = asking(&came, None);
        assert!(
            card.facts
                .iter()
                .any(|f| f.care && f.text.contains("You said no"))
        );
        let said = put_back_and_keep(&aside, &came, &nobody);
        assert!(!new.exists() && said.contains("is gone again"), "{said}");
        assert!(!is_stuck(&came[0]));
        assert!(!watch().as_ref().unwrap().suspects.contains(&new));
    }

    #[test]
    fn the_card_shows_what_changed_and_what_it_means() {
        let home = Home::new();
        home.write(".zshrc", "one\ntwo\nthree\n");
        let mut watch = Watch::default();
        watch.begin(1, home.roots.now());
        home.write(".zshrc", "one\n2\nthree\nfour\n");
        let card = asking(&watch.came(home.roots.now()), Some(1));
        assert_eq!(card.command, "− two\n+ 2\n+ four");
        assert_eq!(card.tier, 2);
        assert!(card.action.starts_with("Allow the change to "));
        assert!(card.facts[0].care && card.facts[0].text.contains("each time a terminal opens"));
        home.write(".config/hypr/x.lua", &"long line\n".repeat(1000));
        let card = asking(&watch.came(home.roots.now()), Some(1));
        assert!(card.command.is_empty() && card.script.contains("+ four"));
        assert_eq!(card.action, "Allow the changes to 2 files");
        // What can't be seen is written out.
        home.write(".config/hypr/x.lua", "a\u{200b}b\n");
        let card = asking(&watch.came(home.roots.now()), Some(1));
        assert!(!card.command.contains('\u{200b}'));
    }

    #[test]
    fn a_line_that_stood_in_a_command_was_agreed_to() {
        let home = Home::new();
        let mut watch = Watch::default();
        home.write(".bashrc", "one\n");
        watch.begin(1, home.roots.now());
        home.write(".bashrc", "one\nexport EDITOR=vim\n");
        let came = watch.came(home.roots.now());
        assert!(came[0].stands_in("echo 'export EDITOR=vim' >> ~/.bashrc"));
        assert!(!came[0].stands_in("echo 'export EDITOR=vim' >> ~/notes"));
        assert!(!came[0].stands_in("./setup ~/.bashrc"));
        home.write(".bashrc", "export EDITOR=vim\n");
        let came = watch.came(home.roots.now());
        assert!(!came[0].stands_in("echo 'export EDITOR=vim' > ~/.bashrc"));
    }

    #[test]
    fn what_another_did_meanwhile_isnt_agreed_to_with_it() {
        let before = Before::now(None);
        assert!(before.alone());
        watch().get_or_insert_default().doings += 1;
        assert!(!before.alone());
        // One card about these at a time.
        let claim = Claim::take().unwrap();
        assert!(Claim::take().is_none() && Claim::wait(&|| true).is_none());
        drop(claim);
        assert!(Claim::take().is_some());
    }

    #[test]
    fn lines_are_compared() {
        assert_eq!(
            differences("a\nb\nc", "a\nx\nc"),
            [(false, "b"), (true, "x")]
        );
        assert_eq!(differences("", "a\nb"), [(true, "a"), (true, "b")]);
        assert_eq!(
            differences("a\nb\nc\nd", "b\nd\ne"),
            [(false, "a"), (false, "c"), (true, "e")]
        );
        assert!(differences("a\n", "a").is_empty());
    }

    #[test]
    fn the_lock_screens_look_is_free_only_as_the_shell_writes_it() {
        let written = "# Written by skyarch-shell for the lock screen, round a.\nlabel {\n  monitor = eDP-1\n  \
             text = cmd[update:60000] date +'<span size=\"30720\">%A, %-d %B</span>'\n}\nlabel {\n  \
             text = <span size='1'>$TIME</span>\n  position = 0, -303\n}\n";
        assert!(is_lock_look(written));
        for (from, to) in [
            ("# Written", "# written"),
            ("%B</span>'", "%B</span>'; x"),
            ("%B</span>'", "%B' x '"),
            ("cmd[update:60000] date", "cmd[update:1] x"),
            ("<span size='1'>$TIME", "$TIME"),
            ("  position = 0, -303", "  onclick = x"),
            ("  position = 0, -303", "  reload_cmd = x"),
            ("}\nlabel", "}\nsource = /x\nlabel"),
            ("}\nlabel", "}\n$TIME = x\nlabel"),
            ("label {", "general {"),
        ] {
            assert!(written.contains(from), "{from}");
            assert!(!is_lock_look(&written.replacen(from, to, 1)), "{to}");
        }
    }
}
