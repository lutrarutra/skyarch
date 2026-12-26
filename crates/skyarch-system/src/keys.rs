//! The keys of a shortcut: how they are written, what people call them, and which ones can't be one.
//!
//! They are written as in Hyprland's config: `SUPER + SHIFT + m`, `CTRL + mouse:275`. A key is named by what
//! the keyboard's first layout has on it without Shift, as Hyprland takes it, so a shortcut goes along with the letter to another
//! layout; but the digits' row by its places (`code:10` to `code:19`), as a French keyboard has digits only with Shift.
//! `SUPER` alone is that key tapped. For a family of keys their word stands in the key's place: `SUPER + arrows`.

use std::fmt;

use crate::super_key;

/// The modifiers: as Hyprland's config names them, as people do (but see [`super_key`]), and Hyprland's bit for each.
const MODIFIERS: [(&str, &str, u32); 4] = [
    ("SUPER", "Super", 64),
    ("CTRL", "Ctrl", 4),
    ("ALT", "Alt", 8),
    ("SHIFT", "Shift", 1),
];
pub(crate) const SUPER: u32 = 64;
const CTRL: u32 = 4;
const ALT: u32 = 8;
const SHIFT: u32 = 1;
/// What xkb calls the keys whose names say little.
const NAMES: [(&str, &str); 46] = [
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
    ("section", "§"),
    ("odiaeresis", "Ö"),
    ("adiaeresis", "Ä"),
    ("udiaeresis", "Ü"),
    ("aring", "Å"),
    ("ssharp", "ß"),
    ("return", "Enter"),
    ("backspace", "Backspace"),
    ("print", "Print Screen"),
    ("prior", "Page Up"),
    ("next", "Page Down"),
    ("escape", "Escape"),
    ("asterisk", "*"),
    ("onehalf", "½"),
    ("eacute", "É"),
    ("egrave", "È"),
    ("agrave", "À"),
    ("ugrave", "Ù"),
    ("ccedilla", "Ç"),
    ("ntilde", "Ñ"),
    ("oslash", "Ø"),
    ("ae", "Æ"),
    ("dead_circumflex", "^"),
    ("dead_acute", "´"),
    ("dead_grave", "`"),
    ("dead_diaeresis", "¨"),
    ("alt_r", "Right Alt"),
    ("control_r", "Right Ctrl"),
    ("alt_l", "Left Alt"),
    ("control_l", "Left Ctrl"),
    ("caps_lock", "Caps Lock"),
];
/// The keys that sound, light and players have, without `XF86`.
const MEDIA: [(&str, &str); 13] = [
    ("audioraisevolume", "Volume up"),
    ("audiolowervolume", "Volume down"),
    ("audiomute", "Mute"),
    ("audiomicmute", "Mute microphone"),
    ("monbrightnessup", "Brightness up"),
    ("monbrightnessdown", "Brightness down"),
    ("kbdbrightnessup", "Keyboard light up"),
    ("kbdbrightnessdown", "Keyboard light down"),
    ("audioplay", "Play"),
    ("audiopause", "Pause"),
    ("audionext", "Next track"),
    ("audioprev", "Previous track"),
    ("audiostop", "Stop"),
];
/// Keys that write nothing and move nothing: these can be a shortcut by themselves. As in skyarch.lua.
const SILENT: [&str; 7] = [
    "print",
    "sys_req",
    "pause",
    "scroll_lock",
    "menu",
    "insert",
    "help",
];
const LEFT_BUTTON: u32 = 272;
const RIGHT_BUTTON: u32 = 273;

/// Several keys that are one shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// 1 to 9, and 0.
    Digits,
    Arrows,
    /// The arrows left and right.
    Sides,
    /// The wheel, up and down.
    Wheel,
}

impl Family {
    const ALL: [(Family, &'static str, &'static str); 4] = [
        (Family::Digits, "digits", "1 … 0"),
        (Family::Arrows, "arrows", "Arrows"),
        (Family::Sides, "sides", "← →"),
        (Family::Wheel, "wheel", "Wheel"),
    ];

