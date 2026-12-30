//! skyarch's settings: the [`window`](window::Window) and its pages. Each page is a widget of its
//! own, so that another window can show one too: the first start asks for a network with the same
//! list. The [`panel`]s are the few things of a page that the bar has at its icons.
//!
//! What a page shows is what the system's service says (`skyarch-system`), read again when it
//! changes; nothing is kept here. Every call to a service is made away from the main loop.

mod about;
pub mod agents;
pub mod api;
pub mod app_icon;
pub mod appearance;
pub mod bluetooth;
pub mod choose;
pub mod defaults;
pub mod display;
pub mod downloads;
pub mod editor;
pub mod effort;
pub mod features;
mod icon_drafts;
pub mod icons;
mod idle;
pub mod keyboard;
pub mod local;
pub mod logo;
pub mod network;
pub mod panel;
mod pieces;
mod positions;
pub mod power;
mod press;
pub mod region;
pub mod shortcuts;
pub mod skills;
pub mod sound;
mod talk_key;
mod terminal;
pub mod updates;
pub mod usage;
pub mod voice;
pub mod window;

/// What the pages look like beyond the kit: for a window that shows one of them.
pub const STYLE: &str = include_str!("style.css");
