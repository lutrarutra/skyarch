//! Super+Y means two things on the live medium: it approves what the agent waits with, and, held,
//! it has a disk erased. One press must never do both. So no approval is shown or answered while
//! the installer waits for the keys, nor right after; it comes back unanswered then.
//!
//! Any program of the person's can have the installer wait, and must not keep approvals away with
//! that. For the shell's own window they always make room: the person has just pressed its button.
//! For another program they do once, and then not again before they were free for a while. What it
//! asks for in that time is cancelled, at once and so before a key counts for it, since the
//! approvals stay and the keys are theirs.

use std::time::Duration;

use crate::install1::{State, Status};

/// How long approvals stay away after the installer stopped waiting for the keys: someone who
/// presses them a moment too late means the disk.
pub const AFTER: Duration = Duration::from_secs(3);

/// How long approvals have to have been free before another program's install takes the keys again.
const REST: Duration = Duration::from_secs(30);

/// How much longer than it said the installer may be waiting: its time begins a second late, and its
/// word takes a moment.
const MARGIN: Duration = Duration::from_secs(5);
/// The longest it is believed to wait, whatever it says.
const LONGEST: Duration = Duration::from_secs(60);

/// What the installer waits for the keys for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Wait {
    /// Who asked for it, as the bus names them: another name is another wait, also when the end of
    /// the one before wasn't seen.
    by: String,
    /// The shell's own window.
    ours: bool,
    /// When it was first heard of.
    since: Duration,
    /// It came too soon after the last one: the approvals stay.
    refused: bool,
    /// [`Keys::is_news`] has told that it is sent away.
    told: bool,
}

/// Whose the keys are. Times are since the machine started.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Keys {
    wait: Option<Wait>,
    /// Approvals stay away until then, whatever the installer goes on saying: one that hangs doesn't
    /// keep them for good. None while they never had to.
    until: Option<Duration>,
}

impl Keys {
    /// Takes in how the install stands `now`, and whether this shell asked for it; None when the
    /// service couldn't be asked, which changes nothing.
    pub fn told(&mut self, status: Option<&Status>, ours: bool, now: Duration) {
        let Some(status) = status else { return };
        if status.state != State::Confirm {
            self.end(now);
            return;
        }
        // It says for whom and how long within a moment. No key counts for it before.
        let Some(confirm) = &status.confirm else {
            return;
        };
        if self.wait.as_ref().is_none_or(|wait| wait.by != confirm.by) {
            self.end(now);
            let rested = self.until.is_none_or(|until| now >= until + REST);
            self.wait = Some(Wait {
                by: confirm.by.clone(),
                ours,
                since: now,
                refused: !ours && !rested,
                told: false,
            });
        }
        if let Some(wait) = self.wait.as_ref().filter(|wait| !wait.refused) {
            let patience = Duration::from_secs(confirm.seconds).min(LONGEST);
            self.until = Some(wait.since + patience + MARGIN);
        }
    }

    fn end(&mut self, now: Duration) {
        let ended = self.wait.take().is_some_and(|wait| !wait.refused);
        if ended && !self.are_free(now) {
            self.until = Some(now + AFTER);
        }
    }

    /// Whether the install that waits has to be cancelled: another program's, while approvals may
    /// show. The keys would answer both.
    pub fn has_to_go(&self, now: Duration) -> bool {
        self.wait.as_ref().is_some_and(|wait| !wait.ours) && self.are_free(now)
    }

    /// Whether this is the first time it is asked about this wait. It has to go for as long as it is
    /// there, and every change of the installer says again that it is.
    pub fn is_news(&mut self) -> bool {
        let told = self.wait.as_mut().map(|wait| &mut wait.told);
        told.is_some_and(|told| !std::mem::replace(told, true))
    }

    /// Whether approvals may show `now`.
    pub fn are_free(&self, now: Duration) -> bool {
        self.free_in(now).is_zero()
    }

    /// When to look again, if nothing is told before; zero when they may show.
    pub fn free_in(&self, now: Duration) -> Duration {
        self.until.unwrap_or_default().saturating_sub(now)
    }

