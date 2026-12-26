//! Where speech begins and ends in what the microphone hears, and how loud it is.

use std::time::Duration;

use crate::audio::RATE;

/// Samples in a frame of the voice detection: 32 ms, what Silero takes.
pub const FRAME: usize = 512;
/// How sure the voice detection must be that speech begins, and that it goes on. The second is
/// lower, so that a soft word doesn't end a sentence.
const BEGINS: f32 = 0.5;
const GOES_ON: f32 = 0.35;
/// Frames of speech in a row that begin it: about 0.1 s. A click or a cough is shorter.
const TO_BEGIN: usize = 3;
/// How much from before the speech is kept: a soft first sound comes before the detection is sure.
const BEFORE: usize = RATE as usize * 3 / 10;

/// What a sound is recognised for, which says how much trouble is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pass {
    /// All that was said: the text that counts.
    Whole,
    /// The text so far, shown while more is said: soon matters more than right.
    Shown,
    /// Whether a word was said, in whatever goes on for minutes: it leaves the processor to others.
    Word,
}

/// Tells speech from other sounds.
pub trait Voice {
    /// How sure it is that the newest frame, of [`FRAME`] samples, is speech: 0 to 1.
    fn heard(&mut self, frame: &[f32]) -> f32;
    /// What comes next follows on nothing that was heard before.
    fn forget(&mut self);
}

/// Where in what is heard speech begins or ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Began,
    /// It was quiet for as long as was set.
    Ended,
}

/// Finds one stretch of speech, pauses and all, and holds its sound.
#[derive(Debug)]
pub struct Speech {
    /// How many quiet frames end it; none if it only ends by [`Speech::take`].
    pause: Option<usize>,
    /// Samples not yet a frame.
    rest: Vec<f32>,
    /// Before it begins: the last [`BEFORE`] and the frames that may begin it. After: all of it.
    sound: Vec<f32>,
    began: bool,
    ended: bool,
    /// Frames of speech in a row, before it began; quiet ones in a row, after.
    run: usize,
}

impl Speech {
    /// Speech that ends after `pause` of quiet, or not by itself.
    pub fn new(pause: Option<Duration>) -> Speech {
        let mut speech = Speech {
            pause: None,
            rest: Vec::new(),
            sound: Vec::new(),
            began: false,
            ended: false,
            run: 0,
        };
        speech.end_after(pause);
        speech
    }

    /// Has it end after `pause` of quiet from now on, or not by itself.
    pub fn end_after(&mut self, pause: Option<Duration>) {
        let frame = Duration::from_secs(1) * FRAME as u32 / RATE;
        self.pause = pause.map(|p| p.div_duration_f64(frame).ceil() as usize);
    }

    /// Hears `samples`; what comes after its end is dropped. Says if it began or ended in them (if
    /// both, that it ended).
    pub fn hear(&mut self, voice: &mut dyn Voice, samples: &[f32]) -> Option<Edge> {
        self.rest.extend_from_slice(samples);
        let rest = std::mem::take(&mut self.rest);
        let (frames, left) = rest.as_chunks::<FRAME>();
        let mut edge = None;
        for frame in frames {
            if self.ended {
                break;
            }
            edge = self.frame(voice, frame).or(edge);
        }
        self.rest = left.to_vec();
        edge
    }

    fn frame(&mut self, voice: &mut dyn Voice, frame: &[f32; FRAME]) -> Option<Edge> {
        let sure = voice.heard(frame);
        self.sound.extend_from_slice(frame);
        if !self.began {
            self.run = if sure >= BEGINS { self.run + 1 } else { 0 };
            if self.run == TO_BEGIN {
                (self.began, self.run) = (true, 0);
                return Some(Edge::Began);
            }
            let over = self.sound.len().saturating_sub(BEFORE + self.run * FRAME);
            self.sound.drain(..over);
            return None;
        }
        self.run = if sure >= GOES_ON { 0 } else { self.run + 1 };
        if self.pause.is_some_and(|pause| self.run >= pause) {
            self.ended = true;
            return Some(Edge::Ended);
        }
        None
    }

    /// Whether speech began.
    pub fn began(&self) -> bool {
        self.began
    }

