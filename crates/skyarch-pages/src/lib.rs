//! Windows that ask one thing after the other: their [`Frame`], and the pages that more than one of them has. The
//! installer (`skyarch-shell`) and the first start of a computer that came with skyarch (`skyarch-greeter`) both ask for a
//! language, a keyboard, a time zone, a name and a password: with [`Questions`], in the same words.

// Structures of GTK's widgets, for skyarch's own windows only.
#![allow(missing_debug_implementations)]

mod frame;
pub mod later;
mod passwords;
mod questions;

pub use frame::{Act, Frame, keys, page};
pub use passwords::Passwords;
pub use questions::{Lists, Questions};

/// How they look, over the kit's look.
pub const STYLE: &str = include_str!("style.css");
