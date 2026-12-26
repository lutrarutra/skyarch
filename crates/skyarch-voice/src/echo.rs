//! What a microphone hears of what is played beside it, and what else there is: a person who speaks at the same
//! time ([`Room::unexplained`]), and what they say ([`without`]).
//!
//! The echo is worked out at once for a stretch of sound, as the one that explains most of what was heard: the
//! least squares, over everything a room can do to a sound within a tenth of a second. The usual echo cancelling
//! (PipeWire has WebRTC's) follows the room bit by bit instead. That is for calls, where no sound may wait: it
//! lets some through until it knows the room, and again whenever the sound stumbles, and it takes short
//! words of the person's for echo. Here a third of a second is there to look at, and nothing is learned that
//! could be lost.
//!
//! Sound stumbles, above all on a busy computer: one of the two loses a few milliseconds, and no single echo
//! explains what is before and after that. [`Room::again`] is for this. It goes by the echo that the room had
//! before, and lets it come sooner or later a few times within the stretch.

use std::ops::Range;

/// The parts of a second that are left out to work it out quickly: speech is known by its lower tones.
const LESS: usize = 4;
/// How long an echo goes on, in samples of either kind: a tenth of a second at a quarter of the samples, half of
/// that at all of them; and how much sooner than where it is found it may begin.
const TAPS: usize = 400;
const ALL_TAPS: usize = 800;
const SOONER: usize = 40;
/// With so little of its power left, a sound is an echo, and no better explanation is looked for.
const EXPLAINED: f32 = 0.01;
/// With so little left of all that is looked at, its echo is the room's, and nobody else is in it.
const KNOWN: f32 = 0.05;
/// How much sooner or later the echo may come after a stumble, in a quarter of the samples: a fifth of a second.
const STUMBLE: usize = 800;
/// How often it may stumble within the newest sound, and in which steps that is looked for (2 ms).
const STUMBLES: usize = 3;
const STEP: usize = 8;

/// What is known of the room.
#[derive(Debug, Default)]
pub struct Room {
    /// Its echo, as it was when nobody else was heard.
    echo: Option<Vec<f32>>,
    /// How much later than it is heard a sound is over in what was played, by the latest look that explained it,
    /// in samples.
    late: usize,
}

impl Room {
    /// How loud that is (as the root of the mean square) in the newest `length` samples of `heard` which is
    /// no echo of `played`. That begins before `heard` does, and holds all that can be heard in it.
    pub fn unexplained(&self, heard: &[f32], played: &[f32], length: usize) -> f32 {
        let (heard, played) = (fewer(heard), Shifted::new(played));
        let before = heard.len().saturating_sub(length / LESS);
        let newest = &heard[before..];
        let all = dot(newest, newest);
        // Where in what was played it is: by all of it, which is surer, or by the newest alone, if one of the
        // two stumbled in between.
        let mut least = all;
        for (part, before) in [(&heard[..], before), (newest, 0)] {
            if let Some(at) = played.place(part) {
                let (played, at) = played.at(at + before * LESS);
                let rest = less(newest, played, at, &echo(newest, played, at, TAPS));
                least = least.min(dot(&rest, &rest));
            }
            if least < all * EXPLAINED {
                break;
            }
        }
        root(least, newest.len())
    }

    /// Learns the room's echo from all of `heard`, unless there is more in it than that. Returns whether it did.
    pub fn learn(&mut self, heard: &[f32], played: &[f32]) -> bool {
        let (heard, all) = (fewer(heard), Shifted::new(played));
        let Some(place) = all.place(&heard) else {
            return false;
        };
        let (part, at) = all.at(place);
        let echo = echo(&heard, part, at, TAPS);
        let rest = less(&heard, part, at, &echo);
        let known = dot(&rest, &rest) < dot(&heard, &heard) * KNOWN;
        if known {
            self.echo = Some(echo);
            self.late = played.len().saturating_sub(place + heard.len() * LESS);
        }
        known
    }