    /// The sound of it so far, from a little before it began; nothing before that.
    pub fn sound(&self) -> &[f32] {
        if self.began { &self.sound } else { &[] }
    }

    /// Lets go of all but the last `length` of its sound. Whether there was more.
    pub fn keep_last(&mut self, length: Duration) -> bool {
        if self.began {
            let kept = (length.as_secs_f64() * f64::from(RATE)) as usize;
            let over = self.sound.len().saturating_sub(kept);
            self.sound.drain(..over);
            over > 0
        } else {
            false
        }
    }

    /// How long it is so far.
    pub fn length(&self) -> Duration {
        Duration::from_secs_f64(self.sound().len() as f64 / f64::from(RATE))
    }

    /// The sound of it, without most of the quiet at its end; and it starts again, with nothing heard.
    pub fn take(&mut self) -> Vec<f32> {
        let mut sound = std::mem::take(&mut self.sound);
        if self.began {
            let quiet = (self.run * FRAME).saturating_sub(BEFORE);
            sound.truncate(sound.len() - quiet.min(sound.len()));
        } else {
            sound.clear();
        }
        (self.began, self.ended, self.run) = (false, false, 0);
        self.rest.clear();
        sound
    }
}

/// How loud `samples` are, from 0 (-60 dB or less) to 1, as a meter shows it.
pub fn level(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let power = samples.iter().map(|s| f64::from(s * s)).sum::<f64>() / samples.len() as f64;
    ((power.log10() * 10.0 + 60.0) / 60.0).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Takes a loud frame for speech.
    struct Loud;

    impl Voice for Loud {
        fn heard(&mut self, frame: &[f32]) -> f32 {
            frame[0]
        }
        fn forget(&mut self) {}
    }

    fn frames(level: f32, frames: usize) -> Vec<f32> {
        vec![level; FRAME * frames]
    }

    #[test]
    fn speech_begins_and_ends_after_the_pause() {
        let mut speech = Speech::new(Some(Duration::from_millis(320)));
        assert_eq!(speech.hear(&mut Loud, &frames(0.0, 40)), None);
        assert!(speech.sound().is_empty());
        assert_eq!(speech.hear(&mut Loud, &frames(0.9, 5)), Some(Edge::Began));
        // A pause within a sentence, and a soft word.
        assert_eq!(speech.hear(&mut Loud, &frames(0.0, 9)), None);
        assert_eq!(speech.hear(&mut Loud, &frames(0.4, 1)), None);
        assert_eq!(speech.hear(&mut Loud, &frames(0.0, 9)), None);
        assert_eq!(speech.hear(&mut Loud, &frames(0.0, 9)), Some(Edge::Ended));
        let sound = speech.take();
        // Some from before it, all of it, and a little quiet at the end.
        assert_eq!(sound.iter().filter(|s| **s > 0.8).count(), FRAME * 5);
        assert!(sound.len() < FRAME * (5 + 10 + 20));
        assert!(!speech.began() && speech.sound().is_empty());
    }

    #[test]
    fn a_click_is_no_speech() {
        let mut speech = Speech::new(None);
        for _ in 0..20 {
            assert_eq!(speech.hear(&mut Loud, &frames(0.9, 2)), None);
            assert_eq!(speech.hear(&mut Loud, &frames(0.0, 1)), None);
        }
        assert!(speech.take().is_empty());
    }

    #[test]
    fn frames_are_put_together_from_what_comes() {
        let mut speech = Speech::new(None);
        let mut edges = 0;
        for part in frames(0.9, 10).chunks(320) {
            edges += usize::from(speech.hear(&mut Loud, part).is_some());
        }
        assert_eq!(edges, 1);
        assert_eq!(speech.take().len(), FRAME * 10);
    }

    #[test]
    fn loudness_is_a_meters() {
        assert_eq!(level(&[0.0; 100]), 0.0);
        assert_eq!(level(&[]), 0.0);
        assert!((level(&[1.0; 100]) - 1.0).abs() < 1e-9);
        assert!((level(&[0.0316; 100]) - 0.5).abs() < 0.01);
    }
}
