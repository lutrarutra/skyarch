//! Which windows of a browser take links. Hyprland's title doesn't tell a private window of Chromium's
//! browsers, nor a pop-up of any; the accessibility tree does.

use std::time::Duration;

use skyarch_a11y::{A11y, App, Limits, Node, States};
use skyarch_hypr::Window;

use crate::Family;

/// How far and how long the tabs are looked for in a window's tree.
const TABS: Limits = Limits {
    depth: 12,
    nodes: 800,
    time: Duration::from_secs(1),
    // On a workspace that isn't shown Firefox says of all it has that it doesn't show.
    showing_only: false,
    clip: None,
    closed: &[
        "document web",
        "document frame",
        "internal frame",
        "menu bar",
        "menu",
    ],
};

/// The windows of a browser as the accessibility tree has them, read on first use.
pub struct Kinds {
    family: Family,
    /// The browser's name, which the titles of Firefox's ordinary windows end with.
    name: String,
    read: Option<Option<Read>>,
}

struct Read {
    family: Family,
    bus: A11y,
    frames: Vec<(Node, String)>,
}

impl std::fmt::Debug for Kinds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Kinds")
            .field("family", &self.family)
            .finish()
    }
}

impl Kinds {
    pub fn new(browser: &skyarch_apps::App) -> Kinds {
        Kinds {
            family: Family::of(browser),
            name: browser.name.clone(),
            read: None,
        }
    }

    /// Whether `window` surely takes links: ordinary, with tabs, and of the only profile. False where that
    /// can't be read.
    pub fn ordinary(&mut self, window: &Window) -> bool {
        if self.family == Family::Other
            || self.family == Family::Firefox && !is_ordinary_firefox(&window.title, &self.name)
        {
            return false;
        }
        let family = self.family;
        let read = self.read.get_or_insert_with(|| Read::new(family, window));
        let Some(read) = read else { return false };
        let names = read.frames.iter().map(|(_, name)| name.as_str());
        if family == Family::Chromium && !is_ordinary_chromium(&window.title, names) {
            return false;
        }
        let mut same = read
            .frames
            .iter()
            .filter(|(_, name)| *name == window.title)
            .peekable();
        same.peek().is_some() && same.all(|(frame, _)| read.has_tabs(frame))
    }
}

impl Read {
    fn new(family: Family, window: &Window) -> Option<Read> {
        let bus = A11y::connect().ok()?;
        let apps = bus.applications().ok()?;
        let app = its(&apps, family, window)?.root.clone();
        let mut frames = Vec::new();
        for frame in bus.children(&app).ok()? {
            let info = bus.info(&frame, 0).ok()?;
            frames.push((frame, info.name));
        }
        Some(Read {
            family,
            bus,
            frames,
        })
    }

    /// A pop-up of Chromium's browsers has them out of sight, one of Firefox none.
    fn has_tabs(&self, frame: &Node) -> bool {
        let mut limits = TABS;
        // Firefox has its tabs in a tool bar. Chromium's browsers have them after one with 200 things in it.
        if self.family == Family::Chromium {
            limits.closed = &["document web", "tool bar", "menu bar", "menu"];
        }
        let walk = self.bus.walk(frame, limits);
        walk.nodes
            .iter()
            .any(|node| node.role == "page tab list" && node.states.has(States::VISIBLE))
    }
}

/// The browser among the applications on the bus: by its process, or else the only one of its toolkit. A
/// sandboxed one that no systemd unit holds can't be told by the process.
fn its<'a>(apps: &'a [App], family: Family, window: &Window) -> Option<&'a App> {
    let owner = u32::try_from(window.pid)
        .ok()
        .and_then(|pid| skyarch_a11y::owner(apps, pid));
    owner.or_else(|| {
        let toolkit = if family == Family::Firefox {
            "Gecko"
        } else {
            "Chromium"
        };
        let mut same = apps.iter().filter(|app| app.toolkit == toolkit);
        same.next().filter(|_| same.next().is_none())
    })
}

/// A private window's title goes on after the name: `Example — Mozilla Firefox Private Browsing`.
fn is_ordinary_firefox(title: &str, name: &str) -> bool {
    !name.is_empty() && title.ends_with(name)
}

/// Chromium names a window in the tree by its title, with ` (Incognito)` after it for a private one and ` - Work`
/// for one of several profiles. With several, no window is surely of the one that links go to.
fn is_ordinary_chromium<'a>(title: &str, mut names: impl Iterator<Item = &'a str> + Clone) -> bool {
    let longer = |name: &str| {
        name.strip_prefix(title)
            .is_some_and(|more| !more.is_empty())
    };
    let mut profiles = names.clone().filter(|name| {
        let after = name.rsplit_once(" - ").map(|(before, _)| before);
        after.is_some_and(|before| before.contains(" - ") && ends_with_browser(before, title))
    });
    names.clone().any(|name| name == title) && !names.any(longer) && profiles.next().is_none()
}

/// Whether `name` ends as `title` does, in ` - Brave`.
fn ends_with_browser(name: &str, title: &str) -> bool {
    title.rsplit_once(" - ").is_some_and(|(_, browser)| {
        name.rsplit_once(" - ")
            .is_some_and(|(_, last)| last == browser)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firefox_says_after_its_name_that_a_window_is_private() {
        for (title, ordinary) in [
            ("Example — Mozilla Firefox", true),
            ("Mozilla Firefox", true),
            ("Example — Mozilla Firefox Private Browsing", false),
            ("Mozilla Firefox — Mozilla Firefox Privater Modus", false),
            ("", false),
        ] {
            assert_eq!(is_ordinary_firefox(title, "Firefox"), ordinary, "{title}");
        }
    }

    #[test]
    fn chromium_says_it_in_the_tree_alone() {
        let ordinary =
            |title: &str, names: &[&str]| is_ordinary_chromium(title, names.iter().copied());
        assert!(ordinary("a - Brave", &["a - Brave", "b - Brave"]));
        // Private; and one with the same page as a private one could be either.
        assert!(!ordinary(
            "a - Brave",
            &["a - Brave (Private)", "b - Brave"]
        ));
        assert!(!ordinary(
            "a - Brave",
            &["a - Brave (Private)", "a - Brave"]
        ));
        assert!(ordinary("b - Brave", &["a - Brave (Private)", "b - Brave"]));
        // Several profiles.
        assert!(!ordinary("a - Brave", &["a - Brave", "b - Brave - Work"]));
        assert!(!ordinary("a - Brave", &["a - Brave - Work"]));
        // A page's own title may have anything in it.
        assert!(ordinary(
            "x - y - Brave",
            &["x - y - Brave", "q - z - Brave"]
        ));
        assert!(!ordinary("a - Brave", &[]));
    }
}
