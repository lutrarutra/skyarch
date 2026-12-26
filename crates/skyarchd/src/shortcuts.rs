//! The desktop's shortcuts ([`skyarch_system::shortcuts`]) as Hyprland has them, and the user's changes to them.
//!
//! skyarch's Hyprland configuration names its shortcuts and tells of them; whatever else Hyprland has is
//! from the user's own configuration, or the key to talk with, and is only shown. A change is written into
//! `~/.config/skyarch/shortcuts`, which that configuration reads again at once. If Hyprland doesn't have the
//! keys then, the file goes back to what it was.

use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use skyarch_hypr::{Bind, Instance};
use skyarch_system::kept;
use skyarch_system::keys::Keys;
use skyarch_system::shortcuts::{Changes, FILE, Needed, Other, Shortcuts, edited};

use crate::desktop::Error;

const NOT_THERE: &str = "Hyprland runs without skyarch's shortcuts, or with those of an older version: log out and in again.";
/// How skyarch's configuration describes the bindings of the keys to talk and to dictate with, which the settings have
/// at Voice.
const VOICE: [&str; 3] = [
    "Talk to the agent",
    "Dictate into the app in front",
    "Drop what you are saying to the agent",
];
/// The largest file that the configuration reads.
const MAX_FILE: usize = 65536;

/// All that Hyprland has now.
pub fn read(hyprland: &Instance) -> Result<Shortcuts, Error> {
    let (mut all, own) = Shortcuts::told(&hyprland.shortcuts()?).ok_or(NOT_THERE)?;
    all.others = others(&hyprland.binds()?, &own);
    Ok(all)
}

/// The bindings that aren't among `own`, by their numbers.
fn others(binds: &[Bind], own: &BTreeSet<String>) -> Vec<Other> {
    let others = binds.iter().filter(|bind| !own.contains(&bind.arg));
    let mut all: Vec<Other> = others
        .map(|bind| {
            let keys = Keys::bound(bind.modmask, &bind.key, bind.keycode, bind.release);
            let mut shown = keys.as_ref().map_or("Any key".into(), Keys::words);
            if !bind.submap.is_empty() {
                shown = format!("{shown}, in “{}”", bind.submap);
            }
            // One that only listens takes the key from nobody, and a submap's is there only while that is on.
            let takes = bind.submap.is_empty() && !bind.non_consuming;
            Other {
                keys: keys.filter(|_| takes).map(|keys| keys.to_string()),
                shown,
                description: bind.description.trim_end_matches('.').to_owned(),
                ours: VOICE.contains(&bind.description.as_str()),
            }
        })
        .collect();
    // One key is often bound twice, as for the press and the release.
    let mut seen = Vec::new();
    all.retain(|other| {
        let new = !seen.contains(other);
        if new {
            seen.push(other.clone());
        }
        new
    });
    all
}

/// The bindings that stop the agent or answer its approvals, whichever keys the user gave them.
pub fn answering(hyprland: &Instance) -> Result<Vec<Bind>, Error> {
    // Without skyarch's configuration there are none.
    let Some((all, _)) = Shortcuts::told(&hyprland.shortcuts()?) else {
        return Ok(Vec::new());
    };
    let theirs = all
        .shortcuts
        .iter()
        .filter(|one| one.needed == Needed::Answers);
    let keys: Vec<Keys> = theirs.flat_map(|one| one.keys()).collect();
    let mut binds = hyprland.binds()?;
    binds.retain(|bind| {
        Keys::bound(bind.modmask, &bind.key, bind.keycode, bind.release)
            .is_some_and(|its| keys.contains(&its))
    });
    Ok(binds)
}

/// Whether keys are being chosen in the settings: only what stops the agent or shuts the microphone works then, and goes on to
/// their window. Hyprland itself ends that after some seconds.
pub fn choosing(hyprland: &Instance, on: bool) -> Result<(), Error> {
    Ok(hyprland.eval(&format!("skyarch_choosing({on})"))?)
}

