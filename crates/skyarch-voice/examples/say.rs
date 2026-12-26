//! Speaks through the sound server, and says how quickly: `say FOLDER VOICE OUTPUT SPEED TEXT…`, with
//! the files of `skyarch-models`' `speech.rs` in the folder. No output: `-`, only measured; the default one:
//! an empty name. Every text is said twice, as the first time is slower.

use std::error::Error;
use std::path::Path;
use std::time::Instant;

use skyarch_voice::audio::Speaker;
use skyarch_voice::phonon::{Files, Phonon};
use skyarch_voice::speak::Speaks;
use skyarch_voice::stretch::Stretch;

fn main() -> Result<(), Box<dyn Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [folder, voice, output, speed, texts @ ..] = arguments.as_slice() else {
        return Err("say FOLDER VOICE OUTPUT SPEED TEXT...".into());
    };
    let file = |name: &str| Path::new(folder).join(name);
    let loading = Instant::now();
    let mut phonon = Phonon::load(&Files {
        voice: file(&format!("phonon-voice-{voice}.safetensors")),
        weights: file("phonon-31m-en.safetensors"),
        config: file("phonon-31m-en.json"),
        words: file("phonon-31m-en-tokenizer.json"),
    })?;
    println!("loaded in {:.0?}", loading.elapsed());
    let rate = phonon.rate();
    for text in texts.iter().flat_map(|text| [text, text]) {
        let begun = Instant::now();
        let mut stretch = Stretch::new(rate, speed.parse()?);
        let mut speaker = None;
        let (mut first, mut length) = (None, 0);
        phonon.say(text, &mut |sound| {
            first.get_or_insert_with(|| begun.elapsed());
            let sound = stretch.push(sound);
            length += sound.len();
            if output == "-" {
                return true;
            }
            let name = Some(output.as_str()).filter(|name| !name.is_empty());
            let speaker = speaker.get_or_insert_with(|| Speaker::open(name, rate, "An example"));
            speaker.as_ref().is_ok_and(|speaker| speaker.play(&sound))
        })?;
        let made = begun.elapsed();
        let length = length as f64 / f64::from(rate);
        if let Some(speaker) = speaker {
            let speaker = speaker?;
            speaker.play(&stretch.finish());
            speaker.finish();
        }
        println!(
            "{length:.1} s of speech: the first after {:.0?}, all made after {made:.1?} (x{:.1}), over after {:.1?}",
            first.unwrap_or_default(),
            length / made.as_secs_f64(),
            begun.elapsed()
        );
    }
    Ok(())
}
