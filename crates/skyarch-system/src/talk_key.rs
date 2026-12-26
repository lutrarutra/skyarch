//! The key, or the mouse button, that is held or tapped to talk to the agent, and the one to dictate with:
//! how it is written, what people call it, and which ones can't be it. It then does nothing else, so one that is needed for
//! writing or clicking is refused, with the reason.

use std::fmt;

use crate::super_key;

/// Super + T.
pub const DEFAULT: &str = "SUPER + t";
/// The one to dictate with: Super + D.
pub const DICTATION: &str = "SUPER + d";
/// The modifiers: as Hyprland's config names them, as people do (but see [`super_key`]), and Hyprland's bit for each.
const MODIFIERS: [(&str, &str, u32); 4] = [
    ("SUPER", "Super", 64),
    ("CTRL", "Ctrl", 4),
    ("ALT", "Alt", 8),
    ("SHIFT", "Shift", 1),
];
const SUPER: u32 = 64;
const CAPS_LOCK: &str = "Caps_Lock";
/// xkb's number of it: with Caps Lock turned off it has no name any more.
const CAPS_LOCK_CODE: u32 = 66;
/// Modifiers that can be it by themselves: few shortcuts are typed with the right ones.
const RIGHT: [(&str, &str, u32); 3] = [
    ("Alt_R", "Right Alt", 8),
    ("Control_R", "Right Ctrl", 4),
    ("Super_R", "Right Super", 64),
];
/// What xkb calls the keys whose names say little.
const NAMES: [(&str, &str); 22] = [
    ("space", "Space"),
    ("comma", ","),
    ("period", "."),
    ("slash", "/"),
    ("backslash", "\\"),
    ("minus", "-"),
    ("equal", "="),
    ("semicolon", ";"),
    ("apostrophe", "'"),
    ("grave", "`"),
    ("bracketleft", "["),
    ("bracketright", "]"),
    ("less", "<"),
    ("plus", "+"),
    ("numbersign", "#"),
    ("Return", "Enter"),
    ("BackSpace", "Backspace"),
    ("Print", "Print Screen"),
    ("Prior", "Page Up"),
    ("Page_Up", "Page Up"),
    ("Next", "Page Down"),
    ("Page_Down", "Page Down"),
];
const LEFT_BUTTON: u32 = 272;
const RIGHT_BUTTON: u32 = 273;
const MIDDLE_BUTTON: u32 = 274;

/// One that can be it, with the modifiers to hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TalkKey {
    /// Hyprland's bits.
    modifiers: u32,
    /// As xkb names it, or `mouse:275` (the kernel's number of the button).
    key: String,
}

impl Default for TalkKey {
    fn default() -> TalkKey {
        TalkKey {
            modifiers: 64,
            key: "t".into(),
        }
    }
}

/// As Hyprland's config has it: `SUPER + t`; but `Caps_Lock` by its name.
impl fmt::Display for TalkKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (name, ..) in self.held() {
            write!(f, "{name} + ")?;
        }
        f.write_str(&self.key)
    }
}

impl TalkKey {
    /// The one written like that, or why it can't be it, as a sentence.
    pub fn parse(text: &str) -> Result<TalkKey, String> {
        let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
        let key = parts.pop().unwrap_or_default();
        let mut modifiers = 0;
        for part in parts {
            let known = MODIFIERS
                .iter()
                .find(|(name, ..)| name.eq_ignore_ascii_case(part));
            let (.., bit) = known.ok_or_else(|| format!("{part} is no modifier."))?;
            modifiers |= bit;
        }
        // It goes into Hyprland's config.
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == ':';
        if key.is_empty() || !key.chars().all(plain) {
            return Err("That key isn't known.".into());
        }
        // A letter with Shift is another one's name.
        let mut letter = key.chars();
        let key = match (letter.next(), letter.next()) {
            (Some(letter), None) => letter.to_ascii_lowercase().to_string(),
            _ => key.to_owned(),
        };
        let talk = TalkKey { modifiers, key };
        talk.refused().map_or(Ok(talk), Err)
    }

