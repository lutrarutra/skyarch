//! What the key that config/hypr calls `SUPER` is called to the person: it has ⌘ on a Mac's keyboard, and Command is its
//! name there. Only what is shown changes with it: what is kept, compared and given to Hyprland says `SUPER` on every
//! computer.

use std::cell::Cell;
use std::sync::OnceLock;

use crate::computer;

thread_local! {
    static CHOSEN: Cell<Option<bool>> = const { Cell::new(None) };
}

/// For tests: whether this thread takes the computer for a Mac, whatever it is.
pub fn as_on_mac(mac: bool) {
    CHOSEN.set(Some(mac));
}

fn on_mac() -> bool {
    static MAC: OnceLock<bool> = OnceLock::new();
    // This crate's own tests are on a PC until they say otherwise.
    let it_is = || !cfg!(test) && *MAC.get_or_init(computer::is_mac);
    CHOSEN.get().unwrap_or_else(it_is)
}

/// What is on its cap, also among other keys: `⌘ + Shift + W`.
pub fn cap() -> &'static str {
    if on_mac() { "⌘" } else { "Super" }
}

/// Its name in a sentence, and wherever it is spoken: a screen reader doesn't say ⌘ so.
pub fn word() -> &'static str {
    if on_mac() { "Command" } else { "Super" }
}

/// What a search for shortcuts finds it by, on any computer.
pub const FOUND_BY: [&str; 4] = ["super", "command", "cmd", "⌘"];