    /// As [`Room::unexplained`], if the sound stumbled: then what is left by the echo that the room had, each
    /// part of it at its own time, or silent.
    pub fn again(&self, heard: &[f32], played: &[f32], length: usize) -> f32 {
        let heard = fewer(heard);
        let newest = &heard[heard.len().saturating_sub(length / LESS)..];
        let Some(echo) = &self.echo else {
            return root(dot(newest, newest), newest.len());
        };
        // A stumble is of any number of samples, so all of them are looked at, not only every fourth.
        let at = (played.len() / LESS + SOONER).saturating_sub(self.late / LESS + newest.len());
        let from = at.saturating_sub(STUMBLE);
        let mut echoes = Vec::new();
        for played in &Shifted::new(played).0 {
            let to = played.len().min(at + STUMBLE + newest.len());
            if from + newest.len() <= to {
                echoes.push(heard_of(played, from..to, echo));
            }
        }
        root(least_of_parts(newest, &echoes), newest.len())
    }
}

/// A quarter of the samples of a sound, taken from each of the first four on.
struct Shifted([Vec<f32>; LESS]);

impl Shifted {
    fn new(sound: &[f32]) -> Shifted {
        Shifted(std::array::from_fn(|by| {
            fewer(sound.get(by..).unwrap_or_default())
        }))
    }

    /// Where in the sound the piece begins that `part` is most like, by all of its samples.
    fn place(&self, part: &[f32]) -> Option<usize> {
        let about = place(part, &self.0[0])?;
        let near = (about.saturating_sub(1) * LESS)..(about + 2) * LESS;
        let alike = |at: &usize| {
            let piece = self.0[at % LESS].get(at / LESS..)?.get(..part.len())?;
            Some(dot(piece, part).abs() / dot(piece, piece).max(1e-9).sqrt())
        };
        near.filter_map(|at| Some((at, alike(&at)?)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(at, _)| at)
    }

    /// The quarter in which `at` is, and where; a little later, as an echo may begin sooner than where it
    /// is loudest.
    fn at(&self, at: usize) -> (&[f32], usize) {
        (&self.0[at % LESS], at / LESS + SOONER)
    }
}

/// `played[part]` as it is heard with `echo`.
fn heard_of(played: &[f32], part: Range<usize>, echo: &[f32]) -> Vec<f32> {
    let silence = vec![0.0; part.len()];
    let mut heard = less(&silence, played, part.start, echo);
    heard.iter_mut().for_each(|sample| *sample = -*sample);
    heard
}

/// The power that is left of `heard` when each part of it is explained by some piece of the `echoes`, or by
/// silence, with [`STUMBLES`] changes at most.
fn least_of_parts(heard: &[f32], echoes: &[Vec<f32>]) -> f32 {
    let pieces: Vec<&[f32]> = echoes
        .iter()
        .flat_map(|echo| echo.windows(heard.len()))
        .collect();
    let mut rests = vec![0.0; pieces.len() + 1];
    // What is left at least so far, for every piece that the latest step was explained by, and each number
    // of changes.
    let mut least = vec![[0.0f32; STUMBLES + 1]; pieces.len() + 1];
    let mut best = [0.0f32; STUMBLES + 1];
    for (at, step) in heard.chunks(STEP).enumerate() {
        let at = at * STEP;
        for (rest, piece) in rests.iter_mut().zip(&pieces) {
            let piece = &piece[at..at + step.len()];
            let off = |(a, b): (&f32, &f32)| (a - b) * (a - b);
            *rest = step.iter().zip(piece).map(off).sum();
        }
        rests[pieces.len()] = dot(step, step);
        let before = best;
        best = [f32::MAX; STUMBLES + 1];
        for (least, rest) in least.iter_mut().zip(&rests) {
            for changes in 0..=STUMBLES {
                if changes > 0 {
                    least[changes] = least[changes].min(before[changes - 1]);
                }
                least[changes] += rest;
                best[changes] = best[changes].min(least[changes]);
            }
        }
    }
    best.into_iter().fold(f32::MAX, f32::min)
}

fn root(power: f32, samples: usize) -> f32 {
    (power / samples.max(1) as f32).sqrt()
}

/// `heard` without the echo of `played`, which begins before it and goes on for as long. The echo is
/// worked out from the part `known` of `heard`.
pub fn without(heard: &[f32], played: &[f32], known: Range<usize>) -> Vec<f32> {
    let part = &heard[known.clone()];
    let Some(at) = place(&fewer(part), &fewer(played)) else {
        return heard.to_vec();
    };
    let at = (at + SOONER) * LESS;
    let echo = echo(part, played, at, ALL_TAPS);
    let mut rest = heard.to_vec();
    if let Some(begin) = at.checked_sub(known.start) {
        rest = less(heard, played, begin, &echo);
    } else {
        // What was heard before anything that is known of what was played.
        let late = known.start - at;
        let after = less(&heard[late..], played, 0, &echo);
        rest[late..].copy_from_slice(&after);
    }
    rest
}

/// A quarter of the samples.
fn fewer(sound: &[f32]) -> Vec<f32> {
    let (parts, _) = sound.as_chunks::<LESS>();
    let middle = |part: &[f32; LESS]| part.iter().sum::<f32>() / LESS as f32;
    parts.iter().map(middle).collect()
}

/// Where in `whole` the piece begins that `part` is most like, whatever the loudness.
fn place(part: &[f32], whole: &[f32]) -> Option<usize> {
    let square = |sample: &f32| f64::from(*sample) * f64::from(*sample);
    let mut own: f64 = whole.get(..part.len())?.iter().map(square).sum();
    let mut most = (0, 0.0);
    for (at, piece) in whole.windows(part.len().max(1)).enumerate() {
        let alike = f64::from(dot(piece, part).abs()) / own.max(1e-9).sqrt();
        if alike > most.1 {
            most = (at, alike);
        }
        own += whole.get(at + piece.len()).map_or(0.0, square) - piece.first().map_or(0.0, square);
    }
    Some(most.0)
}

/// What was `played` from `late` samples before `at` on, `length` of it; quiet where there is nothing.
struct Played(Vec<f32>, usize);

impl Played {
    fn new(played: &[f32], at: usize, length: usize, taps: usize) -> Played {
        let mut sound = vec![0.0; taps + length];
        // `at` is `taps` in it.
        let first = taps.saturating_sub(at);
        let from = (at + first - taps).min(played.len());
        let there = (played.len() - from).min(sound.len() - first);
        sound[first..first + there].copy_from_slice(&played[from..from + there]);
        Played(sound, taps)
    }

