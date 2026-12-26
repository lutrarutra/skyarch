//! The onboarding without its drawing (docs/onboarding.md): which page comes next, what is done,
//! what the person's answers have to be, and the services both windows speak to. The windows
//! themselves are the shell's (`skyarch-shell`, `onboarding`): this has no GTK, so that it can be
//! tested anywhere.
//!
//! - [`first_start`]: the window that makes the first account, where skyarch came on the computer's disk.
//! - [`flow`]: the order of a window's pages, and going back.
//! - [`first`]: *Set up skyarch*, at the first login: its pages, what of them is done, and when the
//!   window opens by itself.
//! - [`lesson`]: its page on approvals and the kill switch.
//! - [`tour`]: its tour of the basic shortcuts.
//! - [`disclaimer`]: what both windows say first, and have the person agree to.
//! - [`models`]: the models it suggests for skyarch's own agent.
//! - [`install`]: *Install skyarch*, on the live medium: its pages and the answers.
//! - [`install1`]: the service that installs.
//! - [`super_y`]: whose Super+Y is, the approvals' or the installer's.
//! - [`system`]: what is asked of systemd and of the agent's daemon.

mod bus;
pub mod disclaimer;
pub mod first;
pub mod first_start;
pub mod flow;
pub mod install;
pub mod install1;
pub mod lesson;
pub mod models;
pub mod super_y;
pub mod system;
pub mod tour;

pub use bus::Bus;
