//! The app icons of the desktop: the set chosen for the light theme and that for the dark one, made into icon themes
//! (`skyarch-icons`), one of which is named in `org.gnome.desktop.interface icon-theme`. Every program follows that, open
//! windows too, and so do the bar, the dock and the rest here.
//!
//! An icon theme that the person chose by other means is theirs: it isn't replaced unless they choose a set after it. It
//! is below a set in use, whose missing icons it has, and comes back with "Original icons".

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gio, glib};
use skyarch_icons::theme::{Themes, is_ours};
use skyarch_icons::{Set, Sets};

use crate::has_key;

const INTERFACE: &str = "org.gnome.desktop.interface";
const THEME: &str = "icon-theme";
const SCHEME: &str = "color-scheme";
/// The sets for the light and the dark desktop.
const CHOSEN: [&str; 2] = ["icons-light", "icons-dark"];
const BEFORE: &str = "icons-before";
/// Several files change when a set does.
const SETTLE: Duration = Duration::from_millis(150);

/// Keeps the icon theme in step for as long as the shell runs.
pub fn follow(shell: Option<&gio::Settings>) {
    let known = |s: &gio::Settings| has_key(s, BEFORE) && CHOSEN.iter().all(|key| has_key(s, key));
    let Some(shell) = shell.filter(|shell| known(shell)) else {
        return;
    };
    let schema = gio::SettingsSchemaSource::default().and_then(|all| all.lookup(INTERFACE, true));
    if !schema.is_some_and(|s| s.has_key(THEME) && s.has_key(SCHEME)) {
        return;
    }
    let (Some(sets), Some(themes)) = (Sets::here(), Themes::here()) else {
        return;
    };
    let icons = Rc::new(Icons {
        interface: gio::Settings::new(INTERFACE),
        shell: shell.clone(),
        sets,
        themes,
        below: RefCell::default(),
        made: RefCell::default(),
        read: Cell::new(0),
        writing: Cell::new(false),
        soon: Cell::new(false),
        watched: RefCell::default(),
    });
    for key in CHOSEN {
        let this = icons.clone();
        shell.connect_changed(Some(key), move |_, _| {
            if !this.writing.get() {
                this.settle(false);
            }
        });
    }
    let this = Rc::downgrade(&icons);
    icons.interface.connect_changed(Some(SCHEME), move |_, _| {
        if let Some(this) = this.upgrade() {
            this.put();
        }
    });
    let this = Rc::downgrade(&icons);
    icons.interface.connect_changed(Some(THEME), move |_, _| {
        if let Some(this) = this.upgrade()
            && !this.writing.get()
            && !is_ours(&this.theme())
        {
            this.settle(true);
        }
    });
    icons.settle(false);
    // Its signals are what follow the settings.
    std::mem::forget(icons);
}

struct Icons {
    interface: gio::Settings,
    shell: gio::Settings,
    sets: Sets,
    themes: Themes,
    /// The person's own icon theme, empty for the desktop's.
    below: RefCell<String>,
    /// The themes for the light and the dark desktop; None for the apps' own icons.
    made: RefCell<[Option<String>; 2]>,
    /// Counts the times they were made: only the latest count.
    read: Cell<u64>,
    /// What changes now is changed here.
    writing: Cell<bool>,
    soon: Cell<bool>,
    watched: RefCell<Vec<gio::FileMonitor>>,
}

impl Icons {
    /// The icon theme that is set, empty while nobody set one.
    fn theme(&self) -> String {
        let set = self.interface.user_value(THEME);
        set.and_then(|value| value.str().map(str::to_owned))
            .unwrap_or_default()
    }

    fn is_dark(&self) -> bool {
        self.interface.string(SCHEME) == "prefer-dark"
    }

