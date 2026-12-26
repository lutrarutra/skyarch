//! What a speech model hears in WAV files (16 kHz, 16 bits, one channel), and how long it takes:
//! `cargo run --release -p skyarch-voice --features whisper --example transcribe -- MODEL VAD FILE…`.

use std::error::Error;
use std::path::Path;
use std::time::Instant;

use skyarch_voice::audio::RATE;
use skyarch_voice::listen::{FRAME, Pass, Voice};
use skyarch_voice::whisper::{Silero, Whisper};

fn main() -> Result<(), Box<dyn Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [model, vad, files @ ..] = arguments.as_slice() else {
        return Err("give the speech model, the voice detection and WAV files".into());
    };
    let loading = Instant::now();
    let mut whisper = Whisper::load(Path::new(model))?;
    println!("loaded in {:?}", loading.elapsed());
    let mut silero = Silero::load(Path::new(vad))?;
    for file in files {
        let bytes = std::fs::read(file)?;
        let data = bytes
            .windows(4)
            .position(|w| w == b"data")
            .and_then(|at| bytes.get(at + 8..))
            .ok_or("no WAV file")?;
        let (samples, _) = data.as_chunks::<2>();
        let samples: Vec<f32> = samples
            .iter()
            .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
            .collect();
        let (frames, _) = samples.as_chunks::<FRAME>();
        let detecting = Instant::now();
        let speech = frames.iter().filter(|f| silero.heard(*f) > 0.5).count();
        println!(
            "{file}: {:.1} s, {speech} of {} frames are speech, {:?} each",
            samples.len() as f64 / f64::from(RATE),
            frames.len(),
            detecting.elapsed() / frames.len().max(1) as u32,
        );
        silero.forget();
        for pass in [Pass::Word, Pass::Shown, Pass::Whole] {
            let hearing = Instant::now();
            let text = whisper.text(&samples, "en", pass, &|| true)?;
            println!("  {pass:?}, {:?}: {}", hearing.elapsed(), text.trim());
        }
    }
    Ok(())
}
