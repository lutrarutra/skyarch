//! What is on the screen before somebody has logged in: the sky, the corner with the keyboard's layout, accessibility and
//! power, and the way to greetd. Two programs are made of it, both watched by `skyarch-login`:
//!
//! - `skyarch-greeter`, the login screen (docs/login.md);
//! - `skyarch-first-start`, the window that makes the first account (docs/first-start.md). The login screen has nothing
//!   of what that one needs beyond this: networks, languages, time zones.

// For these two programs only, and most of it is GTK's.
#![allow(missing_debug_implementations)]

pub mod corner;
pub mod greetd;
pub mod keyboard;
pub mod people;
pub mod power;
pub mod screens;
pub mod secret;
pub mod sessions;

/// How the screen looks, over the kit's look.
pub const STYLE: &str = include_str!("style.css");
