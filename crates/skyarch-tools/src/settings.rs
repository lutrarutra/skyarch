//! The settings the agent can change, as data: what each is called, by its key and the words
//! people use for it, and which values it takes. The grammar reads it for phrases ("dark mode",
//! "turn off wifi"), the daemon for checking a `set` action's value and carrying it out
//! (`skyarchd`'s `settings` module), the policy for its rules, and the model for what it may set.

/// One setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setting {
    /// Its key, as `set` names it: `theme`, `wifi`.
    pub key: &'static str,
    /// What it is, in a few words, for the model and the person: "the theme", "Wi-Fi".
    pub title: &'static str,
    /// Words people use for it, lowercase: matched whole in a request.
    pub names: &'static [&'static str],
    /// The values it takes.
    pub values: Values,
    /// Other words for its values, lowercase: `("battery saver", "power-saver")`.
    pub aliases: &'static [(&'static str, &'static str)],
    /// Phrases that set it on their own, lowercase: `("dark mode", "dark")`.
    pub phrases: &'static [(&'static str, &'static str)],
    /// Whether a change can leave the person unable to see or use the screen (a display
    /// setting): then it is put back unless they keep it.
    pub risky: bool,
    /// Words a request about it has, lowercase, for a setting many computers lack: the model is
    /// told that this one lacks it only when the request has one. Empty: it is always told.
    pub hints: &'static [&'static str],
}

/// The values a setting takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Values {
    /// One of these.
    Choice(&'static [&'static str]),
    /// `on` or `off`.
    Switch,
    /// A whole number from 0 to 100.
    Percent,
}

/// Every setting.
pub const SETTINGS: &[Setting] = &[
    Setting {
        key: "theme",
        title: "the theme",
        names: &[
            "theme",
            "appearance",
            "dark mode",
            "light mode",
            "colour scheme",
            "color scheme",
        ],
        values: Values::Choice(&["dark", "light"]),
        aliases: &[("night", "dark"), ("day", "light")],
        phrases: &[
            ("dark mode", "dark"),
            ("dark theme", "dark"),
            ("light mode", "light"),
            ("light theme", "light"),
        ],
        risky: false,
        hints: &[],
    },
    Setting {
        key: "wifi",
        title: "Wi-Fi",
        names: &["wifi", "wi fi", "wireless"],
        values: Values::Switch,
        aliases: &[],
        phrases: &[],
        risky: false,
        hints: &[],
    },
    Setting {
        key: "bluetooth",
        title: "Bluetooth",
        names: &["bluetooth"],
        values: Values::Switch,
        aliases: &[],
        phrases: &[],
        risky: false,
        hints: &[],
    },
    Setting {
        key: "power-profile",
        title: "the power profile",
        names: &[
            "power profile",
            "power mode",
            "power saver",
            "performance mode",
        ],
        values: Values::Choice(&["power-saver", "balanced", "performance"]),
        aliases: &[
            ("power saver", "power-saver"),
            ("power saving", "power-saver"),
            ("battery saver", "power-saver"),
            ("saver", "power-saver"),
            ("normal", "balanced"),
        ],
        phrases: &[
            ("power saver mode", "power-saver"),
            ("battery saver", "power-saver"),
            ("performance mode", "performance"),
        ],
        risky: false,
        hints: &[],
    },
    Setting {
        key: "brightness",
        title: "the screen brightness",
        names: &["brightness", "screen brightness", "backlight"],
        values: Values::Percent,
        aliases: &[],
        phrases: &[],
        risky: false,
        hints: &[],
    },
    Setting {
        key: "keyboard-light",
        title: "the keyboard's light",
        names: &[
            "keyboard light",
            "keyboard backlight",
            "keyboard lights",
            "keyboard brightness",
        ],
        values: Values::Percent,
        aliases: &[("on", "100"), ("off", "0")],
        phrases: &[],
        risky: false,
        hints: &["keyboard", "keys", "backlit"],
    },
    Setting {
        key: "charge-limit",
        title: "the battery's charge limit, which spares the battery",
        names: &[
            "charge limit",
            "charging limit",
            "battery limit",
            "battery charge limit",
        ],
        values: Values::Switch,
        aliases: &[],
        phrases: &[],
        risky: false,
        hints: &["battery", "charge", "charging"],
    },
    Setting {
        key: "app-usage",
        title: "recording app usage (on this computer only)",
        names: &["app usage", "usage tracking", "app tracking"],
        values: Values::Switch,
        aliases: &[],
        phrases: &[],
        risky: false,
        hints: &[],
    },
    Setting {
        key: "volume",
        title: "the sound volume, in percent",
        names: &["volume", "sound volume", "audio volume"],
        values: Values::Percent,
        aliases: &[
            ("full", "100"),
            ("max", "100"),
            ("maximum", "100"),
            ("half", "50"),
        ],
        phrases: &[],
        risky: false,
        hints: &[],
    },
    Setting {
        key: "mute",
        title: "muting the sound",
        names: &["mute", "muting"],
        values: Values::Switch,
        aliases: &[],
        phrases: &[
            ("mute", "on"),
            ("mute sound", "on"),
            ("mute audio", "on"),
            ("unmute", "off"),
            ("unmute sound", "off"),
            ("unmute audio", "off"),
        ],
        risky: false,
        hints: &[],
    },
    Setting {
        key: "keyboard-layout",
        title: "the keyboard layout",
        names: &["keyboard layout", "keyboard language", "layout"],
        values: Values::Choice(&[
            "us", "gb", "de", "at", "ch", "fr", "be", "es", "it", "pt", "nl", "se", "no", "dk",
            "fi", "pl", "cz", "hu", "ru", "ua", "tr", "jp",
        ]),
        aliases: &[
            ("english", "us"),
            ("american", "us"),
            ("us english", "us"),
            ("british", "gb"),
            ("uk", "gb"),
            ("german", "de"),
            ("austrian", "at"),
            ("swiss", "ch"),
            ("french", "fr"),
            ("belgian", "be"),
            ("spanish", "es"),
            ("italian", "it"),
            ("portuguese", "pt"),
            ("dutch", "nl"),
            ("swedish", "se"),
            ("norwegian", "no"),
            ("danish", "dk"),
            ("finnish", "fi"),
            ("polish", "pl"),
            ("czech", "cz"),
            ("hungarian", "hu"),
            ("russian", "ru"),
            ("ukrainian", "ua"),
            ("turkish", "tr"),
            ("japanese", "jp"),
        ],
        phrases: &[],
        // A layout the person can't type in can lock them out of a password field.
        risky: true,
        hints: &[],
    },
    Setting {
        key: "display-scale",
        title: "the focused display's scale",
        names: &["display scale", "screen scale", "scale", "scaling"],
        values: Values::Choice(&["1", "1.25", "1.5", "1.75", "2"]),
        aliases: &[
            ("100%", "1"),
            ("125%", "1.25"),
            ("150%", "1.5"),
            ("175%", "1.75"),
            ("200%", "2"),
            ("1.0", "1"),
            ("2.0", "2"),
        ],
        phrases: &[],
        risky: true,
        hints: &[],
    },
    Setting {
        key: "display-mirror",
        title: "mirroring the focused display on the others",
        names: &[
            "mirroring",
            "mirror displays",
            "mirror all displays",
            "display mirroring",
        ],
        values: Values::Switch,
        aliases: &[],
        phrases: &[
            ("mirror displays", "on"),
            ("mirror all displays", "on"),
            ("mirror screens", "on"),
            ("mirror all screens", "on"),
            ("mirror screen", "on"),
            ("stop mirroring", "off"),
            ("extend displays", "off"),
        ],
        risky: true,
        hints: &[],
    },
];