/// Makes `changes`, all of them or none, or says why it can't be.
pub fn change(hyprland: &Instance, changes: &Changes) -> Result<(), Error> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let all = read(hyprland)?;
    let wanted = all.with(changes)?;
    let path = kept::file(FILE).ok_or("There is no home folder to keep the shortcuts in.")?;
    let path = kept::target(&path)?;
    let before = match fs::read(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        bytes => Some(bytes?),
    };
    let text = before.as_deref().map(understood);
    if text == Some(None) {
        fs::rename(&path, kept::free(&path))?;
    }
    let text = text.flatten().unwrap_or_default();
    kept::write(&path, edited(text, &all, &wanted).as_bytes())?;
    let done = again(hyprland).and_then(|()| {
        let now = read(hyprland)?;
        let differs = wanted.iter().find(|(name, keys)| {
            let has = now.find(name).map(|one| one.keys()).unwrap_or_default();
            has != **keys
        });
        match differs {
            None => Ok(()),
            Some((name, _)) => {
                let what = all.find(name).map_or("The new shortcut", |one| one.description.as_str());
                Err(format!("“{what}” can't have those keys: your own Hyprland config takes them away, or Hyprland doesn't know them.").into())
            }
        }
    });
    if done.is_err() {
        back(&path, before.as_deref())?;
        again(hyprland)?;
    }
    done
}

/// Has Hyprland read the file again, and tell the shell.
fn again(hyprland: &Instance) -> Result<(), Error> {
    Ok(hyprland.eval("skyarch_shortcuts_read()")?)
}

/// The file's text, unless it is none that the configuration reads.
fn understood(bytes: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(bytes).ok()?;
    (!text.contains('\0') && text.len() < MAX_FILE).then_some(text)
}

fn back(path: &Path, before: Option<&[u8]>) -> Result<(), Error> {
    match before {
        Some(bytes) => kept::write(path, bytes)?,
        None => fs::remove_file(path)?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bind(modmask: u32, key: &str, description: &str, arg: &str) -> Bind {
        Bind {
            modmask,
            key: key.into(),
            keycode: 0,
            description: description.into(),
            dispatcher: "__lua".into(),
            arg: arg.into(),
            submap: String::new(),
            non_consuming: false,
            release: false,
        }
    }

    #[test]
    fn what_isnt_skyarchs_is_shown_as_somebody_elses() {
        let binds = [
            bind(64, "C", "Close the window", "1"),
            bind(64, "g", "My game.", "2"),
            bind(64, "t", VOICE[0], "3"),
            Bind {
                release: true,
                ..bind(64, "t", VOICE[0], "4")
            },
            Bind {
                submap: "resize".into(),
                ..bind(0, "h", "", "5")
            },
            Bind {
                non_consuming: true,
                ..bind(0, "mouse:275", "", "6")
            },
            bind(0, "", "", "7"),
        ];
        skyarch_system::super_key::as_on_mac(false);
        let all = others(&binds, &BTreeSet::from(["1".to_owned()]));
        let shown: Vec<&str> = all.iter().map(|other| other.shown.as_str()).collect();
        assert_eq!(
            shown,
            [
                "Super + G",
                "Super + T",
                "H, in “resize”",
                "Side button (back)",
                "Any key"
            ]
        );
        assert_eq!(all[0].description, "My game");
        assert!(all[1].ours && !all[0].ours);
        // Only the first two have keys that nobody else can have.
        let taken: Vec<bool> = all.iter().map(|other| other.keys.is_some()).collect();
        assert_eq!(taken, [true, true, false, false, false]);
    }

    #[test]
    fn a_file_that_is_no_text_isnt_changed() {
        assert_eq!(
            understood(b"close = SUPER + W\n"),
            Some("close = SUPER + W\n")
        );
        for bad in [&b"\xff\xfe"[..], b"a\0b", &[b' '; MAX_FILE]] {
            assert_eq!(understood(bad), None);
        }
    }
}
