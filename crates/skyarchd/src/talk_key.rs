//! The key to talk with and the one to dictate with ([`skyarch_system::talk_key`]), as Hyprland has them.
//! They are kept with the displays' and the keyboard's settings ([`crate::saved`]), and given to Hyprland
//! when the daemon starts and whenever its config was read again: that one binds Super + T by itself, and
//! nothing for dictation (`skyarch_talk_key` and `skyarch_dictation_key` in config/hypr/skyarch.lua, which
//! also keep the agent's keyboard and pointer from them). Super + D is taken for it only where it does
//! nothing else: somebody may have had a shortcut there before skyarch wanted it.
//!
//! Caps Lock as one of them no longer switches capitals: xkb is told so (`caps:none`), so its light stays off, too.

use std::sync::atomic::{AtomicBool, Ordering};

use skyarch_hypr::{Bind, Instance, lua_string};
use skyarch_system::talk_key::{DEFAULT, DICTATION, TalkKey};

use crate::desktop::{self, Error};
use crate::saved::Saved;

/// What xkb calls a Caps Lock that does nothing.
const NO_CAPS: &str = "caps:none";
/// Super + D does something else, so there is no key to dictate with until one is chosen.
static NO_DICTATION: AtomicBool = AtomicBool::new(false);

/// Which of the two keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    Talk,
    Dictate,
}

impl Which {
    /// What the setting is called on the bus.
    pub fn setting(self) -> &'static str {
        match self {
            Which::Talk => "talk_key",
            Which::Dictate => "dictation_key",
        }
    }

    /// How the config describes its binding.
    fn description(self) -> &'static str {
        match self {
            Which::Talk => "Talk to the agent",
            Which::Dictate => "Dictate into the app in front",
        }
    }

    /// What binds it there.
    fn function(self) -> &'static str {
        match self {
            Which::Talk => "skyarch_talk_key",
            Which::Dictate => "skyarch_dictation_key",
        }
    }

    fn default(self) -> &'static str {
        match self {
            Which::Talk => DEFAULT,
            Which::Dictate => DICTATION,
        }
    }

    fn saved(self, saved: &Saved) -> &Option<String> {
        match self {
            Which::Talk => &saved.talk_key,
            Which::Dictate => &saved.dictation_key,
        }
    }

    fn save(self, saved: &mut Saved, key: Option<String>) {
        match self {
            Which::Talk => saved.talk_key = key,
            Which::Dictate => saved.dictation_key = key,
        }
    }
}

/// The one kept; the default where none is, or one that can't be it.
pub fn kept(which: Which, saved: &Saved) -> TalkKey {
    let default = || TalkKey::parse(which.default()).unwrap_or_default();
    let Some(text) = which.saved(saved) else {
        return default();
    };
    TalkKey::parse(text).unwrap_or_else(|why| {
        eprintln!("skyarchd: {text} can't be the {}: {why}", which.setting());
        default()
    })
}

/// The one kept for dictation, as Hyprland has it; none where Super + D does something else.
pub fn dictates(key: &TalkKey) -> Option<&TalkKey> {
    let taken = NO_DICTATION.load(Ordering::Relaxed) && key.to_string() == DICTATION;
    (!taken).then_some(key)
}

/// Whether Caps Lock is one of them.
pub fn takes_caps_lock(saved: &Saved) -> bool {
    [Which::Talk, Which::Dictate]
        .iter()
        .any(|which| kept(*which, saved).is_caps_lock())
}