    /// Looks what is to be, and makes the themes for it. `now`: the person set another icon theme just now.
    fn settle(self: &Rc<Self>, now: bool) {
        let before: Option<String> = self.shell.get(BEFORE);
        let said = CHOSEN.map(|key| self.shell.user_value(key).is_some());
        let theme = self.theme();
        let found = decide(&theme, before.as_deref(), said, self.is_dark(), now);
        self.writes(|| {
            for (key, gives_way) in CHOSEN.into_iter().zip(found.give_way) {
                if gives_way && !self.shell.string(key).is_empty() {
                    written(self.shell.set_string(key, ""));
                }
            }
            if found.over && before.is_some() {
                written(self.shell.set(BEFORE, None::<String>));
            }
        });
        self.below.replace(found.below.clone());
        let count = self.read.get() + 1;
        self.read.set(count);
        let ids = CHOSEN.map(|key| self.shell.string(key).to_string());
        let (sets, themes) = (self.sets.clone(), self.themes.clone());
        let this = self.clone();
        glib::spawn_future_local(async move {
            let made = gio::spawn_blocking(move || make(&sets, &themes, &ids, &found.below));
            let Ok((made, chosen)) = made.await else {
                return;
            };
            if this.read.get() != count {
                return;
            }
            this.watch(&chosen);
            this.made.replace(made);
            // Programs may still read the one that was there until now.
            let last = this.theme();
            this.put();
            let made = this.made.borrow().clone();
            let themes = this.themes.clone();
            gio::spawn_blocking(move || {
                let keep: Vec<&str> = made.iter().flatten().map(String::as_str).collect();
                themes.tidy(&[&keep[..], &[&last]].concat());
            });
        });
    }

    /// Names the theme for the desktop as it is now, dark or light.
    fn put(&self) {
        let theme = self.theme();
        let wanted = self.made.borrow()[usize::from(self.is_dark())].clone();
        self.writes(|| match wanted {
            Some(wanted) if wanted != theme => {
                // First, so that it isn't lost if the shell ends in between.
                let below = self.below.borrow().clone();
                written(self.shell.set(BEFORE, Some(below)));
                written(self.interface.set_string(THEME, &wanted));
            }
            None if is_ours(&theme) => {
                match self.below.borrow().as_str() {
                    "" => self.interface.reset(THEME),
                    below => written(self.interface.set_string(THEME, below)),
                }
                written(self.shell.set(BEFORE, None::<String>));
            }
            _ => {}
        });
    }

    fn writes(&self, write: impl FnOnce()) {
        self.writing.set(true);
        write();
        self.writing.set(false);
    }

    /// Follows the folders of the sets in use, and the one that new ones come to.
    fn watch(self: &Rc<Self>, chosen: &[Set]) {
        // Without it nothing tells of the first set.
        let _ = std::fs::create_dir_all(self.sets.folder());
        let folders = chosen.iter().flat_map(Set::folders);
        let folders = [self.sets.folder().to_owned()].into_iter().chain(folders);
        let watched = folders
            .filter(|folder| folder.is_dir())
            .filter_map(|folder| {
                let monitor = gio::File::for_path(folder)
                    .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
                    .ok()?;
                let this = Rc::downgrade(self);
                monitor.connect_changed(move |_, _, _, _| {
                    if let Some(this) = this.upgrade() {
                        this.settle_soon();
                    }
                });
                Some(monitor)
            });
        for old in self.watched.replace(watched.collect()) {
            old.cancel();
        }
    }

    fn settle_soon(self: &Rc<Self>) {
        if self.soon.replace(true) {
            return;
        }
        let this = Rc::downgrade(self);
        glib::timeout_add_local_once(SETTLE, move || {
            if let Some(this) = this.upgrade() {
                this.soon.set(false);
                this.settle(false);
            }
        });
    }
}

fn written(done: Result<(), glib::BoolError>) {
    if let Err(e) = done {
        eprintln!("skyarch-shell: the icons stay as they are: {e}");
    }
}

