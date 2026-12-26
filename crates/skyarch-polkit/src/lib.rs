//! polkit's authentication agent for the session: when a program asks for something only an
//! administrator may do, polkit has the agent ask the person for their password.
//!
//! This is all of it but the window, which is the shell's:
//!
//! - [`agent`] is the object polkit calls on the system bus. It takes calls from polkit only.
//! - [`Request`] is what polkit says is asked, and which program asks ([`Asker`]), in words that a
//!   program can't use to say something else on the card.
//! - [`Desk`] keeps the requests that wait, shows one at a time, and has the password checked.
//! - [`helper`] is the talk with polkit's own helper, which checks the password (with PAM, as root)
//!   and tells polkit itself.
//!
//! A password goes from the window's field to that helper and nowhere else: it isn't on the bus,
//! which only learns that the helper said yes, nor in a log or a file. [`Secret`] doesn't print it,
//! and its memory is cleared after use.

pub mod agent;
pub mod helper;

mod asker;
mod desk;
mod pkexec;
mod request;
mod secret;
#[cfg(test)]
mod testing;

pub use agent::{Ask, News};
pub use asker::{Asker, Starter};
pub use desk::{Desk, End, Note, Step, Told, View};
pub use helper::Places;
pub use request::{Fact, Person, Request};
pub use secret::Secret;
