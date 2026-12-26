//! How long hearing and speaking take on this computer, without a microphone or a loudspeaker: Phonon
//! says some requests, and whisper makes them out, at the end and as they would be said.
//! `cargo run --release -p skyarch-voice --features whisper,phonon --example measure -- FOLDER MODEL
//! THREADS…`, with the files of `skyarch-models`' `speech.rs` in the folder.

use std::error::Error;
use std::path::Path;
use std::time::{Duration, Instant};

use skyarch_voice::audio::RATE;
use skyarch_voice::listen::{FRAME, Pass, Voice};
use skyarch_voice::phonon::{Files, Phonon};
use skyarch_voice::speak::Speaks;
use skyarch_voice::whisper::{Silero, Whisper};

/// Said by each voice.
const SAID: [&str; 4] = [
    "Open Firefox.",
    "What is on my calendar tomorrow afternoon?",
    "Find the letter from the insurance in my downloads folder, and move it to documents.",
    "Write a mail to Anna that I will be about twenty minutes late, and ask her whether she could \
     start the meeting without me, then turn the volume down and open the slides.",
];
/// How often the text so far is wanted while more is said.
const EVERY: Duration = Duration::from_millis(500);

fn main() -> Result<(), Box<dyn Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [folder, model, threads @ ..] = arguments.as_slice() else {
        return Err("measure FOLDER MODEL THREADS...".into());
    };
    let file = |name: &str| Path::new(folder).join(name);
    println!("before anything: {}", memory());
    let mut silero = Silero::load(&file("ggml-silero-v6.2.0.bin"))?;
    let mut said = Vec::new();
    for voice in ["harper", "miles"] {
        let loading = Instant::now();
        let mut phonon = Phonon::load(&Files {
            voice: file(&format!("phonon-voice-{voice}.safetensors")),
            weights: file("phonon-31m-en.safetensors"),
            config: file("phonon-31m-en.json"),
            words: file("phonon-31m-en-tokenizer.json"),
        })?;
        println!("{voice} loaded in {:.0?}: {}", loading.elapsed(), memory());
        for text in SAID {
            let (mut sound, mut first) = (Vec::new(), None);
            let begun = Instant::now();
            phonon.say(text, &mut |part| {
                first.get_or_insert_with(|| begun.elapsed());
                sound.extend_from_slice(part);
                true
            })?;
            let long = sound.len() as f64 / f64::from(phonon.rate());
            println!(
                "  {long:.1} s: the first sound after {:.0?}, {:.1} times as fast as said",
                first.unwrap_or_default(),
                long / begun.elapsed().as_secs_f64(),
            );
            said.push((text, resampled(&sound, phonon.rate())));
        }
    }
    println!("{} after speaking", memory());
    for threads in threads {
        let loading = Instant::now();
        let mut whisper = Whisper::load(&file(model))?.with_threads(threads.parse()?);
        println!(
            "{model}, {threads} threads, loaded in {:.0?}",
            loading.elapsed()
        );
        // The first pass is slower: it isn't measured.
        whisper.text(&said[0].1, "en", Pass::Whole, &|| true)?;
        for (text, sound) in &said {
            let (frames, _) = sound.as_chunks::<FRAME>();
            let detecting = Instant::now();
            for frame in frames {
                silero.heard(frame);
            }
            silero.forget();
            let frame = detecting.elapsed() / frames.len() as u32;
            let hearing = Instant::now();
            let heard = whisper.text(sound, "en", Pass::Whole, &|| true)?;
            let whole = hearing.elapsed();
            let (live, busy) = live(&mut whisper, sound)?;
            println!(
                "  {:.1} s: whole in {} ms; {live}; {busy:.0} % of a processor; a frame {frame:.1?}",
                sound.len() as f64 / f64::from(RATE),
                whole.as_millis(),
            );
            if plain(&heard) != plain(text) {
                println!("    said  {text}\n    heard {}", heard.trim());
            }
        }
        println!("  {}", memory());
    }
    Ok(())
}

/// The text so far, worked out again and again as `sound` is said, as the ears do it: how often it was
/// there anew, how old it was then at most, and the processor time it took.
fn live(whisper: &mut Whisper, sound: &[f32]) -> Result<(String, f64), Box<dyn Error>> {
    let every = EVERY.as_secs_f64();
    let long = sound.len() as f64 / f64::from(RATE);
    let (mut now, mut passes, mut slowest) = (every, 0, Duration::ZERO);
    let spent = processor_time();
    while now < long {
        let begun = Instant::now();
        let until = (now * f64::from(RATE)) as usize;
        whisper.text(&sound[..until], "en", Pass::Shown, &|| true)?;
        let took = begun.elapsed();
        slowest = slowest.max(took);
        passes += 1;
        now += every.max(took.as_secs_f64());
    }
    let spent = processor_time() - spent;
    let often = format!(
        "live {passes} times, {:.0} ms apart, {} ms at most each",
        long / f64::from(passes.max(1)) * 1000.0,
        slowest.as_millis()
    );
    Ok((often, spent.as_secs_f64() / long * 100.0))
}

/// The words alone.
fn plain(text: &str) -> String {
    let letters = text.to_lowercase();
    let words = letters.split(|c: char| !c.is_alphanumeric());
    words
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// `sound` at the rate whisper takes, in between by a line: enough for speech.
fn resampled(sound: &[f32], rate: u32) -> Vec<f32> {
    let step = f64::from(rate) / f64::from(RATE);
    let at = |i: usize| {
        let place = i as f64 * step;
        let (left, part) = (place as usize, place.fract() as f32);
        let next = sound.get(left + 1).copied().unwrap_or_default();
        sound.get(left).map(|s| s + (next - s) * part)
    };
    (0..).map_while(at).collect()
}

/// What of this process is in memory, and was at most.
fn memory() -> String {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let of = |name: &str| {
        let line = status.lines().find_map(|line| line.strip_prefix(name));
        let kib = line.and_then(|line| line.split_whitespace().next()?.parse::<u64>().ok());
        kib.unwrap_or_default() / 1024
    };
    format!("{} MB in memory, {} at most", of("VmRSS:"), of("VmHWM:"))
}

/// The processor time of this process and its threads.
fn processor_time() -> Duration {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let after = stat.rsplit(')').next().unwrap_or_default();
    let fields: Vec<u64> = after
        .split_whitespace()
        .map(|field| field.parse().unwrap_or_default())
        .collect();
    // `utime` and `stime`, in hundredths of a second.
    let ticks = fields.get(11).unwrap_or(&0) + fields.get(12).unwrap_or(&0);
    Duration::from_millis(ticks * 10)
}
