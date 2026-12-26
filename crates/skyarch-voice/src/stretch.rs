//! Speech made quicker or slower at the same pitch, while it comes.
//!
//! It is cut into pieces of 30 ms that overlap by half, taken from further apart (or closer together)
//! than they are put. Each is moved by up to 8 ms to where it goes on best from the one before
//! (WSOLA: "waveform similarity overlap-add"), so that the voice's waves don't break at the seams.

/// Half a piece, in thousandths of a second: how much is put out at a time.
const HOP: usize = 15;
/// How far a piece may be moved.
const SEARCH: usize = 8;

/// Plays what is given `speed` times as fast.
#[derive(Debug)]
pub struct Stretch {
    speed: f64,
    hop: usize,
    search: usize,
    /// What came and may be needed still.
    input: Vec<f32>,
    /// Where in `input` the next piece is taken from.
    at: f64,
    /// How the piece before goes on; none before the first.
    before: Option<Vec<f32>>,
}

impl Stretch {
    /// For sound of `rate` samples a second.
    pub fn new(rate: u32, speed: f64) -> Stretch {
        let samples = |thousandths: usize| rate as usize * thousandths / 1000;
        Stretch {
            speed: if speed.is_finite() {
                speed.clamp(0.25, 4.0)
            } else {
                1.0
            },
            hop: samples(HOP),
            search: samples(SEARCH),
            input: Vec::new(),
            at: 0.0,
            before: None,
        }
    }

    /// Whether it changes nothing.
    fn is_even(&self) -> bool {
        (self.speed - 1.0).abs() < 0.01
    }

    /// Takes the next `sound` and puts out what is ready.
    pub fn push(&mut self, sound: &[f32]) -> Vec<f32> {
        if self.is_even() {
            return sound.to_vec();
        }
        self.input.extend_from_slice(sound);
        let mut out = Vec::new();
        while self.at as usize + self.search + 2 * self.hop <= self.input.len() {
            self.put(&mut out);
        }
        // Nothing before this is looked at again.
        let over = (self.at as usize)
            .saturating_sub(self.search)
            .min(self.input.len());
        self.input.drain(..over);
        self.at -= over as f64;
        out
    }

    /// The rest, when no more comes.
    pub fn finish(&mut self) -> Vec<f32> {
        let mut out = Vec::new();
        let end = self.input.len();
        self.input.resize(end + self.search + 2 * self.hop, 0.0);
        while (self.at as usize) < end {
            self.put(&mut out);
        }
        self.input.clear();
        self.at = 0.0;
        self.before = None;
        out
    }

    /// Puts out one piece, laid over the end of the one before.
    fn put(&mut self, out: &mut Vec<f32>) {
        let at = self.at as usize;
        let from = match &self.before {
            None => at,
            Some(before) => {
                let likeness = |from: &usize| {
                    let piece = &self.input[*from..*from + self.hop];
                    let (mut same, mut loud) = (0.0, 1e-9);
                    for (a, b) in piece.iter().zip(before) {
                        same += a * b;
                        loud += a * a;
                    }
                    same / f32::sqrt(loud)
                };
                (at.saturating_sub(self.search)..=at + self.search)
                    .max_by(|a, b| likeness(a).total_cmp(&likeness(b)))
                    .unwrap_or(at)
            }
        };
        let piece = &self.input[from..from + self.hop];
        match &self.before {
            None => out.extend_from_slice(piece),
            Some(before) => out.extend(before.iter().zip(piece).enumerate().map(|(i, (a, b))| {
                let part = i as f32 / self.hop as f32;
                a * (1.0 - part) + b * part
            })),
        }
        let next = from + self.hop;
        self.before = Some(self.input[next..next + self.hop].to_vec());
        self.at += self.hop as f64 * self.speed;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 24_000;

    /// Two seconds of 200 Hz.
    fn tone() -> Vec<f32> {
        let step = 200.0 * std::f32::consts::TAU / RATE as f32;
        (0..2 * RATE).map(|i| (i as f32 * step).sin()).collect()
    }

    fn stretched(sound: &[f32], speed: f64, chunk: usize) -> Vec<f32> {
        let mut stretch = Stretch::new(RATE, speed);
        let mut out: Vec<f32> = sound.chunks(chunk).flat_map(|c| stretch.push(c)).collect();
        out.extend(stretch.finish());
        out
    }

    #[test]
    fn the_length_changes_and_the_pitch_does_not() {
        for speed in [0.5, 0.8, 1.25, 1.5, 2.0] {
            let out = stretched(&tone(), speed, 1920);
            let wanted = 2.0 * f64::from(RATE) / speed;
            let off = (out.len() as f64 - wanted).abs() / wanted;
            assert!(off < 0.03, "{speed}: {} for {wanted}", out.len());
            // 200 Hz still, as loud, and with no jump.
            let middle = &out[2400..out.len() - 4800];
            let crossings = middle.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0);
            let pitch = crossings.count() as f64 * f64::from(RATE) / middle.len() as f64;
            assert!((pitch - 200.0).abs() < 4.0, "{speed}: {pitch} Hz");
            let power = middle.iter().map(|s| s * s).sum::<f32>() / middle.len() as f32;
            assert!((power - 0.5).abs() < 0.05, "{speed}: {power}");
            let jump = middle.windows(2).map(|w| (w[1] - w[0]).abs());
            assert!(jump.fold(0.0, f32::max) < 0.12, "{speed}");
        }
    }

    #[test]
    fn it_doesnt_matter_how_it_comes() {
        let whole = stretched(&tone(), 1.3, usize::MAX);
        assert_eq!(whole, stretched(&tone(), 1.3, 777));
        assert_eq!(stretched(&tone(), 1.0, 777), tone());
        assert!(stretched(&[], 1.3, 1).is_empty());
        assert!(!stretched(&[0.1; 40], 1.3, 7).is_empty());
    }
}
