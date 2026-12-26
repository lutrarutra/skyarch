//! What the menu offers, and the words for each.

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use skyarch_apps::App;
use skyarch_hypr::Event;

use crate::shortcuts;

/// Before each one's name in the ID of its entry in the Apps menu.
const ENTRY: &str = "ai.skyarch.Power.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Lock,
    Sleep,
    LogOut,
    Restart,
    ShutDown,
}

/// What logind said isn't possible here, so that nothing offers it.
static NOT_HERE: Mutex<Vec<Act>> = Mutex::new(Vec::new());

impl Act {
    pub const ALL: [Act; 5] = [
        Act::Lock,
        Act::Sleep,
        Act::LogOut,
        Act::Restart,
        Act::ShutDown,
    ];

    /// What can be done on this computer, as far as it is known.
    pub fn offered() -> Vec<Act> {
        let not_here = NOT_HERE.lock().unwrap_or_else(PoisonError::into_inner);
        let all = Act::ALL.into_iter();
        all.filter(|act| !not_here.contains(act)).collect()
    }

    /// These can't be done here. Says whether that is news.
    pub fn leave_out(acts: Vec<Act>) -> bool {
        let mut not_here = NOT_HERE.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::replace(&mut *not_here, acts.clone()) != acts
    }

    fn id(self) -> &'static str {
        match self {
            Act::Lock => "lock",
            Act::Sleep => "sleep",
            Act::LogOut => "log-out",
            Act::Restart => "restart",
            Act::ShutDown => "shut-down",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Act::Lock => "Lock",
            Act::Sleep => "Sleep",
            Act::LogOut => "Log out",
            Act::Restart => "Restart",
            Act::ShutDown => "Shut down",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Act::Lock => "lucide-lock-symbolic",
            Act::Sleep => "lucide-moon-symbolic",
            Act::LogOut => "lucide-log-out-symbolic",
            Act::Restart => "lucide-rotate-cw-symbolic",
            Act::ShutDown => "lucide-power-symbolic",
        }
    }

    /// The desktop's shortcut that does it, too.
    pub fn shortcut(self) -> Option<&'static str> {
        match self {
            Act::Lock => Some("lock"),
            Act::LogOut => Some("log-out"),
            Act::Sleep | Act::Restart | Act::ShutDown => None,
        }
    }

    /// The keys to press for it, where it has some.
    pub fn keys(self) -> Option<String> {
        shortcuts::said(self.shortcut()?)
    }

    /// What is said while it happens.
    pub fn doing(self) -> &'static str {
        match self {
            Act::Lock => "Locking…",
            Act::Sleep => "Going to sleep…",
            Act::LogOut => "Logging out…",
            Act::Restart => "Restarting…",
            Act::ShutDown => "Shutting down…",
        }
    }

    /// It ends the session, and so is asked about.
    pub fn ends(self) -> bool {
        matches!(self, Act::LogOut | Act::Restart | Act::ShutDown)
    }

    /// Its entry in the Apps menu and the overlay's search, for no other program: it has no command.
    fn entry(self) -> App {
        let words = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect();
        let others: &[&str] = match self {
            Act::Lock => &["screen", "power"],
            Act::Sleep => &["suspend", "standby"],
            Act::LogOut => &["logout", "sign", "exit", "quit", "session", "power"],
            Act::Restart => &["reboot"],
            Act::ShutDown => &["shutdown", "poweroff", "off", "halt"],
        };
        App {
            id: format!("{ENTRY}{}", self.id()),
            path: PathBuf::new(),
            name: self.name().into(),
            generic_name: Some(self.keys().unwrap_or_else(|| "Power".into())),
            exec: String::new(),
            exec_template: String::new(),
            new_window: None,
            one_window: false,
            mime_types: Vec::new(),
            categories: Vec::new(),
            keywords: words(others),
            startup_wm_class: None,
            icon: Some(self.icon().into()),
            no_display: false,
            terminal: false,
        }
    }

    /// What the entry with this ID does, if it is one of these.
    pub fn of_entry(id: &str) -> Option<Act> {
        let id = id.strip_prefix(ENTRY)?;
        Act::ALL.into_iter().find(|act| act.id() == id)
    }
}

/// The entries of what can be done here.
pub fn entries() -> Vec<App> {
    Act::offered().into_iter().map(Act::entry).collect()
}

/// What the user asks for with a key, or in the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// The menu: the computer's own power button.
    Menu,
    LogOut,
    /// Not by a key: an update that wants it, from the settings.
    Restart,
}

impl Ask {
    /// What a key asked for, if `event` tells of one.
    pub fn of(event: &Event) -> Option<Ask> {
        let Event::Other { name, data } = event else {
            return None;
        };
        match (name.as_str(), data.as_str()) {
            ("custom", "skyarch-power menu") => Some(Ask::Menu),
            ("custom", "skyarch-power log-out") => Some(Ask::LogOut),
            ("custom", "skyarch-power restart") => Some(Ask::Restart),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use skyarch_apps::Apps;

    use super::*;

    #[test]
    fn only_hyprlands_own_word_for_a_key_asks_for_it() {
        let ask = |name: &str, data: &str| {
            Ask::of(&Event::Other {
                name: name.into(),
                data: data.into(),
            })
        };
        assert_eq!(ask("custom", "skyarch-power menu"), Some(Ask::Menu));
        assert_eq!(ask("custom", "skyarch-power log-out"), Some(Ask::LogOut));
        assert_eq!(ask("custom", "skyarch-power restart"), Some(Ask::Restart));
        // No key turns the computer off by itself.
        assert_eq!(ask("custom", "skyarch-power shut-down"), None);
        assert_eq!(ask("windowtitlev2", "skyarch-power menu"), None);
    }

    #[test]
    fn each_is_found_by_what_people_call_it() {
        let mut apps = Apps::default();
        for entry in Act::ALL.map(Act::entry) {
            apps.add(entry);
        }
        for (typed, act) in [
            ("restart", Act::Restart),
            ("reboot", Act::Restart),
            ("shut down", Act::ShutDown),
            ("shutdown", Act::ShutDown),
            ("sleep", Act::Sleep),
            ("suspend", Act::Sleep),
            ("lock", Act::Lock),
            ("log out", Act::LogOut),
            ("logout", Act::LogOut),
        ] {
            let found = apps.fuzzy_search(typed);
            let first = found.first().and_then(|app| Act::of_entry(&app.id));
            assert_eq!(first, Some(act), "{typed}");
        }
        assert_eq!(apps.fuzzy_search("power").len(), 5);
        assert_eq!(Act::of_entry("ai.skyarch.Settings.desktop"), None);
        assert_eq!(Act::of_entry("ai.skyarch.Power.hibernate"), None);
    }
}
