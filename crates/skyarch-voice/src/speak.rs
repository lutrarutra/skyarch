//! Text to speech, whatever engine does it (`phonon`, behind the feature of that name). An engine is a
//! model on this computer; what it is given goes nowhere else, and is written nowhere.

use std::fmt;
use std::path::PathBuf;

/// Why something can't be said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpeakError {
    /// A file of the voice's isn't there.
    NoVoice(PathBuf),
    /// The engine failed.
    Failed(String),
}

impl fmt::Display for SpeakError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SpeakError::NoVoice(path) => write!(f, "the voice isn't there ({})", path.display()),
            SpeakError::Failed(why) => write!(f, "speaking failed: {why}"),
        }
    }
}

impl std::error::Error for SpeakError {}

/// An engine that is loaded, with one voice.
pub trait Speaks: Send {
    /// Samples a second of what it puts out: one channel, from -1 to 1.
    fn rate(&self) -> u32;

    /// Says `text`, plain words in a language the voice knows: `sound` is given it as it is made, and
    /// returns false to have no more of it. The first of it comes long before the last is made.
    fn say(&mut self, text: &str, sound: &mut dyn FnMut(&[f32]) -> bool) -> Result<(), SpeakError>;
}
