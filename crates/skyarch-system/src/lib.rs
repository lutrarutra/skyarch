//! What the system's own services know and can do, over D-Bus: NetworkManager and the others that
//! a settings window shows. No GTK, and nothing kept here: the service is the one place where the
//! truth is, so that whoever changes it (the settings, the bar, the agent, a terminal), all show
//! the same.
//!
//! Each service has a handle with calls that wait for their answer: make them away from the main
//! loop (`gio::spawn_blocking`). Its `watch` gives everything there is to show, at once and again
//! whenever something changed, until what it gave is dropped.
//!
//! What needs root is asked of the service, which asks polkit. An [`Error`] is a sentence for the
//! person.

pub mod accent;
pub mod agents;
pub mod bluetooth;
mod bus;
pub mod computer;
pub mod desktop;
pub mod driver;
pub mod idle;
pub mod inputs;
pub mod kept;
pub mod keys;
pub mod light;
pub mod logind;
pub mod look;
pub mod network;
pub mod power;
pub mod region;
pub mod regions;
pub mod scopes;
pub mod shortcuts;
pub mod skills;
pub mod sound;
pub mod super_key;
pub mod talk_key;
pub mod theme;
pub mod updates;
pub mod voice;

pub use bus::{Error, Secret};
/// The bus a handle speaks on.
pub use zbus::blocking::Connection;
