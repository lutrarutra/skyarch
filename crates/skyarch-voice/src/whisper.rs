//! Speech to text and voice detection with whisper.cpp, linked in through `whisper-rs`. Its models
//! are files on this computer, and nothing it is given leaves the process: its log, which names
//! what it hears at some levels, goes nowhere.

use std::ffi::c_void;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Once;

use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
    WhisperVadContext, WhisperVadContextParams,
};

use crate::audio::RATE;
use crate::listen::{FRAME, Pass, Voice};

/// whisper.cpp takes nothing shorter than a second: silence is added.
const SHORTEST: usize = RATE as usize * 5 / 4;
/// The encoder's length for half a minute, whisper's window.
const WINDOW: usize = RATE as usize * 30;
const FULL_CONTEXT: usize = 1500;
/// How much of the past the voice detection reads again, so that it knows what it hears: 1 s.
const PAST: usize = FRAME * 32;

/// Why speech can't be recognised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpeechError {
    /// The model's file isn't there.
    NoModel(PathBuf),
    /// This computer's processor lacks what whisper.cpp was built for.
    Processor,
    /// whisper.cpp failed.
    Failed(String),
}

impl fmt::Display for SpeechError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SpeechError::NoModel(path) => {
                write!(f, "there is no speech model ({})", path.display())
            }
            SpeechError::Processor => {
                let lacks = if cfg!(target_arch = "aarch64") {
                    "dotprod or fp16"
                } else {
                    "AVX2"
                };
                write!(
                    f,
                    "this computer's processor is too old for speech recognition (no {lacks})"
                )
            }
            SpeechError::Failed(why) => write!(f, "speech recognition failed: {why}"),
        }
    }
}

impl std::error::Error for SpeechError {}

impl From<whisper_rs::WhisperError> for SpeechError {
    fn from(e: whisper_rs::WhisperError) -> SpeechError {
        SpeechError::Failed(e.to_string())
    }
}

/// Checks what using the library at all needs: a processor it was built for (it would end the whole
/// process on another; `.cargo/config.toml` says for which), and its log silenced.
fn ready(model: &Path) -> Result<(), SpeechError> {
    #[cfg(target_arch = "x86_64")]
    if !(is_x86_feature_detected!("avx2")
        && is_x86_feature_detected!("fma")
        && is_x86_feature_detected!("f16c")
        && is_x86_feature_detected!("bmi2"))
    {
        return Err(SpeechError::Processor);
    }
    // NEON is on every one. Without these two whisper.cpp would do too, but not as fast as one speaks.
    #[cfg(target_arch = "aarch64")]
    if !(std::arch::is_aarch64_feature_detected!("dotprod")
        && std::arch::is_aarch64_feature_detected!("fp16"))
    {
        return Err(SpeechError::Processor);
    }
    static SILENT: Once = Once::new();
    // With none of whisper-rs's log features on, what is logged is dropped.
    SILENT.call_once(whisper_rs::install_logging_hooks);
    if model.is_file() {
        Ok(())
    } else {
        Err(SpeechError::NoModel(model.to_owned()))
    }
}

/// A loaded speech model.
pub struct Whisper {
    state: WhisperState,
    multilingual: bool,
    threads: i32,
}

impl fmt::Debug for Whisper {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Whisper")
            .field("multilingual", &self.multilingual)
            .finish_non_exhaustive()
    }
}

impl Whisper {
    /// Loads the model in the file `model`.
    pub fn load(model: &Path) -> Result<Whisper, SpeechError> {
        ready(model)?;
        let context = WhisperContext::new_with_params(model, WhisperContextParameters::default())?;
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        Ok(Whisper {
            multilingual: context.is_multilingual(),
            state: context.create_state()?,
            // Six are hardly faster than four, and on a busy computer their waiting for each other can
            // take seconds.
            threads: (cores / 2).clamp(1, 4) as i32,
        })
    }

    /// With `threads` of the processor's, instead of as many as is thought best.
    pub fn with_threads(self, threads: i32) -> Whisper {
        Whisper {
            threads: threads.max(1),
            ..self
        }
    }

