//! The settings the agent can change ([`skyarch_tools::settings`]), with their values now: injected
//! when a request names one ("make the screen brighter" names the brightness), so the model can
//! reply `set` without looking first, and the latest change when a request asks to put it back.
//! A setting that takes one of what there is (a model, a set of icons) brings those that the request is about; how it
//! behaves comes with a lookup, which finds every other setting by words. So the prompt of a request that names none is
//! the same however many there are.
//! What this computer lacks (no Bluetooth adapter, no backlight) is told with every request, in
//! one line: a request for it is then plainly impossible, whatever its words.

use skyarch_tools::settings::{SETTINGS, Setting, Values, setting};

use super::{Line, Provider, World, has_phrase};
use crate::settings::{Settings, found, left_to_them, pick, theirs_found};

/// The most settings a request brings.
const MAX_INJECTED: usize = 3;
/// The most choices of a setting that a request brings, and a lookup.
const CHOICES_INJECTED: usize = 6;
const CHOICES_LOOKED_UP: usize = 12;

/// Words that ask to put something back.
const BACK: [&str; 4] = ["back", "revert", "undo", "before"];

#[derive(Debug)]
pub struct SettingsProvider;

impl Provider for SettingsProvider {
    fn name(&self) -> &'static str {
        "settings"
    }

    fn about(&self) -> &'static str {
        "by words, what set can change or do: settings, shortcuts, agents and models, skills, updates"
    }

    fn inject(&self, world: &World<'_>, words: &[String]) -> Vec<Line> {
        let Some(settings) = world.settings else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        for setting in settings_injected(settings, words) {
            lines.push(line(settings, setting));
            lines.extend(choices(settings, setting, words, CHOICES_INJECTED));
        }
        let theirs = theirs_found(words);
        lines.extend(
            theirs
                .first()
                .map(|t| Line::block(self.name(), format!("{}: {}", t.key, left_to_them(t)))),
        );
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
        let query = pick::words(query);
        if query.is_empty() {
            let keys: Vec<&str> = SETTINGS.iter().map(|s| s.key).collect();
            return keys
                .chunks(12)
                .map(|keys| Line::new(self.name(), format!("Settings: {}", keys.join(", "))))
                .collect();
        }
        let theirs = theirs_found(&query);
        let mut lines: Vec<Line> = (theirs.iter())
            .map(|t| Line::block(self.name(), format!("{}: {}", t.key, left_to_them(t))))
            .collect();
        let found = found(&query);
        let few = found.len() <= MAX_INJECTED;
        for setting in found {
            lines.push(line(settings, setting));
            if few {
                if !setting.about.is_empty() {
                    lines.push(Line::block(self.name(), format!("  {}", setting.about)));
                }
                lines.extend(choices(settings, setting, &query, CHOICES_LOOKED_UP));
            }
        }
        lines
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
    setting.always && setting.hints.is_empty()
        || words.iter().any(|w| setting.hints.contains(&w.as_str()))
}

/// The settings that the words name, those by the longest name first: "microphone volume" is more than "volume".
pub fn settings_named(settings: &Settings, words: &[String]) -> Vec<&'static str> {
    all_named(settings, words)
        .into_iter()
        .map(|s| s.key)
        .collect()
}

fn all_named(settings: &Settings, words: &[String]) -> Vec<&'static Setting> {
    let longest = |s: &Setting| {
        let names = s.names.iter().filter(|name| has_phrase(words, name));
        names.map(|name| name.len()).max().unwrap_or_default()
    };
    let mut all: Vec<&Setting> = SETTINGS.iter().filter(|s| named(s, words)).collect();
    if settings.names_an_agent(words) {
        all.extend(setting("model").filter(|s| !all.contains(s)));
    }
    all.sort_by_key(|s| std::cmp::Reverse(longest(s)));
    all
}

fn settings_injected(settings: &Settings, words: &[String]) -> Vec<&'static Setting> {
    let mut all = all_named(settings, words);
    all.truncate(MAX_INJECTED);
    all
}

/// The settings in the lines of a lookup.
pub fn settings_told(lines: &[Line]) -> Vec<&'static str> {
    let of = |line: &Line| {
        let key = line.text.strip_prefix(LINE)?.split(' ').next()?;
        Some(setting(key)?.key)
    };
    lines.iter().filter_map(of).collect()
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

/// How a setting's line begins.
const LINE: &str = "Setting ";

/// What there is to choose, those that `words` are about first.
fn choices(settings: &Settings, setting: &Setting, words: &[String], most: usize) -> Option<Line> {
    matches!(setting.values, Values::Words(_)).then_some(())?;
    let choices = settings.chosen_from(setting, words, most)?;
    Some(Line::block("settings", format!("  There are: {choices}")))
}

/// "Setting brightness (the screen brightness): 60 now; takes 0 to 100".
fn line(settings: &Settings, setting: &Setting) -> Line {
    let now = match settings.get(setting.key) {
        Ok(value) => format!("{value} now"),
        Err(why) => format!("can't be set here: {why}"),
    };
    Line::block(
        "settings",
        format!(
            "{LINE}{} ({}): {now}; takes {}",
            setting.key,
            setting.title,
            setting.takes()
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::super::words;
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
    fn a_request_that_names_no_new_setting_is_told_of_none() {
        for setting in SETTINGS.iter().filter(|s| !s.always) {
            for request in [
                "open firefox",
                "write a mail to anna",
                "what is on this page?",
            ] {
                assert!(!worth_telling(setting, &words(request)), "{}", setting.key);
                assert!(!named(setting, &words(request)), "{}", setting.key);
            }
        }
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