    fn named(key: &str) -> Option<Family> {
        let all = Family::ALL.iter();
        let mut all = all.filter(|(_, name, _)| name.eq_ignore_ascii_case(key));
        all.next().map(|(family, ..)| *family)
    }

    fn name(self) -> &'static str {
        Family::ALL
            .iter()
            .find(|(family, ..)| *family == self)
            .map_or("", |(_, name, _)| *name)
    }

    /// Its keys, as Hyprland's config names them.
    fn keys(self) -> Vec<String> {
        let these = |keys: &[&str]| keys.iter().map(|key| (*key).to_owned()).collect();
        match self {
            Family::Digits => (10..20).map(|code| format!("code:{code}")).collect(),
            Family::Arrows => these(&["left", "right", "up", "down"]),
            Family::Sides => these(&["left", "right"]),
            Family::Wheel => these(&["mouse_down", "mouse_up"]),
        }
    }
}

/// The modifiers that are held, and the key.
#[derive(Debug, Clone)]
pub struct Keys {
    /// Hyprland's bits.
    modifiers: u32,
    /// As written; [`Family::name`] for a family, `SUPER` for a tap of it.
    key: String,
}

/// As Hyprland compares them.
impl PartialEq for Keys {
    fn eq(&self, other: &Keys) -> bool {
        self.modifiers == other.modifiers && self.key.eq_ignore_ascii_case(&other.key)
    }
}

impl Eq for Keys {}

impl fmt::Display for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (name, ..) in self.held() {
            write!(f, "{name} + ")?;
        }
        f.write_str(&self.key)
    }
}

impl Keys {
    /// Those written like that, whether they can be a shortcut or not. None if it isn't how keys are written.
    pub fn parse(text: &str) -> Option<Keys> {
        let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
        let key = parts.pop()?;
        let mut modifiers = 0;
        for part in parts {
            let mut known = MODIFIERS.iter();
            modifiers |= known.find(|(name, ..)| name.eq_ignore_ascii_case(part))?.2;
        }
        Keys::of(modifiers, key)
    }

    /// `key` with Hyprland's bits of `modifiers`, others than the four left out.
    pub fn of(modifiers: u32, key: &str) -> Option<Keys> {
        // It goes into Hyprland's config, and into a file.
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == ':';
        if key.is_empty() || !key.chars().all(plain) {
            return None;
        }
        let mut letters = key.chars();
        let key = match (letters.next(), letters.next()) {
            (Some(digit @ '0'..='9'), None) => {
                let place = digit.to_digit(10).filter(|n| *n > 0).unwrap_or(10);
                format!("code:{}", 9 + place)
            }
            _ => key.to_owned(),
        };
        Some(Keys {
            modifiers: modifiers & (SUPER | CTRL | ALT | SHIFT),
            key,
        })
    }

    /// Those of a binding that Hyprland has; `released`: it is run as the key comes up.
    pub fn bound(modifiers: u32, key: &str, code: u32, released: bool) -> Option<Keys> {
        if code != 0 {
            return Keys::of(modifiers, &format!("code:{code}"));
        }
        let is_super = ["super_l", "super_r"].contains(&key.to_ascii_lowercase().as_str());
        if released && is_super && modifiers & !SUPER == 0 {
            return Some(Keys::tap());
        }
        Keys::of(modifiers, key)
    }

    /// Super, pressed and let go with nothing between.
    pub fn tap() -> Keys {
        Keys {
            modifiers: 0,
            key: "SUPER".into(),
        }
    }

    /// Each of the shortcuts in `text`, apart by commas; none of `none`.
    pub fn list(text: &str) -> Option<Vec<Keys>> {
        if text.trim() == "none" {
            return Some(Vec::new());
        }
        text.split(',').map(Keys::parse).collect()
    }

    /// [`list`](Self::list)'s text.
    pub fn written(list: &[Keys]) -> String {
        if list.is_empty() {
            return "none".into();
        }
        let texts: Vec<String> = list.iter().map(Keys::to_string).collect();
        texts.join(", ")
    }