    fn late(&self, by: usize) -> &[f32] {
        &self.0[self.1 - by..self.0.len() - by]
    }
}

/// The echo that explains most of `heard`, which begins at `at` of what was `played`: how strong it is, for each
/// sample that it is late, `taps` of them.
fn echo(heard: &[f32], played: &[f32], at: usize, taps: usize) -> Vec<f32> {
    let played = Played::new(played, at, heard.len(), taps);
    let sound = &played.0;
    // How alike it is to itself, late by each two numbers of samples. Each is the one before in both, but
    // for the first sample and the last.
    let mut like = vec![0.0f64; taps * taps];
    for i in 0..taps {
        like[i * taps] = f64::from(dot(played.late(0), played.late(i)));
    }
    for i in 1..taps {
        for j in 1..=i {
            let come = sound[taps - i] * sound[taps - j];
            let gone = sound[sound.len() - i] * sound[sound.len() - j];
            like[i * taps + j] = like[(i - 1) * taps + j - 1] + f64::from(come - gone);
        }
    }
    let mut echo: Vec<f64> = (0..taps)
        .map(|i| f64::from(dot(played.late(i), heard)))
        .collect();
    // Cholesky's way to solve it. A little more on the diagonal, so that there is a solution whatever was played.
    let more = like[0] * 1e-3 + 1e-9;
    for i in 0..taps {
        let (above, row) = like.split_at_mut(i * taps);
        let row = &mut row[..=i];
        for j in 0..i {
            let other = &above[j * taps..=j * taps + j];
            row[j] = (row[j] - dot_exact(&row[..j], &other[..j])) / other[j];
        }
        let own = dot_exact(&row[..i], &row[..i]);
        row[i] = (row[i] + more - own).max(more).sqrt();
        echo[i] = (echo[i] - dot_exact(&row[..i], &echo[..i])) / row[i];
    }
    for i in (0..taps).rev() {
        let row = &like[i * taps..=i * taps + i];
        echo[i] /= row[i];
        let known = echo[i];
        for (echo, part) in echo.iter_mut().zip(&row[..i]) {
            *echo -= known * part;
        }
    }
    echo.into_iter().map(|strength| strength as f32).collect()
}

/// `heard`, which begins at `at` of what was `played`, less the `echo` of that.
fn less(heard: &[f32], played: &[f32], at: usize, echo: &[f32]) -> Vec<f32> {
    let played = Played::new(played, at, heard.len(), echo.len());
    let mut rest = heard.to_vec();
    for (late, strength) in echo.iter().enumerate() {
        for (rest, sound) in rest.iter_mut().zip(played.late(late)) {
            *rest -= strength * sound;
        }
    }
    rest
}

/// The sum of the products. Eight sums side by side, as the compiler may not put them in another order
/// by itself: it is most of the work here.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let ((a, a_rest), (b, b_rest)) = (a.as_chunks::<8>(), b.as_chunks::<8>());
    let mut sums = [0.0; 8];
    for (a, b) in a.iter().zip(b) {
        for (sum, (a, b)) in sums.iter_mut().zip(a.iter().zip(b)) {
            *sum += a * b;
        }
    }
    let rest: f32 = a_rest.iter().zip(b_rest).map(|(a, b)| a * b).sum();
    sums.iter().sum::<f32>() + rest
}