    fn held(&self) -> impl Iterator<Item = &'static (&'static str, &'static str, u32)> {
        let held = self.modifiers;
        MODIFIERS.iter().filter(move |(.., bit)| held & bit != 0)
    }

    pub fn is_caps_lock(&self) -> bool {
        self.key == CAPS_LOCK
    }

    /// The button's number, for a mouse's.
    fn button(&self) -> Option<u32> {
        self.key.strip_prefix("mouse:")?.parse().ok()
    }

    /// What Hyprland binds.
    pub fn bound(&self) -> String {
        let mut bound = self.to_string();
        if self.is_caps_lock() {
            let modifiers = bound.len() - self.key.len();
            bound.replace_range(modifiers.., &format!("code:{CAPS_LOCK_CODE}"));
        }
        bound
    }

    /// What xkb calls the key itself, or `mouse:275`.
    pub fn name(&self) -> &str {
        &self.key
    }

    /// Whether a binding with these modifiers, for the key of this name or number, is for the same key.
    pub fn is(&self, modifiers: u32, key: &str, code: u32) -> bool {
        let own = RIGHT.iter().find(|(name, ..)| *name == self.key);
        let held = self.modifiers | own.map_or(0, |(.., bit)| *bit);
        let same =
            self.key.eq_ignore_ascii_case(key) || (self.is_caps_lock() && code == CAPS_LOCK_CODE);
        held == modifiers && same
    }

    /// The bindings that drop what is said: Super + Escape, also while this one's own modifiers are held.
    pub fn cancelled_by(&self) -> Vec<String> {
        let own = RIGHT.iter().find(|(name, ..)| *name == self.key);
        let held = 64 | self.modifiers | own.map_or(0, |(.., bit)| *bit);
        let cancel = |modifiers| {
            let key = "escape".to_owned();
            TalkKey { modifiers, key }.to_string()
        };
        let mut all = vec![cancel(64)];
        if held != 64 {
            all.push(cancel(held));
        }
        all
    }

    /// What people call it: `Super + T`.
    pub fn words(&self) -> String {
        self.named(super_key::cap())
    }

    /// The same as it is spoken, for screen readers.
    pub fn spoken(&self) -> String {
        self.named(super_key::word())
    }

    /// What it is called where Super is `logo`.
    fn named(&self, logo: &str) -> String {
        let held = self.held().map(|(_, name, bit)| match *bit {
            SUPER => logo.to_owned(),
            _ => (*name).to_owned(),
        });
        let all: Vec<String> = held.chain([self.key_words(logo)]).collect();
        all.join(" + ")
    }

    fn key_words(&self, logo: &str) -> String {
        if self.key == "Super_R" {
            return format!("Right {logo}");
        }
        if let Some(button) = self.button() {
            return match button {
                LEFT_BUTTON => "Left mouse button".into(),
                RIGHT_BUTTON => "Right mouse button".into(),
                MIDDLE_BUTTON => "Middle mouse button".into(),
                275 => "Side mouse button (back)".into(),
                276 => "Side mouse button (forward)".into(),
                more => format!("Mouse button {}", more.saturating_sub(LEFT_BUTTON - 1)),
            };
        }
        let right = RIGHT.iter().map(|(name, words, _)| (*name, *words));
        let named = right
            .chain(NAMES)
            .find(|(name, _)| *name == self.key)
            .map(|(_, words)| words.to_owned());
        named.unwrap_or_else(|| {
            let name = self.key.strip_prefix("XF86").unwrap_or(&self.key);
            match name.len() {
                1 => name.to_uppercase(),
                _ => name.replace('_', " "),
            }
        })
    }

    /// Why it can't be it; none if it can.
    fn refused(&self) -> Option<String> {
        let key = self.key.as_str();
        let (words, logo) = (self.words(), super_key::word());
        if key.starts_with("mouse") {
            return match self.button() {
                Some(LEFT_BUTTON | RIGHT_BUTTON) => {
                    Some("The left and the right mouse button are needed for clicking.".into())
                }
                Some(button) if button > RIGHT_BUTTON && button < 288 => None,
                _ => Some("That mouse button isn't known.".into()),
            };
        }
        if key.contains(':') {
            return Some("That key isn't known.".into());
        }
        if self.is_caps_lock() || RIGHT.iter().any(|(name, ..)| *name == key) {
            // With another one held it is a shortcut like any other.
            return None;
        }
        if key == "ISO_Level3_Shift" {
            return Some(
                "Alt Gr writes characters such as @ and € with your keyboard layout.".into(),
            );
        }
        if ["_L", "_R"].iter().any(|side| key.ends_with(side)) || key.starts_with("ISO_") {
            return Some(format!(
                "{words} is part of other shortcuts. Press another key with it, or take the right Alt, Ctrl or \
                 {logo} key."
            ));
        }
        let power = [
            "PowerOff",
            "PowerDown",
            "Sleep",
            "Suspend",
            "Hibernate",
            "WakeUp",
        ];
        if let Some(name) = key.strip_prefix("XF86") {
            let system = power.contains(&name) || name.starts_with("Switch_VT");
            return system.then(|| format!("{words} is the computer's own."));
        }
        if key == "Num_Lock" {
            return Some("Num Lock switches the number keys.".into());
        }
        let function = key.strip_prefix('F').and_then(|n| n.parse::<u8>().ok());
        let silent = [
            "Pause",
            "Scroll_Lock",
            "Print",
            "Sys_Req",
            "Menu",
            "Insert",
            "Help",
        ];
        let writes_nothing = function.is_some() || silent.contains(&key);
        let shift = self.modifiers & !1 == 0;
        if shift && !writes_nothing {
            let why = match key {
                "Escape" => "closes and cancels things".to_owned(),
                "Left" | "Right" | "Up" | "Down" | "Home" | "End" | "Prior" | "Next"
                | "Page_Up" | "Page_Down" => "moves about in a text".into(),
                "Tab" | "ISO_Left_Tab" | "Return" | "KP_Enter" | "BackSpace" | "Delete" => {
                    "is needed for writing".into()
                }
                _ => "writes something".into(),
            };
            return Some(format!(
                "{words} {why}. Hold {logo}, Ctrl or Alt with it, or take a key that writes nothing."
            ));
        }
        let everywhere = [
            ("c", "copies"),
            ("v", "pastes"),
            ("x", "cuts"),
            ("z", "undoes"),
            ("a", "selects all"),
            ("s", "saves"),
        ];
        let does = everywhere.iter().find(|(name, _)| *name == key);
        does.filter(|_| self.modifiers == 4)
            .map(|(_, does)| format!("{words} {does} in most apps."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> String {
        TalkKey::parse(text).unwrap().words()
    }

    #[test]
    fn what_writes_nothing_can_be_it_by_itself() {
        for (text, called) in [
            ("Caps_Lock", "Caps Lock"),
            ("Alt_R", "Right Alt"),
            ("Super_R", "Right Super"),
            ("F5", "F5"),
            ("F13", "F13"),
            ("Pause", "Pause"),
            ("mouse:274", "Middle mouse button"),
            ("mouse:275", "Side mouse button (back)"),
            ("mouse:279", "Mouse button 8"),
            ("XF86Search", "Search"),
        ] {
            assert_eq!(words(text), called);
        }
        assert_eq!(words(DEFAULT), "Super + T");
        assert_eq!(TalkKey::parse(DEFAULT).unwrap(), TalkKey::default());
        assert_eq!(words("shift+super + comma"), "Super + Shift + ,");
        assert_eq!(words("CTRL + ALT + space"), "Ctrl + Alt + Space");
        super_key::as_on_mac(true);
        assert_eq!(
            (words(DEFAULT).as_str(), words("Super_R").as_str()),
            ("⌘ + T", "Right ⌘")
        );
        assert_eq!(TalkKey::default().spoken(), "Command + T");
        assert_eq!(TalkKey::default().to_string(), DEFAULT);
    }

    #[test]
    fn what_writes_or_clicks_is_refused_with_the_reason() {
        for (text, why) in [
            ("t", "T writes something"),
            ("SHIFT + T", "writes something"),
            ("space", "writes something"),
            ("odiaeresis", "writes something"),
            ("Return", "needed for writing"),
            ("Left", "moves about"),
            ("Escape", "cancels"),
            ("mouse:272", "clicking"),
            ("SUPER + mouse:273", "clicking"),
            ("Shift_L", "part of other shortcuts"),
            ("Super_L", "part of other shortcuts"),
            ("ISO_Level3_Shift", "Alt Gr"),
            ("Num_Lock", "number keys"),
            ("CTRL + c", "copies"),
            ("XF86PowerOff", "computer's own"),
            ("CTRL + ALT + XF86Switch_VT_2", "computer's own"),
            ("mouse:9999", "isn't known"),
            ("code:38", "isn't known"),
            ("", "isn't known"),
            ("t\" })", "isn't known"),
            ("HYPER + t", "no modifier"),
        ] {
            let refused = TalkKey::parse(text).unwrap_err();
            assert!(refused.contains(why), "{text}: {refused}");
        }
    }

    #[test]
    fn it_is_bound_and_compared_as_hyprland_does() {
        let key = |text: &str| TalkKey::parse(text).unwrap();
        assert_eq!(key("Caps_Lock").bound(), "code:66");
        assert_eq!(key("SUPER + Caps_Lock").bound(), "SUPER + code:66");
        assert_eq!(key("super + SHIFT + T").bound(), "SUPER + SHIFT + t");
        assert!(key("SUPER + f").is(64, "F", 0));
        assert!(!key("SUPER + f").is(65, "F", 0));
        assert!(key("Caps_Lock").is(0, "", 66));
        assert!(key("Alt_R").is(8, "ALT_R", 0));
        assert_eq!(key(DEFAULT).cancelled_by(), ["SUPER + escape"]);
        assert_eq!(key("F9").cancelled_by(), ["SUPER + escape"]);
        let held = ["SUPER + escape", "SUPER + ALT + escape"];
        assert_eq!(key("Alt_R").cancelled_by(), held);
    }
}
