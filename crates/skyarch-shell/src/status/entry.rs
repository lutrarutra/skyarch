//! What stands at the bar's end, as one small type: the system's own parts (network, sound, …) and the
//! icons of background apps are the same to the bar. Without GTK.

use std::sync::Arc;

use skyarch_settings::panel::About;
use skyarch_tray::{Key, Picture};

/// One entry: what it shows, what it says, and what a press opens.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub id: Id,
    pub icon: Icon,
    /// A small one over the icon's corner.
    pub overlay: Icon,
    /// A few letters beside the icon; empty for none.
    pub text: String,
    /// What it is and how it stands. Agents read it too, so it has no names of networks or devices.
    pub spoken: String,
    /// What else a pointer over it shows; only that.
    pub hint: String,
    pub state: State,
    pub opens: Opens,
    pub place: Place,
}

/// Which entry, from one change to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Id {
    /// A part of skyarch by its name, which is its CSS class too (`.status-entry.network`).
    Own(&'static str),
    /// A background app's icon (`.status-entry.background-app`).
    App(Key),
}

impl Id {
    /// Its class in the style.
    pub fn class(self) -> &'static str {
        match self {
            Id::Own(name) => name,
            Id::App(_) => "background-app",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Icon {
    None,
    /// One of the shell's own.
    Own(&'static str),
    /// What an app gave: the name of one in the desktop's theme, or a picture; without either, the app of
    /// the program `of`.
    App {
        name: Option<String>,
        picture: Option<Arc<Picture>>,
        of: String,
    },
}

/// How it looks (`.quiet`, `.warning`, `.attention`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Plain,
    /// Off, or not in use.
    Quiet,
    Warning,
    /// It wants the person to look: a dot.
    Attention,
}

impl State {
    pub fn class(self) -> Option<&'static str> {
        match self {
            State::Plain => None,
            State::Quiet => Some("quiet"),
            State::Warning => Some("warning"),
            State::Attention => Some("attention"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opens {
    /// A panel with what the settings have about it.
    Panel(About),
    /// The notifications.
    Notes,
    /// What the app does, or its menu.
    App { has_menu: bool, only_menu: bool },
}

/// Whether it's in the bar or behind the arrow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// In the bar, for as long as there is room: where there isn't, the lowest number goes first.
    Bar(u8),
    /// Behind the arrow.
    Folded,
    /// Behind it, after the others and not counted: its app says there is nothing to see.
    Last,
}