fn dot_exact(a: &[f64], b: &[f64]) -> f64 {
    let ((a, a_rest), (b, b_rest)) = (a.as_chunks::<8>(), b.as_chunks::<8>());
    let mut sums = [0.0; 8];
    for (a, b) in a.iter().zip(b) {
        for (sum, (a, b)) in sums.iter_mut().zip(a.iter().zip(b)) {
            *sum += a * b;
        }
    }
    let rest: f64 = a_rest.iter().zip(b_rest).map(|(a, b)| a * b).sum();
    sums.iter().sum::<f64>() + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Something like speech: noise that is louder and softer, and has more of the lower tones.
    fn voice(mut seed: u32, length: usize) -> Vec<f32> {
        let mut last = 0.0;
        let sound = |i: usize| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            last = last * 0.9 + ((seed >> 16) as f32 / 65536.0 - 0.5) * 0.3;
            last * (1.0 + (i as f32 / 900.0).sin())
        };
        (0..length).map(sound).collect()
    }

    /// What a room makes of it: late, and from three walls.
    fn room(played: &[f32], late: usize) -> Vec<f32> {
        let from = |i: usize, by: usize| i.checked_sub(by).map_or(0.0, |i| played[i]);
        let heard = |i| {
            from(i, late) * 0.3 - from(i, late + 90) * 0.2
                + from(i, late + 333) * 0.1
                + from(i, late + 550) * 0.05
        };
        (0..played.len()).map(heard).collect()
    }

    fn loud(sound: &[f32]) -> f32 {
        (dot(sound, sound) / sound.len() as f32).sqrt()
    }

    #[test]
    fn an_echo_is_explained_and_a_person_isnt() {
        let played = voice(1, 24_000);
        for late in [0, 40, 1000, 5000] {
            let mut heard = room(&played, late);
            let rest = |heard: &[f32]| Room::default().unexplained(&heard[12_000..], &played, 4800);
            let echo = loud(&heard[19_200..]);
            assert!(
                rest(&heard) < echo * 0.1,
                "late {late}: {} of {echo}",
                rest(&heard)
            );
            // Somebody half as loud says something at the end.
            let person = voice(7, 2400);
            let strength = echo / loud(&person) / 2.0;
            for (heard, person) in heard[21_600..].iter_mut().zip(&person) {
                *heard += person * strength;
            }
            assert!(
                rest(&heard) > echo * 0.2,
                "late {late}: {} of {echo}",
                rest(&heard)
            );
        }
    }

    #[test]
    fn a_stumble_is_no_person() {
        let played = voice(1, 40_000);
        let all = room(&played, 1000);
        let heard = &all;
        let mut known = Room::default();
        // Nothing is known of the room yet.
        let whole = loud(&fewer(&heard[15_200..20_000]));
        let rest = known.again(&heard[..20_000], &played[..20_000], 4800);
        assert!((rest - whole).abs() < 1e-6);
        assert!(known.learn(&heard[4000..20_000], &played[..20_000]));
        let person = voice(7, 2400);
        // So much of what was heard is lost, or came twice, in the middle of the newest sound.
        for (lost, twice) in [(85, 0), (171, 0), (0, 85), (0, 600)] {
            let mut heard = heard[16_000..33_000].to_vec();
            heard.extend_from_slice(&all[33_000 + lost - twice..36_000 - twice]);
            let echo = loud(&heard[heard.len() - 4800..]);
            let rest = known.unexplained(&heard, &played[..36_000], 4800);
            assert!(rest > echo * 0.2, "{lost}, {twice}: {rest} of {echo}");
            let rest = known.again(&heard, &played[..36_000], 4800);
            assert!(rest < echo * 0.15, "{lost}, {twice}: {rest} of {echo}");
            let from = heard.len() - 2400;
            let strength = echo / loud(&person) / 2.0;
            for (heard, person) in heard[from..].iter_mut().zip(&person) {
                *heard += person * strength;
            }
            let rest = known.again(&heard, &played[..36_000], 4800);
            assert!(rest > echo * 0.2, "{lost}, {twice}: {rest} of {echo}");
        }
    }

    #[test]
    fn what_a_person_says_is_left_without_the_echo() {
        let mut played = voice(1, 32_000);
        played[24_000..].fill(0.0);
        for late in [30, 2000] {
            let echo = room(&played, late);
            let person = voice(7, 22_000);
            let heard: Vec<f32> = echo[10_000..]
                .iter()
                .enumerate()
                .map(|(i, s)| s + if i < 9_000 { 0.0 } else { person[i] })
                .collect();
            let rest = without(&heard, &played, 0..10_000);
            assert_eq!(rest.len(), heard.len());
            let (rest_of_it, all) = (loud(&rest[..9_000]), loud(&echo[10_000..19_000]));
            assert!(rest_of_it < all * 0.2, "late {late}: {rest_of_it} of {all}");
            let off: Vec<f32> = rest[9_000..]
                .iter()
                .zip(&person[9_000..])
                .map(|(a, b)| a - b)
                .collect();
            assert!(
                loud(&off) < loud(&person) * 0.25,
                "{} of {}",
                loud(&off),
                loud(&person)
            );
        }
    }

    #[test]
    fn with_little_to_go_by_nothing_is_taken_away() {
        let sound = voice(1, 4000);
        let unexplained = |heard: &[f32], played: &[f32], length| {
            Room::default().unexplained(heard, played, length)
        };
        assert_eq!(unexplained(&[], &[], 100), 0.0);
        assert_eq!(unexplained(&[0.0; 4000], &sound, 100), 0.0);
        let own = loud(&fewer(&sound[..3000]));
        assert!((unexplained(&sound[..3000], &[], 3000) - own).abs() < 1e-6);
        assert!((unexplained(&sound[..3000], &[0.0; 4000], 3000) - own).abs() < 1e-6);
        assert_eq!(without(&sound, &[], 0..4000), sound);
        assert_eq!(without(&sound, &[0.0; 9000], 0..4000), sound);
    }
}