/// The setting with this key.
pub fn setting(key: &str) -> Option<&'static Setting> {
    SETTINGS.iter().find(|s| s.key == key)
}

impl Setting {
    /// The value `said` means for this setting, as `set` takes it: `"On"` is `on`, `"50%"` is
    /// `50`, `"battery saver"` is `power-saver`.
    pub fn value(&self, said: &str) -> Result<String, String> {
        let said = said.trim().trim_end_matches('.').to_lowercase();
        let said = self
            .aliases
            .iter()
            .find(|(alias, _)| *alias == said)
            .map_or(said.as_str(), |(_, value)| value);
        match self.values {
            Values::Choice(values) => values
                .iter()
                .find(|v| **v == said || v.replace('-', " ") == said)
                .map(|v| (*v).to_owned())
                .ok_or_else(|| format!("{} takes {}, not {said:?}", self.key, values.join(", "))),
            Values::Switch => match said {
                "on" | "true" | "yes" | "enabled" | "enable" | "1" => Ok("on".into()),
                "off" | "false" | "no" | "disabled" | "disable" | "0" => Ok("off".into()),
                _ => Err(format!("{} is on or off, not {said:?}", self.key)),
            },
            Values::Percent => said
                .trim_end_matches('%')
                .trim_end_matches(" percent")
                .trim()
                .parse::<u8>()
                .ok()
                .filter(|p| *p <= 100)
                .map(|p| p.to_string())
                .ok_or_else(|| format!("{} is a percentage, 0 to 100, not {said:?}", self.key)),
        }
    }

    /// The values it takes, in words: `dark or light`, `on or off`, `0 to 100`.
    pub fn takes(&self) -> String {
        match self.values {
            Values::Choice(values) => values.join(" or "),
            Values::Switch => "on or off".into(),
            Values::Percent => "0 to 100".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_read_as_people_say_them() {
        let theme = setting("theme").unwrap();
        assert_eq!(theme.value("Dark").unwrap(), "dark");
        assert_eq!(theme.value("night").unwrap(), "dark");
        assert!(theme.value("blue").is_err());
        let wifi = setting("wifi").unwrap();
        assert_eq!(wifi.value("enabled").unwrap(), "on");
        assert_eq!(wifi.value("OFF").unwrap(), "off");
        let brightness = setting("brightness").unwrap();
        assert_eq!(brightness.value("50%").unwrap(), "50");
        assert_eq!(brightness.value("70 percent").unwrap(), "70");
        assert!(brightness.value("150").is_err());
        let light = setting("keyboard-light").unwrap();
        assert_eq!(light.value("Off").unwrap(), "0");
        assert_eq!(light.value("40%").unwrap(), "40");
        let power = setting("power-profile").unwrap();
        assert_eq!(power.value("battery saver").unwrap(), "power-saver");
        assert_eq!(power.value("power saver").unwrap(), "power-saver");
        assert_eq!(power.value("Performance").unwrap(), "performance");
    }

    #[test]
    fn keys_are_unique_and_phrases_give_valid_values() {
        for (i, s) in SETTINGS.iter().enumerate() {
            assert!(SETTINGS[..i].iter().all(|o| o.key != s.key), "{}", s.key);
            for (phrase, value) in s.phrases {
                assert_eq!(&s.value(value).unwrap(), value, "{phrase}");
            }
            // A request that names a setting has one of its hints.
            for name in s.names {
                let hinted = name.split(' ').any(|word| s.hints.contains(&word));
                assert!(s.hints.is_empty() || hinted, "{name}");
            }
            for (_, value) in s.aliases {
                assert!(s.value(value).is_ok(), "{value}");
            }
        }
    }
}
