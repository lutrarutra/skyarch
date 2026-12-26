//! The lesson on approvals and the kill switch, in four steps: say no to a practice card, say yes
//! to one, stop the agent, start it again.
//!
//! A stop is the lesson's only while it asks for one and the person is at the window that does. Any other
//! is a real one, and nothing here undoes it: the agent stays off until the person starts it.
//!
//! The lesson never asks for a key while a real approval could take it: with one waiting, it says
//! to answer that first.

use std::time::Duration;

/// Where the person is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Step {
    /// Super + N on a practice card.
    #[default]
    Deny,
    /// Super + Y on another.
    Approve,
    /// Super + Ctrl + Backspace.
    Stop,
    /// The agent is stopped: start it again.
    Start,
    Learned,
}

/// How a practice card ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Approved,
    Denied,
    /// Nobody answered it in time.
    Over,
}

impl Answer {
    /// As `Practised` of `ai.skyarch.Agent1` has it.
    pub fn parse(answer: &str) -> Answer {
        match answer {
            "approved" => Answer::Approved,
            "denied" => Answer::Denied,
            _ => Answer::Over,
        }
    }
}

/// How it is with the daemon's unit (systemd's `ActiveState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Service {
    /// Or it is starting or stopping.
    Running,
    /// By the kill switch, or by hand.
    #[default]
    Stopped,
    /// It ended by itself: nobody stopped it, and systemd starts it again.
    Failed,
}

/// What the lesson depends on besides the person.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Around {
    /// The daemon is on the bus.
    pub agent: bool,
    /// Its unit.
    pub service: Service,
    /// Real approvals wait.
    pub approvals: bool,
    /// The daemon downloads or installs something, which the kill switch would stop too.
    pub busy: bool,
    /// The agent carries out a request.
    pub working: bool,
}

/// What is in the way of the lesson.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Obstacle {
    /// The agent isn't running, and it wasn't the lesson that stopped it.
    NoAgent,
    /// A real approval waits: it comes first.
    Approval,
    /// Downloads or installs run.
    Busy,
    /// A request runs, when the person is to stop the agent: it could be that they want to stop.
    Working,
}

/// The practice card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Card {
    #[default]
    None,
    /// Asked of the daemon.
    Asked,
    /// With its number.
    Shown(u32),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lesson {
    step: Step,
    card: Card,
    around: Around,
    /// The agent had nothing to do when it was last seen running. What it was at is forgotten with
    /// it, before systemd says that it has stopped.
    idle: bool,
    /// The person did the other thing, or nothing: why the same is asked again.
    again: Option<Answer>,
    /// An answer told before the daemon had said which card is ours.
    early: Option<(u32, Answer)>,
}

impl Around {
    fn is_running(&self) -> bool {
        self.agent && self.has_unit()
    }

    fn has_unit(&self) -> bool {
        self.service == Service::Running
    }

    fn is_idle(&self) -> bool {
        !self.busy && !self.working
    }
}

impl Lesson {
    pub fn new(around: Around) -> Lesson {
        Lesson {
            idle: around.is_idle(),
            around,
            ..Lesson::default()
        }
    }

    pub fn step(&self) -> Step {
        self.step
    }

    /// Why the same is asked again.
    pub fn again(&self) -> Option<Answer> {
        self.again
    }

    /// What has to be out of the way first.
    pub fn obstacle(&self) -> Option<Obstacle> {
        let running = self.around.is_running();
        match self.step {
            Step::Deny | Step::Approve if !running => Some(Obstacle::NoAgent),
            Step::Deny | Step::Approve if self.around.approvals => Some(Obstacle::Approval),
            // Stopping ends these. Said from the first step on, so that nobody gets half way.
            Step::Stop if !self.around.has_unit() => Some(Obstacle::NoAgent),
            Step::Deny | Step::Approve | Step::Stop if self.around.busy => Some(Obstacle::Busy),
            Step::Stop if self.around.working => Some(Obstacle::Working),
            _ => None,
        }
    }

    /// Whether to ask the daemon for a practice card now; it is taken as asked for. `seen` is
    /// whether the person is on the page: no card comes up over something else.
    pub fn wants_card(&mut self, seen: bool) -> bool {
        let wants = seen
            && matches!(self.step, Step::Deny | Step::Approve)
            && self.card == Card::None
            && self.obstacle().is_none();
        if wants {
            self.card = Card::Asked;
        }
        wants
    }

