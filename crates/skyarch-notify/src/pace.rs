//! How many may come: a program that sends without end is refused, and so are many programs that do it together.

use std::collections::HashMap;
use std::time::Instant;

/// So many at once from one program and from all, and so many more each second.
const EACH: (f64, f64) = (30.0, 4.0);
const ALL: (f64, f64) = (90.0, 12.0);
/// How many programs are remembered.
const REMEMBERED: usize = 256;

#[derive(Debug, Clone, Copy)]
struct Left {
    left: f64,
    since: Instant,
}

impl Left {
    fn new((most, _): (f64, f64), now: Instant) -> Left {
        Left {
            left: most,
            since: now,
        }
    }

    fn filled(mut self, (most, more): (f64, f64), now: Instant) -> Left {
        let time = now.saturating_duration_since(self.since).as_secs_f64();
        self.left = most.min(self.left + time * more);
        self.since = now;
        self
    }
}

#[derive(Debug)]
pub struct Pace {
    all: Left,
    each: HashMap<String, Left>,
}

impl Pace {
    pub fn new(now: Instant) -> Pace {
        Pace {
            all: Left::new(ALL, now),
            each: HashMap::new(),
        }
    }

    /// Whether one more from `sender` may come now.
    pub fn takes(&mut self, sender: &str, now: Instant) -> bool {
        self.all = self.all.filled(ALL, now);
        let its = self.each.get(sender).copied();
        let mut its = its.unwrap_or(Left::new(EACH, now)).filled(EACH, now);
        let takes = its.left >= 1.0 && self.all.left >= 1.0;
        if takes {
            its.left -= 1.0;
            self.all.left -= 1.0;
        }
        if self.each.len() >= REMEMBERED {
            // Those that could send all they may again are as if they never had.
            self.each
                .retain(|_, left| left.filled(EACH, now).left < EACH.0);
        }
        if self.each.len() < REMEMBERED || self.each.contains_key(sender) {
            self.each.insert(sender.to_owned(), its);
        }
        takes
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn one_that_never_ends_is_refused_and_others_are_not() {
        let now = Instant::now();
        let mut pace = Pace::new(now);
        let taken = (0..1000).filter(|_| pace.takes(":1.1", now)).count();
        assert_eq!(taken, 30);
        assert!(pace.takes(":1.2", now));
        let later = now + Duration::from_secs(1);
        assert_eq!((0..10).filter(|_| pace.takes(":1.1", later)).count(), 4);
        // Each from a program of its own, as a script does it.
        let mut all = |i: u32| pace.takes(&format!(":2.{i}"), later);
        assert!((0..1000).filter(|i| all(*i)).count() < 90);
    }
}
