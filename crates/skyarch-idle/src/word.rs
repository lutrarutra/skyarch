//! What the screen says where it should be locked and isn't.
//!
//! It stands in Hyprland's own bar, over everything and until it's locked: whoever pressed Super + L and
//! left has to find it. No program of ours is needed to keep it there. A file says that it's there, as
//! this service may be started anew meanwhile, and Hyprland takes the bar away when it reads its config
//! again.

use std::path::PathBuf;
use std::{fs, io};

use skyarch_hypr::Instance;

pub const WORD: &str = "This computer is NOT locked: the lock screen doesn't start. Whoever is here can use it. \
                        Sign out or turn it off before you leave it. This stays until it locks.";

/// Whether this session's screen says so.
pub fn is_up() -> bool {
    let told = file().and_then(|file| fs::read_to_string(file).ok());
    told.is_some_and(|told| Instance::find().is_ok_and(|hyprland| hyprland.signature() == told))
}

/// Says it, also where it was taken away since.
pub fn show() -> Result<(), String> {
    let hyprland = Instance::find().map_err(|e| e.to_string())?;
    hyprland.show_bar(WORD).map_err(|e| e.to_string())?;
    let file = file().ok_or("XDG_RUNTIME_DIR is not set")?;
    fs::write(file, hyprland.signature()).map_err(|e| e.to_string())
}

/// Takes it back.
pub fn hide() -> Result<(), String> {
    let hyprland = Instance::find().map_err(|e| e.to_string())?;
    hyprland.hide_bar().map_err(|e| e.to_string())?;
    match file().map(fs::remove_file) {
        Some(Err(e)) if e.kind() != io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

fn file() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(PathBuf::from(runtime).join("skyarch-lock.failed"))
}
