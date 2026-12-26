//! The seat: the desktop, the agent and the audit log, which one thread holds at a time.
//!
//! Several requests run at once, each on its own thread, and they take turns: a request holds the
//! seat while it observes and while it carries out a reply's steps, and lets go of it while it
//! waits for the model or for the person's approval. So requests interleave at turn boundaries, and
//! a reply's steps are split by another request's only at an approval, after which the target is
//! looked at afresh and the rest of the reply isn't done (`card.rs`). Between requests the desktop thread holds it to keep the monitors'
//! frames, and gives it up as soon as a request wants it.

use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::Duration;

use crate::agent::Agent;
use crate::audit::Audit;
use crate::desktop::Desktop;

/// What the seat holds.
#[derive(Debug)]
pub struct Held {
    pub desktop: Desktop,
    pub agent: Agent,
    pub audit: Audit,
}

/// What a seat holds: told which request it serves.
pub trait Serves {
    fn serve(&mut self, request: Option<u32>);
}

impl Serves for Held {
    fn serve(&mut self, request: Option<u32>) {
        self.desktop.serve(request);
    }
}

/// See the module's documentation.
#[derive(Debug)]
pub struct Seat<T: Serves = Held> {
    held: Mutex<T>,
    /// How many threads wait for it.
    wanting: AtomicUsize,
    /// How many times a request took it: a request that let go of it can tell whether another
    /// held it meanwhile.
    taken: AtomicU64,
}

/// The seat, taken: let go of when dropped.
#[derive(Debug)]
pub struct Taken<'a, T: Serves = Held> {
    seat: &'a Seat<T>,
    /// `None` only while let go of in [`Taken::away`].
    guard: Option<MutexGuard<'a, T>>,
    request: Option<u32>,
    /// Whether another request held the seat during the last [`Taken::away`].
    interrupted: bool,
    /// How long it waited for the person's answers in all: their time, not the request's.
    pub waited: Duration,
}

/// See [`Seat::at_end`].
#[derive(Debug)]
pub struct AtEnd<'a, T: Serves = Held> {
    seat: &'a Seat<T>,
    request: u32,
    end: fn(&mut T, u32),
}

impl<T: Serves> Drop for AtEnd<'_, T> {
    fn drop(&mut self) {
        (self.end)(&mut self.seat.take(Some(self.request)), self.request);
    }
}

impl<T: Serves> Seat<T> {
    pub fn new(held: T) -> Seat<T> {
        Seat {
            held: Mutex::new(held),
            wanting: AtomicUsize::new(0),
            taken: AtomicU64::new(0),
        }
    }

    /// Waits for the seat and takes it for `request` (`None`: for no request, as the desktop
    /// thread does), which the desktop then serves: its keys go to that request's window.
    pub fn take(&self, request: Option<u32>) -> Taken<'_, T> {
        Taken {
            seat: self,
            guard: Some(self.lock(request)),
            request,
            interrupted: false,
            waited: Duration::ZERO,
        }
    }

    /// The seat, for no request, if no thread holds it or waits for it now.
    pub fn try_take(&self) -> Option<Taken<'_, T>> {
        if self.wanted() {
            return None;
        }
        let mut guard = match self.held.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => return None,
        };
        guard.serve(None);
        Some(Taken {
            seat: self,
            guard: Some(guard),
            request: None,
            interrupted: false,
            waited: Duration::ZERO,
        })
    }

    /// Whether a thread waits for the seat: the desktop thread then lets go of it.
    pub fn wanted(&self) -> bool {
        self.wanting.load(Ordering::SeqCst) > 0
    }

    /// Runs `end` with the seat taken for `request` when the returned value is dropped: at the
    /// request's end, whether it succeeded, failed or panicked. The request must have let go of
    /// the seat by then.
    pub fn at_end(&self, request: u32, end: fn(&mut T, u32)) -> AtEnd<'_, T> {
        AtEnd {
            seat: self,
            request,
            end,
        }
    }

    fn lock(&self, request: Option<u32>) -> MutexGuard<'_, T> {
        self.wanting.fetch_add(1, Ordering::SeqCst);
        // A thread that panicked while holding it left the desktop as it was: go on with it.
        let mut guard = self.held.lock().unwrap_or_else(|e| e.into_inner());
        self.wanting.fetch_sub(1, Ordering::SeqCst);
        if request.is_some() {
            self.taken.fetch_add(1, Ordering::SeqCst);
        }
        guard.serve(request);
        guard
    }
}