    /// What is said in `samples`, in `language` (`en`; ignored by a model that knows only
    /// English), as whisper writes it. Only a whole text is tried again where whisper is unsure: a talk
    /// show in the room makes it unsure all the time. `wanted` is asked between the steps, on this
    /// thread: once it says no, this ends with an error.
    pub fn text(
        &mut self,
        samples: &[f32],
        language: &str,
        pass: Pass,
        wanted: &dyn Fn() -> bool,
    ) -> Result<String, SpeechError> {
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_n_threads(match pass {
            Pass::Word => self.threads.min(2),
            Pass::Whole | Pass::Shown => self.threads,
        });
        params.set_language(Some(if self.multilingual { language } else { "en" }));
        params.set_no_context(true);
        params.set_no_timestamps(true);
        params.set_suppress_nst(true);
        params.set_print_progress(false);
        params.set_print_special(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        if pass != Pass::Whole {
            params.set_temperature_inc(0.0);
        }
        let mut padded;
        let samples = if samples.len() < SHORTEST {
            padded = samples.to_vec();
            padded.resize(SHORTEST, 0.0);
            &padded
        } else {
            samples
        };
        params.set_audio_ctx(context_for(samples.len(), pass));
        params.set_max_tokens(tokens_for(samples.len()));
        end_unless(&mut params, &wanted);
        self.state.full(params, samples)?;
        let mut text = String::new();
        for segment in self.state.as_iter() {
            text += &segment.to_str_lossy()?;
        }
        Ok(text)
    }
}

/// Ends the work done with `params` once `wanted` says no. `wanted` must live until that is over.
///
/// `whisper-rs` has a safe function for this, which hands the closure over as another type than it reads
/// it as, and so calls whatever is there.
#[allow(unsafe_code)]
fn end_unless(params: &mut FullParams<'_, '_>, wanted: &&dyn Fn() -> bool) {
    unsafe extern "C" fn unwanted(wanted: *mut c_void) -> bool {
        // SAFETY: what was set below: a reference that outlives the call it was set for, and which
        // nothing writes to.
        let wanted = unsafe { &*wanted.cast_const().cast::<&dyn Fn() -> bool>() };
        !wanted()
    }
    // SAFETY: whisper.cpp calls it with the pointer given beside it, on the thread that called
    // `whisper_full`, and not after that returns: `wanted` is an argument of the function that does.
    unsafe {
        params.set_abort_callback(Some(unwanted));
        params.set_abort_callback_user_data(std::ptr::from_ref(wanted).cast_mut().cast());
    }
}

/// How much of whisper's window its encoder reads for `samples`: all of it takes as long for a word as
/// for half a minute (1.6 s with `base` on six cores, against 0.45 s for eleven seconds read this way).
/// Without some room after the end it repeats itself or mishears the last words: with 128 (2.6 s) it can
/// write a short "Stop." a dozen times over, which does for a word that is looked for and costs half as
/// much, and with twice that what it writes for the whole window.
fn context_for(samples: usize, pass: Pass) -> i32 {
    let room = match pass {
        Pass::Whole | Pass::Shown => 256,
        Pass::Word => 128,
    };
    (samples * FULL_CONTEXT / WINDOW + room).min(FULL_CONTEXT) as i32
}

/// The most tokens that `samples` can hold: nobody says more than eight in a second. It ends the
/// repetitions whisper can fall into.
fn tokens_for(samples: usize) -> i32 {
    (samples * 8 / RATE as usize + 16) as i32
}

/// Silero's voice detection, as whisper.cpp runs it.
pub struct Silero {
    context: WhisperVadContext,
    /// The latest sound, [`PAST`] at most.
    past: Vec<f32>,
}

impl fmt::Debug for Silero {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Silero").finish_non_exhaustive()
    }
}

impl Silero {
    /// Loads the model in the file `model`.
    pub fn load(model: &Path) -> Result<Silero, SpeechError> {
        ready(model)?;
        let mut params = WhisperVadContextParams::new();
        params.set_n_threads(1);
        let path = model
            .to_str()
            .ok_or_else(|| SpeechError::Failed("the voice detection's path isn't UTF-8".into()))?;
        Ok(Silero {
            context: WhisperVadContext::new(path, params)?,
            past: Vec::with_capacity(PAST + FRAME),
        })
    }
}

impl Voice for Silero {
    fn heard(&mut self, frame: &[f32]) -> f32 {
        // The library starts afresh with each call, so it hears the last second again each time.
        self.past.extend_from_slice(frame);
        let over = self.past.len().saturating_sub(PAST);
        self.past.drain(..over);
        match self.context.detect_speech(&self.past) {
            Ok(()) => self.context.probabilities().last().copied().unwrap_or(0.0),
            Err(_) => 0.0,
        }
    }

    fn forget(&mut self) {
        self.past.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_as_much_as_was_said() {
        let second = RATE as usize;
        assert_eq!(context_for(second * 10, Pass::Whole), 500 + 256);
        assert_eq!(context_for(second * 2, Pass::Word), 100 + 128);
        assert_eq!(context_for(second * 60, Pass::Whole), FULL_CONTEXT as i32);
    }

    #[test]
    fn a_missing_model_is_said_not_crashed_on() {
        let gone = Path::new("/nonexistent/ggml-base.bin");
        assert!(matches!(
            Whisper::load(gone),
            Err(SpeechError::NoModel(_) | SpeechError::Processor)
        ));
        assert!(Silero::load(gone).is_err());
    }
}