/// The themes for the light and the dark desktop over `below`, and the sets they are of.
fn make(
    sets: &Sets,
    themes: &Themes,
    ids: &[String; 2],
    below: &str,
) -> ([Option<String>; 2], Vec<Set>) {
    let found = ids.each_ref().map(|id| sets.find(id));
    let mut made = [None, None];
    for (dark, set) in [false, true].into_iter().zip(&found) {
        let Some(set) = set else { continue };
        match themes.make(set, dark, below) {
            Ok(theme) => made[usize::from(dark)] = theme,
            Err(e) => eprintln!("skyarch-shell: no icon theme of “{}”: {e}", set.name),
        }
    }
    let mut sets: Vec<Set> = found.into_iter().flatten().collect();
    sets.dedup_by(|a, b| a.id == b.id);
    (made, sets)
}

#[derive(Debug, PartialEq, Eq)]
struct Found {
    /// The person's own icon theme.
    below: String,
    /// The choices, for light and for dark, that the person's own theme takes the place of.
    give_way: [bool; 2],
    /// No set is in use any more.
    over: bool,
}

/// What is so. `theme`: the icon theme set, empty for none. `before`: what was kept when a set came into use. `said`: which
/// of the two choices the person made. `now`: `theme` was set just now, and not here.
fn decide(theme: &str, before: Option<&str>, said: [bool; 2], dark: bool, now: bool) -> Found {
    if is_ours(theme) {
        return Found {
            below: before.unwrap_or_default().to_owned(),
            give_way: [false; 2],
            over: false,
        };
    }
    // The same as before is no choice: the shell ended between keeping it and naming the set's.
    let replaced = before.is_some_and(|before| now || before != theme);
    let own = !theme.is_empty();
    let give_way = [false, true].map(|of_dark| {
        // The set that comes with skyarch isn't put over a theme that was there first.
        (replaced && of_dark == dark) || (own && !said[usize::from(of_dark)])
    });
    Found {
        below: theme.to_owned(),
        give_way,
        over: replaced,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OURS: &str = "skyarch-icons-0011223344556677";

    #[test]
    fn a_set_goes_over_the_desktops_theme_and_not_over_the_persons() {
        // Nobody chose anything: the set that comes with skyarch.
        let new = decide("", None, [false; 2], true, false);
        assert_eq!((new.give_way, new.over), ([false; 2], false));
        // They had one of their own when the sets came.
        let own = decide("Papirus", None, [false; 2], true, false);
        assert_eq!((own.below.as_str(), own.give_way), ("Papirus", [true; 2]));
        // And then chose a set, for the dark theme alone.
        let chosen = decide("Papirus", None, [false, true], true, false);
        assert_eq!(chosen.give_way, [true, false]);
        assert_eq!(chosen.below, "Papirus");
    }

    #[test]
    fn while_a_set_is_in_use_the_persons_theme_is_kept() {
        let used = decide(OURS, Some("Papirus"), [true; 2], false, false);
        assert_eq!(
            (used.below.as_str(), used.give_way),
            ("Papirus", [false; 2])
        );
        assert_eq!(decide(OURS, Some(""), [false; 2], true, false).below, "");
        assert_eq!(decide(OURS, None, [false; 2], true, false).below, "");
    }

    #[test]
    fn another_theme_takes_the_place_of_the_set_that_shows() {
        let other = decide("Papirus", Some(""), [true; 2], true, true);
        assert_eq!((other.give_way, other.over), ([false, true], true));
        // Back to the desktop's by hand is a choice as well.
        let none = decide("", Some(""), [false; 2], false, true);
        assert_eq!((none.give_way, none.over), ([true, false], true));
        // While the shell wasn't there.
        let away = decide("Papirus", Some(""), [true; 2], false, false);
        assert_eq!(away.give_way, [true, false]);
        // It ended before it had named the set's.
        let ended = decide("Papirus", Some("Papirus"), [true; 2], false, false);
        assert_eq!((ended.give_way, ended.over), ([false; 2], false));
    }
}
