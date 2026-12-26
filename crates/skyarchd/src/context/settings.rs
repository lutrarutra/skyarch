//! The settings the agent can change ([`skyarch_tools::settings`]), with their values now: injected
//! when a request names one ("make the screen brighter" names the brightness), so the model can
//! reply `set` without looking first, and the latest change when a request asks to put it back.
//! What this computer lacks (no Bluetooth adapter, no backlight) is told with every request, in
//! one line: a request for it is then plainly impossible, whatever its words.

use skyarch_tools::settings::{SETTINGS, Setting};

use super::{Line, Provider, World, has_phrase, words};
use crate::settings::Settings;

/// The most settings a request brings.
const MAX_INJECTED: usize = 3;

/// Words that ask to put something back.
const BACK: [&str; 4] = ["back", "revert", "undo", "before"];

#[derive(Debug)]
pub struct SettingsProvider;

impl Provider for SettingsProvider {
    fn name(&self) -> &'static str {
        "settings"
    }

    fn about(&self) -> &'static str {
        "the settings that can be changed with set, and their values"
    }

    fn inject(&self, world: &World<'_>, words: &[String]) -> Vec<Line> {
        let Some(settings) = world.settings else {
            return Vec::new();
        };
        let mut lines: Vec<Line> = SETTINGS
            .iter()
            .filter(|s| named(s, words))
            .take(MAX_INJECTED)
            .map(|s| line(settings, s))
            .collect();
        if let Some(missing) = unavailable(settings, words) {
            lines.push(Line::new(self.name(), missing));
        }
        if asks_back(words)
            && let Some((key, was)) = settings.last_change()
        {
            lines.push(Line::new(
                self.name(),
                format!("The setting changed last: {key}, which was {was} (revert puts it back)"),
            ));
        }
        lines
    }

    fn lookup(&self, world: &World<'_>, query: &str) -> Vec<Line> {
        let Some(settings) = world.settings else {
            return vec![Line::new(self.name(), "the settings can't be read")];
        };
        let query = words(query);
        SETTINGS
            .iter()
            .filter(|s| query.is_empty() || named(s, &query) || query.iter().any(|q| s.key == q))
            .map(|s| line(settings, s))
            .collect()
    }
}

/// "Not on this computer: Bluetooth (Bluetooth adapters aren't available …), …", or nothing when
/// every setting can be set.
fn unavailable(settings: &Settings, words: &[String]) -> Option<String> {
    let missing: Vec<String> = SETTINGS
        .iter()
        .filter(|s| worth_telling(s, words))
        .filter_map(|s| {
            let why = settings.get(s.key).err()?;
            Some(format!("{} ({why})", s.title))
        })
        .collect();
    (!missing.is_empty()).then(|| format!("Not on this computer: {}", missing.join("; ")))
}

/// Whether a request with these words is told that the computer lacks the setting. Most computers
/// lack some, and each remark costs every request its tokens and the time to look.
fn worth_telling(setting: &Setting, words: &[String]) -> bool {
    setting.hints.is_empty() || words.iter().any(|w| setting.hints.contains(&w.as_str()))
}

/// Whether the words name any setting.
pub fn names_a_setting(words: &[String]) -> bool {
    SETTINGS.iter().any(|s| named(s, words))
}

/// Whether the words ask to put something back.
pub fn asks_back(words: &[String]) -> bool {
    words.iter().any(|w| BACK.contains(&w.as_str()))
}

/// Whether the words name the setting: its key or one of its names, as whole words.
fn named(setting: &Setting, words: &[String]) -> bool {
    setting
        .names
        .iter()
        .chain([&setting.key])
        .any(|name| has_phrase(words, &name.replace('-', " ")))
}

/// "Setting brightness (the screen brightness): 60 now; takes 0 to 100".
fn line(settings: &Settings, setting: &Setting) -> Line {
    let now = match settings.get(setting.key) {
        Ok(value) => format!("{value} now"),
        Err(why) => format!("can't be set here: {why}"),
    };
    Line::new(
        "settings",
        format!(
            "Setting {} ({}): {now}; takes {}",
            setting.key,
            setting.title,
            setting.takes()
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_names_a_setting_by_its_words() {
        let setting = |key| skyarch_tools::settings::setting(key).unwrap();
        assert!(named(
            setting("theme"),
            &words("switch to dark mode please")
        ));
        assert!(named(setting("wifi"), &words("is the wi-fi on?")));
        assert!(named(
            setting("brightness"),
            &words("the screen brightness is too low")
        ));
        assert!(named(
            setting("power-profile"),
            &words("which power profile is used")
        ));
        assert!(!named(setting("theme"), &words("open firefox")));
    }

    #[test]
    fn what_many_computers_lack_is_told_when_the_request_is_about_it() {
        let told = |key, request| {
            let setting = skyarch_tools::settings::setting(key).unwrap();
            worth_telling(setting, &words(request))
        };
        assert!(!told("keyboard-light", "open firefox"));
        assert!(told("keyboard-light", "Light up my keyboard!"));
        assert!(!told("charge-limit", "make the screen brighter"));
        assert!(told("charge-limit", "stop charging at 80%"));
        // The others always.
        assert!(told("bluetooth", "open firefox"));
        assert!(told("brightness", "open firefox"));
    }
}
