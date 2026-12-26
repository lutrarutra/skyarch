//! How often a program is listened to: one that says that something changed all the time isn't read each
//! time, and one that never stops isn't heard for a while.

use std::time::{Duration, Instant};

/// The least time between two readings: an icon may turn, but not faster than this.
const BETWEEN: Duration = Duration::from_millis(250);
/// How many signals in a second are too many, and how long the program isn't heard then.
const NOISE: u32 = 60;
const SECOND: Duration = Duration::from_secs(1);
const QUIET: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub struct Pace {
    /// When it was last read.
    last: Option<Instant>,
    since: Instant,
    heard: u32,
}

impl Pace {
    pub fn new(now: Instant) -> Pace {
        Pace {
            last: None,
            since: now,
            heard: 0,
        }
    }

    /// It is read `now`.
    pub fn read(&mut self, now: Instant) {
        self.last = Some(now);
    }

    /// It said `now` that something changed: when to read it.
    pub fn heard(&mut self, now: Instant) -> Read {
        if now.duration_since(self.since) >= SECOND {
            self.since = now;
            self.heard = 0;
        }
        self.heard += 1;
        if self.heard > NOISE {
            self.heard = 0;
            return Read::Later(now + QUIET);
        }
        Read::At(self.last.map_or(now, |last| (last + BETWEEN).max(now)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Read {
    At(Instant),
    /// It's too noisy: not to be heard until then, and to be read then.
    Later(Instant),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_read_four_times_a_second_at_most() {
        let start = Instant::now();
        let mut pace = Pace::new(start);
        assert_eq!(pace.heard(start), Read::At(start));
        pace.read(start);
        let soon = start + Duration::from_millis(10);
        assert_eq!(pace.heard(soon), Read::At(start + BETWEEN));
        let later = start + Duration::from_secs(5);
        assert_eq!(pace.heard(later), Read::At(later));
    }

    #[test]
    fn one_that_never_stops_is_not_heard_for_a_while() {
        let start = Instant::now();
        let mut pace = Pace::new(start);
        for _ in 0..NOISE {
            assert!(matches!(pace.heard(start), Read::At(_)));
        }
        assert_eq!(pace.heard(start), Read::Later(start + QUIET));
        // Many, but not at once.
        for n in 1..1000 {
            let now = start + Duration::from_millis(n * 50);
            assert!(matches!(pace.heard(now), Read::At(_)), "{n}");
        }
    }
}
