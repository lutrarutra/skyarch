//! Characters, keys and key combinations as XKB keysyms.

use std::fmt;
use std::str::FromStr;

/// An XKB keysym: the symbol a key produces (`0x6c` is `l`, `0xff0d` is Return).
pub type Keysym = u32;

const RETURN: Keysym = 0xff0d;
const TAB: Keysym = 0xff09;
const BACKSPACE: Keysym = 0xff08;

/// The keysym that types `c`, or `None` for control characters other than newline and tab.
///
/// Latin-1 characters have keysyms equal to their code point; every other Unicode character has
/// the keysym `0x0100_0000 + code point` (the rule in `xkbcommon-keysyms.h`).
pub fn keysym_for_char(c: char) -> Option<Keysym> {
    match c {
        '\n' => Some(RETURN),
        '\t' => Some(TAB),
        c if c.is_control() => None,
        c => {
            let code = u32::from(c);
            if (0x20..=0x7e).contains(&code) || (0xa0..=0xff).contains(&code) {
                Some(code)
            } else {
                Some(0x0100_0000 + code)
            }
        }
    }
}

/// Modifier keys held during a key combination, as bits of the XKB real modifier mask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers(u32);

impl Modifiers {
    /// No modifiers.
    pub const NONE: Modifiers = Modifiers(0);
    /// Shift (XKB real modifier `Shift`).
    pub const SHIFT: Modifiers = Modifiers(1 << 0);
    /// Control (XKB real modifier `Control`).
    pub const CTRL: Modifiers = Modifiers(1 << 2);
    /// Alt (XKB real modifier `Mod1`).
    pub const ALT: Modifiers = Modifiers(1 << 3);
    /// Super, the logo key (XKB real modifier `Mod4`).
    pub const SUPER: Modifiers = Modifiers(1 << 6);

    /// The mask as the virtual keyboard's `modifiers` request takes it.
    pub fn mask(self) -> u32 {
        self.0
    }

    /// Whether every modifier in `other` is held.
    pub fn contains(self, other: Modifiers) -> bool {
        self.0 & other.0 == other.0
    }

    /// The individual modifiers held, in a fixed order.
    pub fn iter(self) -> impl Iterator<Item = Modifiers> {
        [
            Modifiers::SUPER,
            Modifiers::CTRL,
            Modifiers::ALT,
            Modifiers::SHIFT,
        ]
        .into_iter()
        .filter(move |m| self.contains(*m))
    }
}

impl std::ops::BitOr for Modifiers {
    type Output = Modifiers;

    fn bitor(self, rhs: Modifiers) -> Modifiers {
        Modifiers(self.0 | rhs.0)
    }
}

/// A key with modifiers held, such as `ctrl+l`, `super+q` or `enter`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyCombo {
    /// The modifiers held while the key is pressed.
    pub modifiers: Modifiers,
    /// The key pressed.
    pub keysym: Keysym,
}

impl KeyCombo {
    /// Whether this is the kill switch, Super + Ctrl + Backspace, which stops the agent. The agent
    /// never presses it: a request that could stop the kill switch from working must fail.
    pub fn is_kill_switch(&self) -> bool {
        self.keysym == BACKSPACE && self.modifiers.contains(Modifiers::SUPER | Modifiers::CTRL)
    }

    /// Whether it types a character, alone or with Shift, and does nothing else. Keysyms of
    /// characters are below the function keys' (0xfd00 to 0xffff, Enter and Tab among them) or, by
    /// their Unicode number, from 0x01000020.
    pub fn types_a_character(&self) -> bool {
        Modifiers::SHIFT.contains(self.modifiers)
            && ((0x20..0xfd00).contains(&self.keysym) || self.keysym >= 0x0100_0020)
    }
}

/// Named keys accepted in key combinations, with their keysyms.
const NAMED_KEYS: &[(&str, Keysym)] = &[
    ("enter", RETURN),
    ("return", RETURN),
    ("tab", TAB),
    ("space", 0x20),
    ("backspace", BACKSPACE),
    ("delete", 0xffff),
    ("escape", 0xff1b),
    ("esc", 0xff1b),
    ("insert", 0xff63),
    ("home", 0xff50),
    ("end", 0xff57),
    ("pageup", 0xff55),
    ("pagedown", 0xff56),
    ("left", 0xff51),
    ("up", 0xff52),
    ("right", 0xff53),
    ("down", 0xff54),
    ("menu", 0xff67),
    ("print", 0xff61),
    ("plus", 0x2b),
    ("minus", 0x2d),
];

