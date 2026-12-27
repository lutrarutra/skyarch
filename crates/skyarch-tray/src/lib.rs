//! The icons that background apps put in the bar, without GTK: the standard `StatusNotifierItem` and its
//! watcher over D-Bus, and their menus (`com.canonical.dbusmenu`).
//!
//! [`Tray::start`] takes the watcher's name on the session bus and gives the icons there are, at once and
//! after each change. Where another program has the name, there are none, until that one goes.
//!
//! **Every program can put an icon here, so nothing one says is trusted.** All of it is read on a thread
//! of the tray's own, each program in a task of its own with a time limit: one that hangs keeps up neither
//! the bar nor another program. Texts are one line of a known length without markup ([`plain`]), pictures
//! are checked and made small ([`Picture`]), menus and the number of icons are limited, and one that
//! tells of changes all the time is read a few times a second at most. An icon that takes one of
//! skyarch's own names goes by its program's.
//!
//! The older way, windows that X11 programs dock into a tray (XEmbed), isn't here.

mod item;
mod menu;
mod pace;
mod picture;
mod program;
mod watcher;
mod words;

pub use item::{Icon, Item, Key, Status};
pub use menu::{Kind, Level, MenuItem, NoMenu};
pub use picture::Picture;
pub use program::of as program_of;
pub use watcher::{Axis, Clicked, Tray};
pub use words::{is_mark, is_unseen, plain};
