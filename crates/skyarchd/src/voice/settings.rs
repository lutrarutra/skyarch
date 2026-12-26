//! How the person wants to talk with the agent: `~/.config/skyarch/voice.json`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use skyarch_models::Paths;

/// The slowest and the quickest speech.
pub const SPEEDS: std::ops::RangeInclusive<f64> = 0.5..=2.0;

/// When something is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum When {
    Always,
    /// For requests that were spoken.
    Spoken,
    Never,
}

impl When {
    fn parse(value: &str) -> Result<When, String> {
        match value {
            "always" => Ok(When::Always),
            "spoken" => Ok(When::Spoken),
            "never" => Ok(When::Never),
            _ => Err("it is always, spoken or never".into()),
        }
    }
}

/// The settings. What isn't chosen (`None`) is left to skyarch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Whether the agent can be talked to at all: off, the microphone is never opened.
    pub on: bool,
    /// The microphone, as the sound server names it. None, or one that isn't there: its default.
    pub microphone: Option<String>,
    /// The output to speak through, likewise.
    pub output: Option<String>,
    /// The language spoken, as whisper names it. None: the system's.
    pub language: Option<String>,
    /// The speech model. None, or one that isn't here: the first that is.
    pub model: Option<String>,
    /// While which requests the microphone is open for "stop", without the key.
    pub stop: When,
    /// Whether it is listened for while skyarch speaks, too, and any word ends the answer. The microphone hears
    /// skyarch then, and may take that for somebody.
    pub interrupt: bool,
    /// Which answers are spoken.
    pub speak: When,
    /// The voice. None: the first that is here.
    pub voice: Option<String>,
    /// How fast it speaks: 1 as the voice does by itself.
    pub speed: f64,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            on: true,
            microphone: None,
            output: None,
            language: None,
            model: None,
            stop: When::Spoken,
            // It takes its own voice for somebody's in one of forty answers, and more on a busy computer.
            interrupt: false,
            // A computer that speaks is for the person to choose.
            speak: When::Never,
            voice: None,
            speed: 1.0,
        }
    }
}

impl Settings {
    /// The settings' file, beside the models' catalog.
    pub fn file(paths: &Paths) -> PathBuf {
        paths.catalog.with_file_name("voice.json")
    }

    /// The settings in `file`; the defaults if there is none, or none that can be read.
    pub fn load(file: &Path) -> Settings {
        let read = match fs::read(file) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Settings::default(),
            Err(e) => Err(e.to_string()),
        };
        let mut settings = read.unwrap_or_else(|why| {
            eprintln!("skyarchd: {}: {why}", file.display());
            // Someone who turned it off must not find it on because of a slip in the file.
            Settings {
                on: false,
                ..Settings::default()
            }
        });
        if !SPEEDS.contains(&settings.speed) {
            settings.speed = 1.0;
        }
        settings
    }

    pub fn save(&self, file: &Path) -> io::Result<()> {
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        let new = file.with_extension("json.new");
        fs::write(&new, serde_json::to_vec_pretty(self)?)?;
        fs::rename(&new, file)
    }

    /// Changes `setting` to `value`, as words say it. An empty value takes a choice back.
    pub fn set(&mut self, setting: &str, value: &str) -> Result<(), String> {
        let value = value.trim();
        if value.len() > 512 {
            return Err("that is too long".into());
        }
        let chosen = Some(value.to_owned()).filter(|v| !v.is_empty());
        match setting {
            "on" => self.on = switch(value)?,
            "microphone" => self.microphone = chosen,
            "output" => self.output = chosen,
            "language" => {
                if chosen.is_some() && !skyarch_models::speech::knows_language(value) {
                    return Err(format!("no speech model knows the language {value:?}"));
                }
                self.language = chosen;
            }
            "model" => {
                if chosen.is_some() && skyarch_models::speech::model(value).is_none() {
                    return Err(format!("no speech model is named {value:?}"));
                }
                self.model = chosen;
            }
            "stop" => self.stop = When::parse(value)?,
            "interrupt" => self.interrupt = switch(value)?,
            "speak" => self.speak = When::parse(value)?,
            "voice" => {
                if chosen.is_some() && skyarch_models::speech::voice(value).is_none() {
                    return Err(format!("no voice is named {value:?}"));
                }
                self.voice = chosen;
            }
            "speed" => {
                self.speed = value
                    .parse()
                    .ok()
                    .filter(|speed| SPEEDS.contains(speed))
                    .ok_or("it is a number from 0.5 to 2")?;
            }
            _ => return Err(format!("there is no setting {setting:?}")),
        }
        Ok(())
    }
}

fn switch(value: &str) -> Result<bool, String> {
    match value {
        "true" | "on" => Ok(true),
        "false" | "off" => Ok(false),
        _ => Err("it is true or false".into()),
    }
}

/// The system's language as whisper names it, from the locale's name (`en_GB.UTF-8`): English if it
/// has none, or one whisper doesn't know.
pub fn system_language() -> String {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
        .unwrap_or_default();
    language_of(&locale).to_owned()
}

fn language_of(locale: &str) -> &str {
    let code = locale.split(['_', '.', '@']).next().unwrap_or_default();
    // Norwegian Bokmål is whisper's "no".
    let code = if code == "nb" { "no" } else { code };
    if skyarch_models::speech::knows_language(code) {
        code
    } else {
        "en"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_checked_and_kept() {
        let folder = std::env::temp_dir().join(format!("skyarch-voice-{}", std::process::id()));
        let file = folder.join("config/voice.json");
        let mut settings = Settings::load(&file);
        assert_eq!(settings, Settings::default());
        assert_eq!(settings.speak, When::Never);
        assert!(!settings.interrupt);
        settings.set("interrupt", "true").unwrap();
        settings.set("speak", "spoken").unwrap();
        settings.set("voice", "phonon-hugh").unwrap();
        settings.set("language", "de").unwrap();
        settings.set("speed", "1.25").unwrap();
        settings.set("microphone", "alsa_input.usb").unwrap();
        for (setting, value) in [
            ("speak", "sometimes"),
            ("speed", "9"),
            ("speed", "NaN"),
            ("language", "tlh"),
            ("model", "huge"),
            ("voice", "base"),
            ("on", ""),
            ("interrupt", "maybe"),
            ("wake", "true"),
        ] {
            assert!(settings.set(setting, value).is_err(), "{setting} {value}");
        }
        settings.save(&file).unwrap();
        assert_eq!(Settings::load(&file), settings);
        settings.set("microphone", "").unwrap();
        assert_eq!(settings.microphone, None);
        // Broken by hand: off, rather than a microphone that opens against the person's will.
        fs::write(&file, "{ \"on\": false, ").unwrap();
        assert!(!Settings::load(&file).on);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_language_comes_from_the_locale() {
        assert_eq!(language_of("de_DE.UTF-8"), "de");
        assert_eq!(language_of("nb_NO.UTF-8"), "no");
        assert_eq!(language_of("C.UTF-8"), "en");
        assert_eq!(language_of(""), "en");
        assert_eq!(language_of("eo"), "en");
    }
}