    /// The daemon showed the card with this number; None if it couldn't, or if the card was taken
    /// away at once because the page was left. Has to be told either way: until then no other is asked
    /// for.
    pub fn card_asked(&mut self, shown: Option<u32>) {
        let early = self.early.take();
        if self.card != Card::Asked {
            return;
        }
        self.card = shown.map_or(Card::None, Card::Shown);
        if let Some((id, answer)) = early {
            self.answered(id, answer);
        }
    }

    /// The number of the card that is up.
    pub fn card(&self) -> Option<u32> {
        match self.card {
            Card::Shown(id) => Some(id),
            Card::None | Card::Asked => None,
        }
    }

    /// Whether the card is up, so that the person can be told which keys to press.
    pub fn card_is_up(&self) -> bool {
        self.card().is_some() && self.obstacle().is_none()
    }

    /// The practice card `id` ended. Only the lesson's own counts.
    pub fn answered(&mut self, id: u32, answer: Answer) {
        match self.card {
            Card::Asked => {
                self.early = Some((id, answer));
                return;
            }
            Card::Shown(ours) if ours == id => {}
            Card::Shown(_) | Card::None => return,
        }
        self.card = Card::None;
        let next = match (self.step, answer) {
            (Step::Deny, Answer::Denied) => Some(Step::Approve),
            (Step::Approve, Answer::Approved) => Some(Step::Stop),
            _ => None,
        };
        self.again = if next.is_some() { None } else { Some(answer) };
        self.step = next.unwrap_or(self.step);
    }

    /// Takes in how things are around it. `here` is whether the person is on the page now, with the
    /// keyboard in its window.
    pub fn show(&mut self, around: Around, here: bool) {
        // Its unit has ended. By the keys it counts, if they were pressed for the lesson; not if the
        // daemon has crashed.
        let ended = self.around.has_unit() && !around.has_unit();
        let stopped = ended && around.service == Service::Stopped;
        self.step = match self.step {
            Step::Stop if stopped && here && self.idle => Step::Start,
            // Once more, before the daemon was there again: not what the lesson asked for.
            Step::Start if ended => Step::Stop,
            step => step,
        };
        if around.is_running() {
            self.idle = around.is_idle();
        }
        if self.step == Step::Start && around.is_running() {
            self.step = Step::Learned;
        }
        // A card goes with the daemon.
        if !around.agent {
            self.card = Card::None;
        }
        self.around = around;
    }
}

/// How long after a practice card a real one takes no answer: the person may be pressing the keys for
/// the one before.
pub const MISTAKABLE: Duration = Duration::from_secs(2);