impl<T: Serves> Taken<'_, T> {
    /// Lets go of the seat while `f` runs (a model call, a wait for the person), so other requests
    /// take their turn, and takes it again after.
    pub fn away<R>(&mut self, f: impl FnOnce() -> R) -> R {
        // Counted while it is still held: another request may take it as soon as it is let go of.
        let before = self.seat.taken.load(Ordering::SeqCst);
        if let Some(mut guard) = self.guard.take() {
            guard.serve(None);
        }
        let outcome = f();
        self.guard = Some(self.seat.lock(self.request));
        // Taking it again counts once; more means another request held it meanwhile.
        self.interrupted = self.seat.taken.load(Ordering::SeqCst) > before + 1;
        outcome
    }

    /// Whether another request held the seat during the last [`Taken::away`]: what was observed
    /// before it may have changed.
    pub fn interrupted(&self) -> bool {
        self.interrupted
    }
}

impl<T: Serves> Deref for Taken<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.guard.as_ref().expect("held outside away")
    }
}

impl<T: Serves> DerefMut for Taken<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.guard.as_mut().expect("held outside away")
    }
}

impl<T: Serves> Drop for Taken<'_, T> {
    fn drop(&mut self) {
        if let Some(guard) = &mut self.guard {
            guard.serve(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;

    use super::*;

    /// Records which request it serves, and what each did.
    #[derive(Debug, Default)]
    struct Desk {
        serving: Option<u32>,
        log: Vec<(u32, &'static str)>,
    }

    impl Serves for Desk {
        fn serve(&mut self, request: Option<u32>) {
            self.serving = request;
        }
    }

    #[test]
    fn a_request_lets_go_while_it_thinks_and_another_takes_its_turn() {
        let seat = Arc::new(Seat::new(Desk::default()));
        let mut one = seat.take(Some(1));
        assert_eq!(one.serving, Some(1));
        one.log.push((1, "observed"));
        let other = {
            let seat = seat.clone();
            thread::spawn(move || {
                let mut two = seat.take(Some(2));
                assert_eq!(two.serving, Some(2));
                two.log.push((2, "acted"));
            })
        };
        let reply = one.away(|| {
            // The model thinks; meanwhile the other request has its turn.
            other.join().unwrap();
            "reply"
        });
        assert_eq!(reply, "reply");
        assert!(one.interrupted(), "request 2 held the seat meanwhile");
        assert_eq!(one.serving, Some(1), "served again after taking it back");
        one.log.push((1, "acted"));
        assert_eq!(one.log, [(1, "observed"), (2, "acted"), (1, "acted")]);
        // Alone, nothing comes between.
        one.away(|| thread::sleep(Duration::from_millis(5)));
        assert!(!one.interrupted());
        drop(one);
        assert_eq!(seat.take(None).serving, None);
    }

    #[test]
    fn another_chat_acts_while_an_approval_waits() {
        use crate::approvals::{Answer, Approvals, Asking, Outcome};
        use crate::audit::Peer;
        let approvals = Approvals::new(Arc::default());
        let (shown, card) = std::sync::mpsc::channel();
        approvals.tell(Box::new(move |list| {
            let _ = shown.send(list.first().and_then(|a| a["id"].as_u64()));
        }));
        let seat = Arc::new(Seat::new(Desk::default()));
        let waiting = {
            let (seat, approvals) = (seat.clone(), approvals.clone());
            thread::spawn(move || {
                let mut one = seat.take(Some(1));
                let asking = Asking {
                    tier: 1,
                    action: "Click".into(),
                    request: Some(1),
                    ..Asking::default()
                };
                let ended = one.away(|| approvals.ask(&asking, None, &|| None));
                assert!(one.interrupted(), "so it looks again before it acts");
                assert_eq!(one.serving, Some(1));
                one.log.push((1, "acted"));
                ended.outcome
            })
        };
        let id = card.recv().unwrap().expect("the card is up") as u32;
        // Request 1 has let go of the seat: another chat takes it, and so does a screenshot.
        seat.take(Some(2)).log.push((2, "acted"));
        drop(seat.take(None));
        assert!(!waiting.is_finished());
        let answer = Answer {
            approved: true,
            via: "key".into(),
            for_request: false,
            peer: Peer { pid: 1, exe: None },
        };
        assert!(approvals.decide(id, answer.clone()));
        assert_eq!(waiting.join().unwrap(), Outcome::Answered(answer));
        assert_eq!(seat.take(None).log, [(2, "acted"), (1, "acted")]);
    }

    #[test]
    fn a_third_chat_works_while_two_wait_for_approvals() {
        use crate::approvals::{Answer, Approvals, Asking, Outcome};
        use crate::audit::Peer;
        let approvals = Approvals::new(Arc::default());
        let (shown, cards) = std::sync::mpsc::channel();
        approvals.tell(Box::new(move |list| {
            let ids = list
                .iter()
                .map(|a| (a["request"].as_u64(), a["id"].as_u64()));
            let _ = shown.send(ids.collect::<Vec<_>>());
        }));
        let seat = Arc::new(Seat::new(Desk::default()));
        let waits = |asked: u32| {
            let (seat, approvals) = (seat.clone(), approvals.clone());
            thread::spawn(move || {
                let mut held = seat.take(Some(asked));
                let asking = Asking {
                    tier: 1,
                    action: format!("Click {asked}"),
                    request: Some(asked),
                    ..Asking::default()
                };
                let ended = held.away(|| approvals.ask(&asking, None, &|| None));
                assert_eq!(held.serving, Some(asked));
                assert!(held.interrupted(), "so it looks again before it acts");
                if matches!(&ended.outcome, Outcome::Answered(a) if a.approved) {
                    held.log.push((asked, "acted"));
                }
            })
        };
        let (one, two) = (waits(1), waits(2));
        let both = loop {
            let list = cards.recv().unwrap();
            if list.len() == 2 {
                break list;
            }
        };
        let id = |asked: u64| {
            let card = both.iter().find(|(request, _)| *request == Some(asked));
            card.and_then(|(_, id)| *id).expect("its card is up") as u32
        };
        let works = || seat.take(Some(3)).log.push((3, "acted"));
        works();
        works();
        assert!(!one.is_finished() && !two.is_finished());
        let answer = |approved| Answer {
            approved,
            via: "key".into(),
            for_request: false,
            peer: Peer { pid: 1, exe: None },
        };
        // The later one is answered first, and the other still waits.
        assert!(approvals.decide(id(2), answer(true)));
        two.join().unwrap();
        works();
        assert!(!one.is_finished());
        assert!(approvals.decide(id(1), answer(false)));
        one.join().unwrap();
        let log = [(3, "acted"), (3, "acted"), (2, "acted"), (3, "acted")];
        assert_eq!(seat.take(None).log, log);
    }

    #[test]
    fn a_request_is_served_each_time_it_takes_the_seat() {
        // A harness's tool calls: the seat is let go of between them, and others take it.
        let seat = Seat::new(Desk::default());
        for _ in 0..2 {
            assert_eq!(seat.take(Some(1)).serving, Some(1));
            assert_eq!(seat.take(Some(2)).serving, Some(2));
            assert_eq!(seat.try_take().expect("free").serving, None);
        }
        assert_eq!(seat.take(Some(1)).serving, Some(1));
    }

    #[test]
    fn a_request_ends_however_it_ends() {
        fn request(seat: &Seat<Desk>, asked: u32, how: &str) -> Result<(), String> {
            let _ending = seat.at_end(asked, |desk, asked| {
                assert_eq!(desk.serving, Some(asked));
                desk.log.push((asked, "ended"));
            });
            let mut held = seat.take(Some(asked));
            held.log.push((asked, "acted"));
            match how {
                "fails" => Err("the harness stopped".into()),
                "panics" => panic!("while it holds the seat"),
                _ => Ok(()),
            }
        }
        let seat = Arc::new(Seat::new(Desk::default()));
        assert!(request(&seat, 1, "succeeds").is_ok());
        assert!(request(&seat, 2, "fails").is_err());
        let panicking = seat.clone();
        assert!(
            thread::spawn(move || request(&panicking, 3, "panics"))
                .join()
                .is_err()
        );
        let ended: Vec<u32> = seat
            .take(None)
            .log
            .iter()
            .filter(|(_, what)| *what == "ended")
            .map(|(asked, _)| *asked)
            .collect();
        assert_eq!(ended, [1, 2, 3]);
    }

    #[test]
    fn the_desktop_thread_takes_it_only_when_free() {
        let seat = Seat::new(Desk::default());
        let held = seat.try_take().expect("free");
        assert!(seat.try_take().is_none(), "held");
        drop(held);
        let one = seat.take(Some(1));
        assert!(seat.try_take().is_none(), "a request holds it");
        drop(one);
        assert!(seat.try_take().is_some());
    }
}