/// Makes `text` that key, and keeps it; the default for an empty one. Says why it can't be it.
pub fn choose(which: Which, hyprland: &Instance, text: &str) -> Result<(), String> {
    let text = if text.is_empty() {
        which.default()
    } else {
        text
    };
    let key = TalkKey::parse(text)?;
    if let Some(other) = used(which, hyprland, &key)? {
        return Err(format!("{} is already used: {other}.", key.words()));
    }
    let said = |e: Error| e.to_string();
    let before = takes_caps_lock(&Saved::load());
    bind(which, hyprland, &key).map_err(said)?;
    if key.is_caps_lock() {
        let options = options(hyprland, &Saved::load()).map_err(said)?;
        set_options(hyprland, &without_caps(&options)).map_err(said)?;
    }
    let chosen = key.to_string();
    let chosen = (chosen != which.default()).then_some(chosen);
    Saved::change(|saved| which.save(saved, chosen)).map_err(said)?;
    if which == Which::Dictate {
        NO_DICTATION.store(false, Ordering::Relaxed);
    }
    if before && !takes_caps_lock(&Saved::load()) {
        // What Caps Lock did before is in Hyprland's config. What is kept is applied after it.
        crate::startup::reload(hyprland)?;
    }
    Ok(())
}

/// What else Hyprland does with `key`, in words; none if it's free.
fn used(which: Which, hyprland: &Instance, key: &TalkKey) -> Result<Option<String>, String> {
    let binds = hyprland.binds().map_err(|e| e.to_string())?;
    let mut layout = None;
    let has = |code| {
        // Read once, and only where the config names keys by their place.
        let layout = layout.get_or_insert_with(|| {
            let names = hyprland.keyboard_layout().ok()?;
            desktop::compile(&names).ok()
        });
        let there = layout.as_ref().and_then(|l| l.levels(code)[0]);
        there.is_some() && there == skyarch_wayland::keysym_named(key.name())
    };
    Ok(taken(which, key, &binds, has))
}

/// Gives Hyprland those kept. Its config may just have been read, and has the default one to talk with then.
pub fn apply(hyprland: &Instance, saved: &Saved) -> Result<(), Error> {
    if saved.talk_key.is_some() {
        bind(Which::Talk, hyprland, &kept(Which::Talk, saved))?;
    }
    let dictation = kept(Which::Dictate, saved);
    let other = match saved.dictation_key {
        Some(_) => None,
        // Not known counts as taken, and nothing else fails with it.
        None => used(Which::Dictate, hyprland, &dictation).unwrap_or_else(Some),
    };
    NO_DICTATION.store(other.is_some(), Ordering::Relaxed);
    match other {
        None => bind(Which::Dictate, hyprland, &dictation)?,
        Some(other) => eprintln!(
            "skyarchd: there is no key to dictate with, as {} may be taken: {other}",
            dictation.words()
        ),
    }
    if takes_caps_lock(saved) {
        let options = options(hyprland, saved)?;
        let wanted = without_caps(&options);
        if hyprland.keyboard_layout()?.options != wanted {
            set_options(hyprland, &wanted)?;
        }
    }
    Ok(())
}

fn bind(which: Which, hyprland: &Instance, key: &TalkKey) -> Result<(), Error> {
    let cancel: Vec<String> = key.cancelled_by().iter().map(|k| lua_string(k)).collect();
    let bound = lua_string(&key.bound());
    let function = which.function();
    let code = format!("{function}({bound}, {{ {} }})", cancel.join(", "));
    Ok(hyprland.eval(&code)?)
}

/// What else `key` does, in words; none if it's free. `has` says whether that key is at a place, by xkb's number
/// of it: some shortcuts are bound by that, such as the screenshots'.
fn taken(
    which: Which,
    key: &TalkKey,
    binds: &[Bind],
    mut has: impl FnMut(u32) -> bool,
) -> Option<String> {
    let other = binds.iter().find(|bind| {
        let by_place = |has: &mut dyn FnMut(u32) -> bool| {
            bind.keycode != 0 && key.is(bind.modmask, key.name(), 0) && has(bind.keycode)
        };
        (key.is(bind.modmask, &bind.key, bind.keycode) || by_place(&mut has))
            // What only listens takes the key from nobody.
            && !bind.non_consuming
            && bind.submap.is_empty()
            && bind.description != which.description()
    })?;
    Some(match other.description.as_str() {
        "" => "Hyprland's config has a shortcut with it".into(),
        words => words.trim_end_matches('.').to_owned(),
    })
}

