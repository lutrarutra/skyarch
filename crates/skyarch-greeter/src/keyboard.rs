//! The keyboard's layouts and Caps Lock: a password is typed blind, so the screen says both.

use std::fs;
use std::io::{Read as _, Write as _};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gtk::prelude::*;
use gtk::{gdk, glib};

/// Newer (4.18) than the GTK the crate is built for, so they are asked for by name.
const NAMES: &str = "layout-names";
const ACTIVE: &str = "active-layout-index";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Keys {
    /// Every layout by its name, as xkb has it: "English (US)".
    pub layouts: Vec<String>,
    pub active: usize,
    pub caps: bool,
}

/// Tells how the keyboard stands, now and whenever that changes.
pub fn follow(display: &gdk::Display, told: impl Fn(&Keys) + 'static) {
    let told = Rc::new(told);
    let begin = move |display: &gdk::Display| {
        let Some(keyboard) = display.default_seat().and_then(|seat| seat.keyboard()) else {
            return;
        };
        let tell = {
            let told = told.clone();
            move |keyboard: &gdk::Device| told(&read(keyboard))
        };
        tell(&keyboard);
        for property in ["caps-lock-state", NAMES, ACTIVE] {
            if keyboard.find_property(property).is_some() {
                let tell = tell.clone();
                keyboard.connect_notify_local(Some(property), move |keyboard, _| tell(keyboard));
            }
        }
    };
    begin(display);
    // Hyprland may have none yet, or get a first one later.
    display.connect_seat_added(move |display, _| begin(display));
}

fn read(keyboard: &gdk::Device) -> Keys {
    let has = |name: &str| keyboard.find_property(name).is_some();
    let layouts = if has(NAMES) {
        keyboard.property::<Vec<String>>(NAMES)
    } else {
        Vec::new()
    };
    let active = if has(ACTIVE) {
        keyboard.property::<i32>(ACTIVE)
    } else {
        0
    };
    Keys {
        layouts,
        active: usize::try_from(active).unwrap_or(0),
        caps: keyboard.is_caps_locked(),
    }
}

/// Has all keyboards take the layout `index`.
pub fn switch(index: usize) {
    // Hyprland's commands: hyprctl may not be there, and a thread keeps the window alive if it doesn't answer.
    std::thread::spawn(move || {
        for socket in sockets() {
            let asked = UnixStream::connect(&socket).and_then(|mut stream| {
                stream.set_read_timeout(Some(Duration::from_secs(1)))?;
                stream.write_all(format!("switchxkblayout all {index}").as_bytes())?;
                let mut answer = String::new();
                stream.read_to_string(&mut answer)?;
                Ok(answer)
            });
            match asked {
                Ok(answer) if answer.trim() == "ok" => return,
                Ok(answer) => glib::g_warning!("skyarch", "the layout stays: {answer}"),
                Err(_) => {}
            }
        }
    });
}

/// Those of every Hyprland of this account, the newest first: one that is gone doesn't answer.
fn sockets() -> Vec<PathBuf> {
    let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") else {
        return Vec::new();
    };
    let folders = fs::read_dir(PathBuf::from(runtime).join("hypr"));
    let mut found: Vec<(SystemTime, PathBuf)> = folders
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    found.sort_by_key(|(made, _)| std::cmp::Reverse(*made));
    found
        .into_iter()
        .map(|(_, folder)| folder.join(".socket.sock"))
        .collect()
}