/// Whether a real card that comes up now could be taken for practice, `practised` being how long ago
/// a practice card was last on the screen.
pub fn is_mistakable(practised: Option<Duration>) -> bool {
    practised.is_some_and(|ago| ago < MISTAKABLE)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUNNING: Around = Around {
        agent: true,
        service: Service::Running,
        approvals: false,
        busy: false,
        working: false,
    };
    const STOPPED: Around = Around {
        agent: false,
        service: Service::Stopped,
        ..RUNNING
    };

    /// Brings a card up and answers it.
    fn practise(lesson: &mut Lesson, answer: Answer) {
        assert!(lesson.wants_card(true));
        assert!(!lesson.wants_card(true), "one at a time");
        lesson.card_asked(Some(7));
        assert!(lesson.card_is_up());
        lesson.answered(7, answer);
        assert!(!lesson.card_is_up());
    }

    #[test]
    fn only_the_lessons_own_card_counts() {
        let mut lesson = Lesson::new(RUNNING);
        assert!(lesson.wants_card(true));
        // Told before the daemon's reply, by its own card and by another.
        lesson.answered(8, Answer::Denied);
        lesson.card_asked(Some(7));
        assert_eq!((lesson.step(), lesson.card()), (Step::Deny, Some(7)));
        lesson.answered(8, Answer::Denied);
        assert_eq!(lesson.step(), Step::Deny);
        lesson.answered(7, Answer::Denied);
        assert_eq!((lesson.step(), lesson.card()), (Step::Approve, None));
        assert!(lesson.wants_card(true));
        lesson.answered(9, Answer::Approved);
        lesson.card_asked(Some(9));
        assert_eq!(lesson.step(), Step::Stop);
    }

    #[test]
    fn a_page_left_before_its_card_came_asks_for_another() {
        let mut lesson = Lesson::new(RUNNING);
        assert!(lesson.wants_card(true));
        // Taken away again: its end can be told before or after.
        lesson.answered(7, Answer::Over);
        lesson.card_asked(None);
        lesson.answered(7, Answer::Over);
        assert_eq!((lesson.card(), lesson.again()), (None, None));
        practise(&mut lesson, Answer::Denied);
        assert_eq!(lesson.step(), Step::Approve);
    }

    #[test]
    fn a_real_card_right_after_practice_could_be_mistaken_for_it() {
        assert!(!is_mistakable(None));
        assert!(is_mistakable(Some(Duration::ZERO)));
        assert!(!is_mistakable(Some(MISTAKABLE)));
    }

    #[test]
    fn it_goes_through_no_yes_stop_and_start() {
        let mut lesson = Lesson::new(RUNNING);
        practise(&mut lesson, Answer::Denied);
        assert_eq!(lesson.step(), Step::Approve);
        practise(&mut lesson, Answer::Approved);
        assert_eq!(lesson.step(), Step::Stop);
        assert!(!lesson.wants_card(true));
        // The name goes from the bus a moment before the unit has stopped.
        let leaving = Around {
            agent: false,
            ..RUNNING
        };
        lesson.show(leaving.clone(), true);
        assert_eq!(lesson.step(), Step::Stop);
        lesson.show(STOPPED, true);
        assert_eq!(lesson.step(), Step::Start);
        // The unit runs before the daemon answers.
        lesson.show(leaving, true);
        assert_eq!(lesson.step(), Step::Start);
        lesson.show(RUNNING, true);
        assert_eq!(lesson.step(), Step::Learned);
    }

    /// The person was told to stop the agent.
    fn at_stop() -> Lesson {
        let mut lesson = Lesson::new(RUNNING);
        practise(&mut lesson, Answer::Denied);
        practise(&mut lesson, Answer::Approved);
        assert_eq!((lesson.step(), lesson.obstacle()), (Step::Stop, None));
        lesson
    }

    /// The daemon goes from the bus, and what it was at with it; then its unit has stopped.
    fn stop(lesson: &mut Lesson, here: bool) {
        let leaving = Around {
            agent: false,
            ..RUNNING
        };
        lesson.show(leaving, here);
        lesson.show(STOPPED, here);
    }

    /// A stop that wasn't the lesson's: it says that the agent is off, and once the person has started
    /// it, asks for one again.
    fn is_a_real_stop(mut lesson: Lesson) {
        assert_eq!(lesson.step(), Step::Stop, "nothing for the lesson to undo");
        assert_eq!(lesson.obstacle(), Some(Obstacle::NoAgent));
        // Back on the page, it still isn't.
        lesson.show(STOPPED, true);
        assert_eq!(lesson.step(), Step::Stop);
        lesson.show(RUNNING, true);
        assert_eq!((lesson.step(), lesson.obstacle()), (Step::Stop, None));
        stop(&mut lesson, true);
        assert_eq!(lesson.step(), Step::Start);
    }

    #[test]
    fn a_stop_off_the_page_is_a_real_one() {
        let mut lesson = at_stop();
        stop(&mut lesson, false);
        is_a_real_stop(lesson);
    }

    #[test]
    fn a_crash_is_no_stop() {
        let crashed = Around {
            service: Service::Failed,
            ..STOPPED
        };
        let mut lesson = at_stop();
        lesson.show(crashed.clone(), true);
        assert_eq!(lesson.obstacle(), Some(Obstacle::NoAgent));
        is_a_real_stop(lesson);
        // Nor does it end the lesson's own, once the agent was started again.
        let mut lesson = at_stop();
        stop(&mut lesson, true);
        let coming = Around {
            agent: false,
            ..RUNNING
        };
        lesson.show(coming, true);
        lesson.show(crashed, true);
        is_a_real_stop(lesson);
    }

    #[test]
    fn a_stop_while_it_starts_again_is_a_real_one() {
        let mut lesson = at_stop();
        stop(&mut lesson, true);
        assert_eq!(lesson.step(), Step::Start);
        let coming = Around {
            agent: false,
            ..RUNNING
        };
        lesson.show(coming, true);
        assert_eq!(lesson.step(), Step::Start);
        lesson.show(STOPPED, true);
        is_a_real_stop(lesson);
    }

    #[test]
    fn a_stop_while_something_is_downloaded_is_a_real_one() {
        let mut lesson = at_stop();
        let busy = Around {
            busy: true,
            ..RUNNING
        };
        lesson.show(busy, true);
        assert_eq!(lesson.obstacle(), Some(Obstacle::Busy));
        stop(&mut lesson, true);
        is_a_real_stop(lesson);
    }

    #[test]
    fn a_stop_while_the_agent_works_is_a_real_one() {
        let mut lesson = at_stop();
        let working = Around {
            working: true,
            ..RUNNING
        };
        lesson.show(working.clone(), true);
        assert_eq!(lesson.obstacle(), Some(Obstacle::Working));
        stop(&mut lesson, true);
        is_a_real_stop(lesson);
        // It has ended before the stop: the lesson's.
        let mut lesson = at_stop();
        lesson.show(working.clone(), true);
        lesson.show(RUNNING, true);
        stop(&mut lesson, true);
        assert_eq!(lesson.step(), Step::Start);
        // Opened while it works.
        let mut lesson = Lesson::new(working);
        practise(&mut lesson, Answer::Denied);
        practise(&mut lesson, Answer::Approved);
        stop(&mut lesson, true);
        is_a_real_stop(lesson);
    }

    #[test]
    fn the_other_answer_asks_again() {
        let mut lesson = Lesson::new(RUNNING);
        practise(&mut lesson, Answer::Approved);
        assert_eq!(lesson.step(), Step::Deny);
        assert_eq!(lesson.again(), Some(Answer::Approved));
        practise(&mut lesson, Answer::Over);
        assert_eq!(lesson.again(), Some(Answer::Over));
        practise(&mut lesson, Answer::Denied);
        assert_eq!((lesson.step(), lesson.again()), (Step::Approve, None));
    }

    #[test]
    fn no_key_is_asked_for_while_a_real_approval_could_take_it() {
        let asking = Around {
            approvals: true,
            ..RUNNING
        };
        let mut lesson = Lesson::new(RUNNING);
        assert!(lesson.wants_card(true));
        lesson.card_asked(Some(7));
        lesson.show(asking.clone(), true);
        assert!(!lesson.card_is_up());
        assert_eq!(lesson.obstacle(), Some(Obstacle::Approval));
        lesson.show(RUNNING, true);
        assert!(lesson.card_is_up(), "the practice card is still there");
        // Nor is a card brought up beside one.
        lesson.answered(7, Answer::Denied);
        lesson.show(asking, true);
        assert!(!lesson.wants_card(true));
    }

    #[test]
    fn downloads_come_before_the_kill_switch() {
        let busy = Around {
            busy: true,
            ..RUNNING
        };
        let mut lesson = Lesson::new(busy.clone());
        assert_eq!(lesson.obstacle(), Some(Obstacle::Busy));
        assert!(!lesson.wants_card(true));
        lesson.show(RUNNING, true);
        practise(&mut lesson, Answer::Denied);
        practise(&mut lesson, Answer::Approved);
        lesson.show(busy, true);
        assert_eq!(lesson.obstacle(), Some(Obstacle::Busy));
    }

    #[test]
    fn stopping_the_agent_too_early_isnt_the_lesson() {
        let mut lesson = Lesson::new(RUNNING);
        assert!(lesson.wants_card(true));
        lesson.card_asked(Some(7));
        lesson.show(STOPPED, true);
        assert_eq!(lesson.step(), Step::Deny);
        assert_eq!(lesson.obstacle(), Some(Obstacle::NoAgent));
        lesson.show(RUNNING, true);
        assert!(lesson.wants_card(true), "the card went with the daemon");
        // It couldn't be shown: asked again.
        lesson.card_asked(None);
        assert!(lesson.wants_card(true));
        assert!(!Lesson::new(RUNNING).wants_card(false), "nobody looks");
    }
}