/// xkb's options without those of these keys.
fn options(hyprland: &Instance, saved: &Saved) -> Result<String, Error> {
    match &saved.keyboard_options {
        Some(options) => Ok(options.clone()),
        None => Ok(hyprland.keyboard_layout()?.options),
    }
}

fn set_options(hyprland: &Instance, options: &str) -> Result<(), Error> {
    let options = lua_string(options);
    let code = format!("hl.config({{ input = {{ kb_options = {options} }} }})");
    Ok(hyprland.eval(&code)?)
}

/// xkb's `options` with a Caps Lock that does nothing: others that give it something to do would win.
pub fn without_caps(options: &str) -> String {
    let others = options
        .split(',')
        .filter(|option| !option.is_empty() && !option.contains("caps"));
    others.chain([NO_CAPS]).collect::<Vec<_>>().join(",")
}

/// xkb's `options` as they are to be shown and kept: without what only these keys need.
pub fn others(options: &str) -> String {
    let others = options.split(',').filter(|option| *option != NO_CAPS);
    others.collect::<Vec<_>>().join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_lock_does_nothing_else() {
        assert_eq!(without_caps(""), "caps:none");
        assert_eq!(without_caps("caps:none"), "caps:none");
        let mine = "grp:alt_shift_toggle,ctrl:nocaps,compose:ralt";
        let done = "grp:alt_shift_toggle,compose:ralt,caps:none";
        assert_eq!(without_caps(mine), done);
        assert_eq!(others(done), "grp:alt_shift_toggle,compose:ralt");
        assert_eq!(others("caps:none"), "");
    }

    #[test]
    fn a_shortcut_in_use_is_named() {
        let bind = |modmask, key: &str, description: &str, non_consuming| Bind {
            modmask,
            key: key.into(),
            keycode: 0,
            description: description.into(),
            dispatcher: "__lua".into(),
            arg: String::new(),
            submap: String::new(),
            non_consuming,
            release: false,
        };
        // As the config has the screenshots'.
        let place = |keycode, description: &str| Bind {
            keycode,
            ..bind(5, "", description, false)
        };
        let binds = [
            place(12, "Take a screenshot of the whole screen"),
            place(13, "Take a screenshot of an area or a window"),
            place(14, "Choose what to take a screenshot of"),
            bind(64, "F", "Maximize the window", false),
            bind(64, "t", Which::Talk.description(), false),
            bind(64, "d", Which::Dictate.description(), false),
            bind(0, "mouse:275", "", true),
            bind(0, "XF86AudioMicMute", "", false),
        ];
        let taken = |text: &str| {
            let key = TalkKey::parse(text).unwrap();
            let digit = |code: u32| (code - 9).to_string() == key.name();
            taken(Which::Talk, &key, &binds, digit)
        };
        // Neither of the two is the other.
        assert_eq!(taken(DICTATION).unwrap(), "Dictate into the app in front");
        let talk = TalkKey::parse(DEFAULT).unwrap();
        let by = super::taken(Which::Dictate, &talk, &binds, |_| false);
        assert_eq!(by.unwrap(), "Talk to the agent");
        let own = TalkKey::parse(DICTATION).unwrap();
        assert_eq!(super::taken(Which::Dictate, &own, &binds, |_| false), None);
        for digit in ["3", "4", "5"] {
            let of = taken(&format!("CTRL + SHIFT + {digit}")).unwrap();
            assert!(of.contains("screenshot"), "{of}");
        }
        assert_eq!(taken("SUPER + f").unwrap(), "Maximize the window");
        assert!(taken("XF86AudioMicMute").unwrap().contains("Hyprland"));
        for free in [
            DEFAULT,
            "mouse:275",
            "SUPER + SHIFT + f",
            "Caps_Lock",
            "CTRL + SHIFT + 6",
        ] {
            assert_eq!(taken(free), None, "{free}");
        }
    }
}