    /// Whether a key `pressed` then may answer an approval. Keys that are held send no second
    /// press, so what counts is when they went down: those held for the installer, however long
    /// past its end, answer nothing until they were let go and pressed again.
    pub fn may_answer(&self, pressed: Duration) -> bool {
        self.are_free(pressed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install1::Confirm;

    fn at(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    /// The installer waits for the keys, for whoever has this name on the bus.
    fn waits(by: &str, seconds: u64) -> Status {
        Status {
            state: State::Confirm,
            confirm: Some(Confirm {
                by: by.into(),
                seconds,
                ..Confirm::default()
            }),
            ..Status::default()
        }
    }

    /// For the shell's own window, or for another program.
    fn ask(keys: &mut Keys, by: &str, now: u64) {
        keys.told(Some(&waits(by, 30)), by.starts_with("ours"), at(now));
    }

    fn end(keys: &mut Keys, state: State, now: u64) {
        let status = Status {
            state,
            ..Status::default()
        };
        keys.told(Some(&status), false, at(now));
    }

    #[test]
    fn keys_held_for_the_installer_answer_no_approval() {
        for by in ["ours", "another"] {
            let mut keys = Keys::default();
            assert!(keys.are_free(at(100)) && keys.may_answer(at(100)));
            ask(&mut keys, by, 110);
            // Neither the press that is held, nor any other meanwhile, nor one still on its way.
            for pressed in [109, 110, 115, 139] {
                assert!(!keys.may_answer(at(pressed)));
            }
            assert!(!keys.are_free(at(139)) && !keys.has_to_go(at(139)));
            assert_eq!(keys.free_in(at(139)), at(6));
            // Held past the end: that press was made before it, however late it is looked at.
            end(&mut keys, State::Installing, 140);
            assert!(!keys.may_answer(at(138)));
            // One pressed again just after may still be meant for the disk.
            assert!(!keys.may_answer(at(141)) && !keys.are_free(at(141)));
            assert_eq!(keys.free_in(at(141)), at(2));
            // Then they are the approvals' again, for a new press.
            assert!(keys.are_free(at(143)) && keys.may_answer(at(143)));
            assert_eq!(keys.free_in(at(150)), at(0));
            // What was confirmed isn't cancelled.
            assert!(!keys.has_to_go(at(200)));
        }
    }

    #[test]
    fn it_ends_with_time_run_out_cancelling_or_failing() {
        for state in [State::Ready, State::Failed, State::Done] {
            let mut keys = Keys::default();
            ask(&mut keys, "ours", 10);
            // Not being able to ask is no end.
            keys.told(None, false, at(20));
            assert!(!keys.are_free(at(40)));
            end(&mut keys, state, 40);
            // Told again, as every change is: the wait isn't longer for it.
            end(&mut keys, state, 42);
            assert!(!keys.are_free(at(42)) && keys.are_free(at(43)));
        }
    }

    #[test]
    fn a_service_that_hangs_keeps_approvals_away_no_longer_than_it_said() {
        let mut keys = Keys::default();
        // Before it has said for whom and how long.
        let nothing_yet = Status {
            state: State::Confirm,
            ..Status::default()
        };
        keys.told(Some(&nothing_yet), false, at(100));
        assert!(keys.are_free(at(100)) && !keys.has_to_go(at(100)));
        ask(&mut keys, "ours", 100);
        // It may take a second longer than it says.
        assert!(!keys.are_free(at(100 + 31)));
        // Keys let go and pressed don't begin it anew.
        ask(&mut keys, "ours", 125);
        assert!(keys.are_free(at(135)) && keys.may_answer(at(135)));
        ask(&mut keys, "ours", 140);
        assert!(keys.are_free(at(140)));
        // Nor does its end, once the approvals are back.
        end(&mut keys, State::Failed, 150);
        assert!(keys.are_free(at(150)));
        // Nor is it believed without limit.
        keys.told(Some(&waits("ours 2", u64::MAX)), true, at(200));
        assert_eq!(keys.free_in(at(200)), LONGEST + MARGIN);
    }

    #[test]
    fn other_programs_cant_keep_approvals_away_by_asking_again() {
        let mut keys = Keys::default();
        ask(&mut keys, ":1.5", 100);
        assert!(!keys.are_free(at(100)));
        end(&mut keys, State::Ready, 131);
        // Free from 134 on. Whoever asks next, by the same connection or another, is sent away.
        for (now, by) in [(132, ":1.5"), (134, ":1.6"), (150, ":1.5"), (163, ":1.7")] {
            ask(&mut keys, by, now);
            let from = now.max(134);
            assert!(
                keys.are_free(at(from)) && keys.may_answer(at(from)),
                "{now}"
            );
            assert!(keys.has_to_go(at(from)), "{now}");
            end(&mut keys, State::Ready, now);
            assert!(keys.are_free(at(from)), "being sent away hides nothing");
        }
        ask(&mut keys, ":1.5", 164);
        assert!(!keys.are_free(at(164)) && !keys.has_to_go(at(164)));

        // One right after the other, the end between them not seen.
        ask(&mut keys, ":1.8", 170);
        assert!(keys.are_free(at(173)) && keys.has_to_go(at(173)));
        // By the same connection that can't be told apart: it goes when the time of the first is up.
        let mut keys = Keys::default();
        ask(&mut keys, ":1.5", 100);
        ask(&mut keys, ":1.5", 129);
        assert!(!keys.has_to_go(at(134)));
        assert!(keys.are_free(at(135)) && keys.has_to_go(at(135)));
    }

    #[test]
    fn sending_one_away_is_news_once() {
        let mut keys = Keys::default();
        assert!(!keys.is_news());
        ask(&mut keys, ":1.5", 100);
        end(&mut keys, State::Ready, 110);
        ask(&mut keys, ":1.6", 114);
        assert!(keys.has_to_go(at(114)) && keys.is_news());
        for _ in 0..4 {
            ask(&mut keys, ":1.6", 114);
            assert!(keys.has_to_go(at(114)) && !keys.is_news());
        }
        end(&mut keys, State::Ready, 114);
        ask(&mut keys, ":1.6", 115);
        assert!(keys.has_to_go(at(115)) && keys.is_news());
    }

    #[test]
    fn the_person_can_cancel_and_begin_again_at_once() {
        let mut keys = Keys::default();
        ask(&mut keys, "ours 1", 100);
        end(&mut keys, State::Ready, 110);
        ask(&mut keys, "ours 2", 111);
        assert!(!keys.has_to_go(at(111)) && !keys.may_answer(at(111)));
        assert_eq!(keys.free_in(at(111)), at(35));
        // Also right after another program's, whose end wasn't seen.
        let mut keys = Keys::default();
        ask(&mut keys, ":1.5", 100);
        ask(&mut keys, "ours 3", 105);
        assert!(!keys.has_to_go(at(139)) && !keys.are_free(at(139)));
        // A key never counts for both: ours is never cancelled, so the approvals make room.
        end(&mut keys, State::Installing, 139);
        assert!(!keys.has_to_go(at(200)));
    }

    #[test]
    fn an_install_that_never_asked_keeps_nothing_back() {
        let mut keys = Keys::default();
        for state in [State::Ready, State::Installing, State::Done] {
            end(&mut keys, state, 50);
            assert!(keys.are_free(at(50)));
        }
    }
}
