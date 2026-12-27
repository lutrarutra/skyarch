//! The desktop's notifications, without GTK: what programs tell the person over `org.freedesktop.Notifications`
//! (<https://specifications.freedesktop.org/notification-spec/1.3/>), and which of it shows when.
//!
//! [`Service`] takes the name on the session bus and tells what came. Where another program has it, there is nothing here.
//! [`Desk`] keeps what came until the person has seen to it, and says what is on the screen now. It knows no clock, no
//! bus and no window, so all its rules can be tried.
//!
//! **What a notification says is written by strangers,** such as whoever sends an e-mail. Titles are one line of plain
//! text, texts have the few tags of the specification and nothing else ([`Body`]), links lead to web pages and mail
//! addresses only, pictures are checked and made small, and who sends too many is refused. What becomes of one is told to
//! its sender alone: nobody else on the bus hears an answer.

mod body;
mod desk;
mod hints;
mod pace;
mod picture;
mod service;

pub use body::Body;
pub use desk::{Desk, End, Kept, Room, Why};
pub use service::{Heard, Service, is_ours};
use skyarch_tray::Picture;

/// The longest title, text and name of a button, in characters, and the lines of a text.
pub const TITLE: usize = 120;
pub const TEXT: usize = 1000;
pub const LINES: usize = 12;
const NAME: usize = 40;
const BUTTON: usize = 32;
/// How many buttons one can have.
pub const BUTTONS: usize = 3;

/// The numbers from here on are for what skyarch itself tells: no program's notification has one.
pub const OWN_IDS: u32 = 1 << 31;

/// What a program tells the person.
#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub id: u32,
    pub from: From,
    pub title: String,
    pub body: Body,
    /// What comes with it, such as the face of who wrote.
    pub picture: Option<Picture>,
    /// The icon it names, in the desktop's theme.
    pub icon: Option<String>,
    /// What a press on it does, by the program's word for that.
    pub default: Option<String>,
    pub buttons: Vec<Button>,
    /// It takes an answer in words.
    pub reply: Option<Reply>,
    pub urgency: Urgency,
    /// When the program wants it to end, in milliseconds. None: that is left to the desktop. 0: never by itself.
    pub expires: Option<u32>,
    /// It stays after one of its buttons was pressed.
    pub resident: bool,
    /// It is for this moment only, and isn't kept.
    pub transient: bool,
    /// How far something is, in percent.
    pub value: Option<u8>,
}

/// Who sent it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct From {
    /// The desktop entry it names, without `.desktop`; of a program in a Flatpak always its own.
    pub entry: String,
    /// The program as the kernel has it.
    pub program: String,
    /// What it calls itself. Empty where that is one of skyarch's own names.
    pub name: String,
    /// It is skyarch itself. Nothing that comes over the bus is.
    pub own: bool,
}

impl From {
    /// skyarch itself.
    pub fn skyarch() -> From {
        From {
            own: true,
            ..From::default()
        }
    }

    /// The same for all that belongs together. What scripts send with notify-send is told apart by the name they give.
    pub fn key(&self) -> String {
        match self {
            _ if self.own => "skyarch".to_owned(),
            _ if !self.entry.is_empty() => self.entry.clone(),
            _ => format!("{}: {}", self.program, self.name),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Button {
    /// The program's word for it, which it is told.
    pub key: String,
    pub label: String,
}

/// How it can be answered (the action `inline-reply`, which KDE began and others took over).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// On the button that opens the field.
    pub label: String,
    /// In the empty field.
    pub hint: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Urgency {
    Low,
    #[default]
    Normal,
    Critical,
}
