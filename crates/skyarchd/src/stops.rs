//! The stop, for every wait inside a step: [`pause`] instead of a sleep ends as soon as the person stops the request
//! that this thread has the desktop for, or its harness gives the call up. The seat says whose turn it is
//! ([`crate::desktop::Desktop::serve`]), so what waits needs to know nothing of requests.
//!
//! What waits only ends sooner by it: that the step ends as stopped is said by [`crate::audited`].

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::chats::{Chats, Stopped};

/// How long a wait goes on at most after a stop.
pub const LOOK: Duration = Duration::from_millis(50);

#[derive(Default)]
struct Served {
    request: Option<(Arc<Chats>, u32)>,
    gave_up: Option<Arc<AtomicBool>>,
}

thread_local! {
    static SERVED: RefCell<Served> = RefCell::default();
}

/// This thread has the desktop for `request`, or for none.
pub fn serves(request: Option<(Arc<Chats>, u32)>) {
    let served = Served {
        request,
        gave_up: None,
    };
    SERVED.with(|s| *s.borrow_mut() = served);
}

/// What it does from here on is for a harness that says with `gave_up` when it no longer waits.
pub fn carries_out(gave_up: &Arc<AtomicBool>) {
    SERVED.with(|s| s.borrow_mut().gave_up = Some(gave_up.clone()));
}

/// Whether what this thread does is to stop.
pub fn stopped() -> bool {
    over().is_err()
}

/// Refuses to go on with a step that has begun, where it is to stop, and says who wants that.
pub fn over() -> Result<(), Stopped> {
    SERVED.with(|served| {
        let served = served.borrow();
        let gave_up = served.gave_up.as_ref();
        let gave_up = gave_up.is_some_and(|gave_up| gave_up.load(Ordering::SeqCst));
        let stopping =
            (served.request.as_ref()).is_some_and(|(chats, asked)| chats.stopping(*asked));
        Stopped::over(stopping, gave_up, true)
    })
}

/// Sleeps for `time`, unless that is stopped: whether to go on.
pub fn pause(time: Duration) -> bool {
    let until = Instant::now() + time;
    loop {
        if stopped() {
            return false;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        thread::sleep(left.min(LOOK));
    }
}

/// The same between two looks of a wait that ends at `deadline`.
pub fn pause_before(deadline: Instant, time: Duration) -> bool {
    Instant::now() < deadline && pause(time)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_ends_with_the_stop() {
        let chats = Arc::new(Chats::default());
        chats.begin(1, None, (1, "1"), "open settings");
        serves(Some((chats.clone(), 1)));
        assert!(pause(Duration::from_millis(1)));
        let began = Instant::now();
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(60));
                assert!(chats.stop(1));
            });
            assert!(!pause(Duration::from_secs(20)));
        });
        assert!(began.elapsed() < Duration::from_secs(5));
        assert!(!pause_before(
            Instant::now() + Duration::from_secs(20),
            LOOK
        ));
        // Another's turn isn't stopped by it, nor is one without a request.
        serves(None);
        assert!(pause(Duration::from_millis(1)));
    }

    #[test]
    fn a_wait_ends_as_the_harness_gives_up() {
        serves(None);
        let gave_up = Arc::new(AtomicBool::new(false));
        carries_out(&gave_up);
        assert!(pause(Duration::from_millis(1)));
        gave_up.store(true, Ordering::SeqCst);
        assert!(!pause(Duration::from_secs(20)));
        serves(None);
        assert!(!stopped());
    }
}