    fn held(&self) -> impl Iterator<Item = &'static (&'static str, &'static str, u32)> {
        let held = self.modifiers;
        MODIFIERS.iter().filter(move |(.., bit)| held & bit != 0)
    }

    /// Hyprland's bits of what is held.
    pub fn modifiers(&self) -> u32 {
        self.modifiers
    }

    /// The key, as it is written.
    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn is_tap(&self) -> bool {
        self.key.eq_ignore_ascii_case("super")
    }

    pub fn family(&self) -> Option<Family> {
        Family::named(&self.key)
    }

    /// The mouse's button or its wheel.
    pub fn is_mouse(&self) -> bool {
        self.key.starts_with("mouse") || self.family() == Some(Family::Wheel)
    }

    /// The same keys held, for all of `family`: this is one of its keys. None if it isn't.
    pub fn for_family(&self, family: Family) -> Option<Keys> {
        let keys = family.keys();
        let its = keys.iter().any(|key| key.eq_ignore_ascii_case(&self.key));
        (its || self.family() == Some(family)).then(|| Keys {
            modifiers: self.modifiers,
            key: family.name().into(),
        })
    }

    /// Each one of a family, or this.
    fn each(&self) -> Vec<Keys> {
        let Some(family) = self.family() else {
            return vec![self.clone()];
        };
        let keys = family.keys().into_iter();
        let modifiers = self.modifiers;
        keys.map(|key| Keys { modifiers, key }).collect()
    }

    /// Whether pressing one is pressing the other, for any key of a family.
    pub fn meets(&self, other: &Keys) -> bool {
        let others = other.each();
        // The right one may be the key to talk with.
        let is_super = |keys: &Keys| {
            let key = keys.key.to_ascii_lowercase();
            keys.modifiers & !SUPER == 0 && ["super_l", "super_r"].contains(&key.as_str())
        };
        if (self.is_tap() && is_super(other)) || (other.is_tap() && is_super(self)) {
            return true;
        }
        self.each().iter().any(|one| others.contains(one))
    }

    /// How many keys are pressed together.
    pub fn count(&self) -> usize {
        self.held().count() + 1
    }

    /// What is on their caps: `Super`, `Shift`, `M`.
    pub fn caps(&self) -> Vec<String> {
        self.named(super_key::cap())
    }

    /// Each by its name, where Super is called `logo`.
    fn named(&self, logo: &str) -> Vec<String> {
        let held = self.held().map(|(_, name, bit)| match *bit {
            SUPER => logo.to_owned(),
            _ => (*name).to_owned(),
        });
        held.chain([self.key_words(logo)]).collect()
    }

    /// What people call them: `Super + Shift + M`.
    pub fn words(&self) -> String {
        self.caps().join(" + ")
    }

    /// The same as it is spoken, for screen readers.
    pub fn spoken(&self) -> String {
        self.named(super_key::word()).join(" + ")
    }

    fn button(&self) -> Option<u32> {
        self.key.strip_prefix("mouse:")?.parse().ok()
    }

    fn key_words(&self, logo: &str) -> String {
        if self.is_tap() {
            return format!("{logo}, tapped");
        }
        if self.key.eq_ignore_ascii_case("super_r") {
            return format!("Right {logo}");
        }
        if let Some(family) = self.family() {
            let mut all = Family::ALL.iter();
            return all
                .find(|(one, ..)| *one == family)
                .map_or_else(String::new, |(.., words)| (*words).into());
        }
        if let Some(button) = self.button() {
            return match button {
                LEFT_BUTTON => "Left button".into(),
                RIGHT_BUTTON => "Right button".into(),
                274 => "Middle button".into(),
                275 => "Side button (back)".into(),
                276 => "Side button (forward)".into(),
                more => format!("Button {}", more.saturating_sub(LEFT_BUTTON - 1)),
            };
        }
        if let Some(code) = self.key.strip_prefix("code:") {
            return match code.parse::<u32>() {
                Ok(digit @ 10..=19) => ((digit - 9) % 10).to_string(),
                // By its number, where it's the key to talk with.
                Ok(66) => "Caps Lock".into(),
                _ => format!("Key {code}"),
            };
        }
        let low = self.key.to_ascii_lowercase();
        let wheel = [
            ("mouse_up", "Wheel up"),
            ("mouse_down", "Wheel down"),
            ("mouse_left", "Wheel left"),
            ("mouse_right", "Wheel right"),
            ("page_up", "Page Up"),
            ("page_down", "Page Down"),
        ];
        let named = |names: &[(&str, &str)], name: &str| {
            let mut names = names.iter();
            let found = names.find(|(one, _)| *one == name);
            found.map(|(_, words)| (*words).to_owned())
        };
        if let Some(words) = named(&NAMES, &low).or_else(|| named(&wheel, &low)) {
            return words;
        }
        if let Some(media) = low.strip_prefix("xf86") {
            return named(&MEDIA, media).unwrap_or_else(|| self.key[4..].replace('_', " "));
        }
        let mut letters = self.key.chars();
        match (letters.next(), letters.as_str()) {
            (Some(first), rest) => first.to_uppercase().chain(rest.chars()).collect::<String>(),
            _ => String::new(),
        }
        .replace('_', " ")
    }

    /// Why they can't be a shortcut, as a sentence; none if they can.
    pub fn refused(&self) -> Option<String> {
        let (words, logo) = (self.words(), super_key::word());
        let low = self.key.to_ascii_lowercase();
        if self.is_tap() {
            return (self.modifiers != 0).then(|| format!("{words} is part of other shortcuts."));
        }
        // With one of these held a key writes nothing.
        let holds = self.modifiers & (SUPER | CTRL | ALT) != 0;
        if let Some(button) = self.button() {
            return match button {
                LEFT_BUTTON..=274 if !holds => Some(format!(
                    "{words} is needed for clicking. Hold {logo}, Ctrl or Alt with it."
                )),
                LEFT_BUTTON..=287 => None,
                _ => Some("That mouse button isn't known.".into()),
            };
        }
        if self.is_mouse() {
            return (!holds).then(|| {
                format!("The wheel is needed for scrolling. Hold {logo}, Ctrl or Alt with it.")
            });
        }
        if low.contains(':') && !low.starts_with("code:") {
            return Some("That key isn't known.".into());
        }
        if MODIFIERS
            .iter()
            .any(|(name, ..)| name.eq_ignore_ascii_case(&low))
            || ["_l", "_r"].iter().any(|side| low.ends_with(side))
            || ["iso_level", "iso_next", "iso_prev", "iso_lock"]
                .iter()
                .any(|iso| low.starts_with(iso))
            || ["caps_lock", "num_lock"].contains(&low.as_str())
        {
            return Some(format!(
                "{words} is held with other keys: press one of those with it. Only {logo} can be tapped alone."
            ));
        }
        if let Some(name) = low.strip_prefix("xf86") {
            let system = [
                "poweroff",
                "powerdown",
                "sleep",
                "suspend",
                "hibernate",
                "wakeup",
            ];
            let its = system.contains(&name) || name.starts_with("switch_vt");
            return its.then(|| format!("{words} is the computer's own."));
        }
        let function = low.strip_prefix('f').and_then(|n| n.parse::<u8>().ok());
        if function.is_some() && self.modifiers == CTRL | ALT {
            return Some(format!(
                "{words} is the computer's own: it goes to another console."
            ));
        }
        if holds || function.is_some() || SILENT.contains(&low.as_str()) {
            return None;
        }
        let why = match low.as_str() {
            "escape" => "closes and cancels things",
            "left" | "right" | "up" | "down" | "home" | "end" | "prior" | "next" | "page_up"
            | "page_down" | "arrows" | "sides" => "moves about in a text",
            "tab" | "iso_left_tab" | "return" | "kp_enter" | "backspace" | "delete" => {
                "is needed for writing"
            }
            _ => "writes something",
        };
        Some(format!("{words} {why}. Hold {logo}, Ctrl or Alt with it."))
    }

    /// What most apps do with them, which goes with them as a shortcut; none if nothing.
    pub fn missed(&self) -> Option<String> {
        let low = self.key.to_ascii_lowercase();
        let does = match (self.modifiers, low.as_str()) {
            (CTRL, "c") => "copies",
            (CTRL, "v") => "pastes",
            (CTRL, "x") => "cuts",
            (CTRL, "z") => "undoes",
            (CTRL, "y") => "does again what was undone",
            (CTRL, "a") => "selects all",
            (CTRL, "s") => "saves",
            (CTRL, "f") => "finds text",
            (CTRL, "p") => "prints",
            (CTRL, "n") => "opens a new window",
            (CTRL, "o") => "opens a file",
            (CTRL, "t") => "opens a tab",
            (CTRL, "w") => "closes a tab",
            (CTRL, "q") => "quits",
            (CTRL, "l") => "goes to the address",
            (CTRL, "r") => "loads the page again",
            (CTRL, "tab") => "goes to the next tab",
            (CTRL, "digits") | (ALT, "digits") => "goes to a tab",
            (CTRL, "arrows" | "sides" | "left" | "right") => "goes on by a word",
            (ALT, "sides" | "arrows" | "left" | "right") => "goes back and on",
            (ALT, "f4") => "closes the window",
            (ALT, "tab") => "goes to another window",
            (0, "f1") => "shows help",
            (0, "f5") => "loads the page again",
            (0, "f11") => "fills the screen",
            (m, "c") if m == CTRL | SHIFT => "copies in the terminal",
            (m, "v") if m == CTRL | SHIFT => "pastes in the terminal",
            _ => return None,
        };
        Some(format!(
            "{} {does} in many apps. It won't any more.",
            self.words()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(text: &str) -> Keys {
        Keys::parse(text).unwrap()
    }

    #[test]
    fn keys_are_called_what_people_call_them() {
        for (text, called) in [
            ("shift+super + m", "Super + Shift + M"),
            ("SUPER + CTRL + BackSpace", "Super + Ctrl + Backspace"),
            ("CTRL + SHIFT + code:12", "Ctrl + Shift + 3"),
            ("SUPER + 0", "Super + 0"),
            ("SUPER + code:94", "Super + Key 94"),
            ("SUPER + digits", "Super + 1 … 0"),
            ("SUPER + CTRL + sides", "Super + Ctrl + ← →"),
            ("SUPER", "Super, tapped"),
            ("SUPER + mouse:272", "Super + Left button"),
            ("mouse:275", "Side button (back)"),
            ("XF86AudioRaiseVolume", "Volume up"),
            ("XF86Search", "Search"),
            ("SUPER + odiaeresis", "Super + Ö"),
            ("SUPER + Page_Up", "Super + Page Up"),
            ("F13", "F13"),
        ] {
            assert_eq!(keys(text).words(), called);
        }
    }

    #[test]
    fn on_a_mac_super_is_called_command() {
        super_key::as_on_mac(true);
        for (text, called, spoken) in [
            ("SUPER + SHIFT + w", "⌘ + Shift + W", "Command + Shift + W"),
            ("SUPER", "⌘, tapped", "Command, tapped"),
            ("Super_R", "Right ⌘", "Right Command"),
            ("CTRL + w", "Ctrl + W", "Ctrl + W"),
        ] {
            assert_eq!(keys(text).words(), called);
            assert_eq!(keys(text).spoken(), spoken);
        }
        assert_eq!(keys("SUPER + SHIFT + w").caps(), ["⌘", "Shift", "W"]);
        // What is kept, and what Hyprland is told, is the same on every computer.
        assert_eq!(keys("SUPER + w").to_string(), "SUPER + w");
        assert_eq!(Keys::parse("⌘ + w"), None);
        let refused = keys("t").refused().unwrap();
        assert_eq!(
            refused,
            "T writes something. Hold Command, Ctrl or Alt with it."
        );
        super_key::as_on_mac(false);
        assert_eq!(keys("Super_R").words(), "Right Super");
        assert_eq!(keys("SUPER + w").spoken(), "Super + W");
    }

    #[test]
    fn the_digits_are_places_and_all_else_is_a_name() {
        assert_eq!(keys("SUPER + 1").to_string(), "SUPER + code:10");
        assert_eq!(keys("SUPER + 0").to_string(), "SUPER + code:19");
        assert_eq!(keys("SUPER + q"), keys("super+Q"));
        for text in [
            "SUPER + t\" })",
            "SUPER + a = b",
            "HYPER + t",
            "",
            "SUPER +",
        ] {
            assert_eq!(Keys::parse(text), None, "{text}");
        }
        let list = Keys::list("SUPER + a, SUPER").unwrap();
        assert_eq!(list, [keys("SUPER + A"), Keys::tap()]);
        assert_eq!(Keys::written(&list), "SUPER + a, SUPER");
        assert_eq!(Keys::written(&Keys::list(" none ").unwrap()), "none");
        assert_eq!(Keys::list("SUPER + a, "), None);
    }

    #[test]
    fn what_hyprland_has_is_read_as_it_is_written() {
        assert_eq!(Keys::bound(64, "Q", 0, false), Some(keys("SUPER + q")));
        assert_eq!(
            Keys::bound(5, "", 12, false),
            Some(keys("CTRL + SHIFT + 3"))
        );
        // Num Lock counts for nothing.
        assert_eq!(Keys::bound(64 | 16, "Q", 0, false), Some(keys("SUPER + q")));
        for side in ["SUPER_L", "Super_R"] {
            assert_eq!(Keys::bound(64, side, 0, true), Some(Keys::tap()));
            assert_eq!(Keys::bound(0, side, 0, true), Some(Keys::tap()));
        }
        assert_ne!(Keys::bound(64, "Super_L", 0, false), Some(Keys::tap()));
    }

    #[test]
    fn a_family_meets_each_of_its_keys() {
        let digits = keys("SUPER + digits");
        assert!(digits.meets(&keys("SUPER + 7")) && keys("SUPER + code:19").meets(&digits));
        assert!(!digits.meets(&keys("SUPER + SHIFT + 7")));
        assert!(keys("SUPER + arrows").meets(&keys("SUPER + sides")));
        assert!(!keys("SUPER + a").meets(&Keys::tap()));
        let one = keys("CTRL + ALT + 4").for_family(Family::Digits);
        assert_eq!(one, Some(keys("CTRL + ALT + digits")));
        assert_eq!(keys("CTRL + ALT + 4").for_family(Family::Arrows), None);
    }

    #[test]
    fn what_writes_or_clicks_is_refused_with_the_reason() {
        for (text, why) in [
            ("t", "T writes something"),
            ("SHIFT + t", "writes something"),
            ("3", "writes something"),
            ("odiaeresis", "writes something"),
            ("Return", "needed for writing"),
            ("SHIFT + Left", "moves about"),
            ("Escape", "cancels"),
            ("arrows", "moves about"),
            ("digits", "writes something"),
            ("wheel", "scrolling"),
            ("mouse:272", "clicking"),
            ("SHIFT + mouse:273", "clicking"),
            ("mouse:9999", "isn't known"),
            ("Shift_L", "Only Super can be tapped"),
            ("ALT", "Only Super can be tapped"),
            ("SUPER + Control_R", "Only Super can be tapped"),
            ("ISO_Level3_Shift", "held with other keys"),
            ("XF86PowerOff", "computer's own"),
            ("CTRL + ALT + F2", "another console"),
        ] {
            let refused = keys(text).refused().unwrap_or_default();
            assert!(refused.contains(why), "{text}: {refused:?}");
        }
        for text in [
            "SUPER",
            "SUPER + t",
            "ALT + 3",
            "F13",
            "Print",
            "mouse:275",
            "SUPER + mouse:272",
            "SUPER + wheel",
            "XF86Search",
            "CTRL + c",
            "SUPER + CTRL + F2",
        ] {
            assert_eq!(keys(text).refused(), None, "{text}");
        }
    }

    #[test]
    fn what_apps_do_with_them_is_said() {
        assert!(
            keys("CTRL + C")
                .missed()
                .unwrap()
                .starts_with("Ctrl + C copies")
        );
        assert!(keys("CTRL + digits").missed().is_some());
        assert_eq!(keys("SUPER + c").missed(), None);
        assert_eq!(keys("CTRL + SHIFT + 3").missed(), None);
    }
}