/// Why a key combination didn't parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseKeyError(String);

impl fmt::Display for ParseKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ParseKeyError {}

impl FromStr for KeyCombo {
    type Err = ParseKeyError;

    /// Parses `ctrl+shift+t`, `super+q`, `f5`, `enter`, `a`. Modifier and key names are case
    /// insensitive; `+` itself is written `plus`.
    fn from_str(s: &str) -> Result<KeyCombo, ParseKeyError> {
        let parts: Vec<&str> = s.split('+').map(str::trim).collect();
        let (key, modifier_names) = parts
            .split_last()
            .filter(|(key, _)| !key.is_empty())
            .ok_or_else(|| ParseKeyError(format!("{s:?}: no key")))?;
        let mut modifiers = Modifiers::NONE;
        for name in modifier_names {
            modifiers = modifiers
                | match name.to_ascii_lowercase().as_str() {
                    "ctrl" | "control" => Modifiers::CTRL,
                    "shift" => Modifiers::SHIFT,
                    "alt" => Modifiers::ALT,
                    "super" | "logo" | "meta" | "win" | "command" | "cmd" | "⌘" => {
                        Modifiers::SUPER
                    }
                    other => {
                        return Err(ParseKeyError(format!("{s:?}: unknown modifier {other:?}")));
                    }
                };
        }
        Ok(KeyCombo {
            modifiers,
            keysym: parse_key(key)
                .ok_or_else(|| ParseKeyError(format!("{s:?}: unknown key {key:?}")))?,
        })
    }
}

fn parse_key(key: &str) -> Option<Keysym> {
    let lower = key.to_ascii_lowercase();
    if let Some((_, keysym)) = NAMED_KEYS.iter().find(|(name, _)| *name == lower) {
        return Some(*keysym);
    }
    if let Some(n) = lower.strip_prefix('f').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&n)
    {
        // F1 is 0xffbe, the rest follow in order.
        return Some(0xffbe + n - 1);
    }
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        // A single character names its key; letters as lowercase, as shortcuts are written.
        (Some(c), None) => keysym_for_char(c.to_ascii_lowercase()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters_map_to_keysyms() {
        assert_eq!(keysym_for_char('a'), Some(0x61));
        assert_eq!(keysym_for_char('A'), Some(0x41));
        assert_eq!(keysym_for_char(' '), Some(0x20));
        assert_eq!(keysym_for_char('ä'), Some(0xe4));
        assert_eq!(keysym_for_char('€'), Some(0x0100_20ac));
        assert_eq!(keysym_for_char('😀'), Some(0x0101_f600));
        assert_eq!(keysym_for_char('\n'), Some(RETURN));
        assert_eq!(keysym_for_char('\u{7}'), None);
    }

    #[test]
    fn combos_parse() {
        let combo: KeyCombo = "ctrl+l".parse().unwrap();
        assert_eq!(combo.modifiers, Modifiers::CTRL);
        assert_eq!(combo.keysym, 0x6c);
        let combo: KeyCombo = "Ctrl+Shift+T".parse().unwrap();
        assert_eq!(combo.modifiers, Modifiers::CTRL | Modifiers::SHIFT);
        assert_eq!(combo.keysym, 0x74);
        assert_eq!("enter".parse::<KeyCombo>().unwrap().keysym, RETURN);
        assert_eq!("f5".parse::<KeyCombo>().unwrap().keysym, 0xffc2);
        assert_eq!("super+plus".parse::<KeyCombo>().unwrap().keysym, 0x2b);
        // As a Mac's person calls it, and the agent is told it there.
        for name in ["command", "Cmd", "⌘"] {
            assert_eq!(format!("{name}+a").parse::<KeyCombo>(), "super+a".parse());
        }
        assert!("ctrl+".parse::<KeyCombo>().is_err());
        assert!("hyper+a".parse::<KeyCombo>().is_err());
        assert!("ctrl+nokey".parse::<KeyCombo>().is_err());
    }

    #[test]
    fn the_kill_switch_is_recognized_with_extra_modifiers_too() {
        let kill: KeyCombo = "super+ctrl+backspace".parse().unwrap();
        assert!(kill.is_kill_switch());
        let with_shift: KeyCombo = "ctrl+shift+super+backspace".parse().unwrap();
        assert!(with_shift.is_kill_switch());
        let plain: KeyCombo = "ctrl+backspace".parse().unwrap();
        assert!(!plain.is_kill_switch());
    }
}
