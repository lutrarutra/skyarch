//! Speech with Phonon, a small English model, through its makers' own engine (`ptts`), which is Rust.

use std::path::{Path, PathBuf};
use std::sync::Once;

use ptts::checkpoint::read_config;
use ptts::preprocess::Lang;
use ptts::synth::{DeviceKind, Quant, Synth, SynthBuilder};
use xn::threadpool::PoolConfig;

use crate::speak::{SpeakError, Speaks};

/// The processor's threads it takes: more hardly make it quicker, and one is slow to begin.
const THREADS: usize = 2;
const VOICE: &str = "voice";

/// The files of a voice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Files {
    pub voice: PathBuf,
    pub weights: PathBuf,
    pub config: PathBuf,
    pub words: PathBuf,
}

/// The model, loaded: about 0.3 GB.
#[derive(Debug)]
pub struct Phonon(Synth);

impl Phonon {
    pub fn load(files: &Files) -> Result<Phonon, SpeakError> {
        static THREADS_MADE: Once = Once::new();
        THREADS_MADE.call_once(threads);
        let Files {
            voice,
            weights,
            config,
            words,
        } = files;
        for file in [voice, weights, config, words] {
            if !Path::is_file(file) {
                return Err(SpeakError::NoVoice(file.clone()));
            }
        }
        SynthBuilder::new(read_config(config).map_err(failed)?, weights, Lang::En)
            .tokenizer_file(words)
            .device(DeviceKind::Cpu)
            .quant(Quant::F32)
            .add_voice(VOICE, voice)
            .voice(VOICE)
            .build()
            .map(Phonon)
            .map_err(failed)
    }
}

/// Makes the engine's threads. By itself it takes as many as there are processors, which are then in
/// each other's way: on a busy computer that is slower, for three times the work. It has some of its own
/// and some of rayon's, for the whole process. Nothing else in the daemon uses rayon's; if something did
/// first, they stay as they are.
fn threads() {
    let pool = rayon::ThreadPoolBuilder::new().num_threads(THREADS);
    let _ = pool.thread_name(|n| format!("speaking {n}")).build_global();
    let others = PoolConfig {
        workers: THREADS - 1,
        spin_budget: None,
    };
    xn::threadpool::start_pool_with(others, |work| {
        let thread = std::thread::Builder::new().name("speaking".into());
        // Without it the engine would wait for ever for this thread: better that this ends in a panic,
        // which costs the voice and nothing else.
        thread.spawn(work).expect("a thread to speak with");
    });
}

impl Speaks for Phonon {
    fn rate(&self) -> u32 {
        self.0.sample_rate()
    }

    fn say(&mut self, text: &str, sound: &mut dyn FnMut(&[f32]) -> bool) -> Result<(), SpeakError> {
        // Dropped before its end, the stream ends its threads.
        for chunk in self.0.stream(text).map_err(failed)? {
            if !sound(&chunk.map_err(failed)?) {
                break;
            }
        }
        Ok(())
    }
}

fn failed(e: ptts::Error) -> SpeakError {
    SpeakError::Failed(e.to_string())
}
