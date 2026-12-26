//! The requests that wait, and the one the person is asked now.

use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;

use crate::agent::{Ask, News, Reply};
use crate::helper::{Said, Talk};
use crate::{Places, Request, Secret};

/// How many times a password may be wrong before the request has failed, as polkit's own agents
/// have it. PAM keeps its own count besides, and may lock the account for a while (`faillock`).
const TRIES: u32 = 3;

/// What the person has to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Type their password. Nothing is started until they do: some systems let anybody in who asks,
    /// and a request must not go through with nobody there.
    Password,
    /// Wait: it is being checked.
    Checking,
    /// Answer what PAM asks besides, as a code; `hidden` when it mustn't be shown.
    Question { text: String, hidden: bool },
}

/// Something to tell the person beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub text: String,
    /// Something went wrong.
    pub wrong: bool,
}

/// What a talk with the helper said, on its way to the [`Desk`].
#[derive(Debug)]
pub struct Told {
    talk: u64,
    said: Said,
}

/// How the last request ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The password was right.
    Done,
    /// It was wrong too often.
    Failed,
    /// The person didn't want it.
    Dismissed,
    /// The program, or polkit, gave up.
    Withdrawn,
}

/// What to show.
#[derive(Debug)]
pub struct View<'a> {
    /// Tells this request from any other.
    pub id: u64,
    pub request: &'a Request,
    pub step: &'a Step,
    pub notes: &'a [Note],
    /// How many more wait.
    pub more: usize,
}

/// See the module's documentation.
pub struct Desk {
    places: Places,
    tell: Arc<dyn Fn(Told) + Send + Sync>,
    /// The first is the one shown.
    waiting: VecDeque<Ask>,
    step: Step,
    notes: Vec<Note>,
    wrong: u32,
    talk: Option<Talk>,
    /// Counts the talks: what an earlier one still says is dropped.
    talks: u64,
    last: End,
}

impl fmt::Debug for Desk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Desk")
            .field("waiting", &self.waiting)
            .field("step", &self.step)
            .finish_non_exhaustive()
    }
}

impl Desk {
    /// `tell` brings what the helper says back to [`Desk::told`], from another thread.
    pub fn new(places: Places, tell: impl Fn(Told) + Send + Sync + 'static) -> Desk {
        Desk {
            places,
            tell: Arc::new(tell),
            waiting: VecDeque::new(),
            step: Step::Password,
            notes: Vec::new(),
            wrong: 0,
            talk: None,
            talks: 0,
            last: End::Dismissed,
        }
    }

    /// How the request before ended, when none is left.
    pub fn last(&self) -> End {
        self.last
    }

    pub fn view(&self) -> Option<View<'_>> {
        let first = self.waiting.front()?;
        Some(View {
            id: first.id,
            request: &first.request,
            step: &self.step,
            notes: &self.notes,
            more: self.waiting.len() - 1,
        })
    }

    /// polkit asks something, or no longer does.
    pub fn news(&mut self, news: News) {
        let shown = self.waiting.front().map(|ask| ask.id);
        match news {
            News::Asked(ask) => self.waiting.push_back(*ask),
            // Unanswered, each says so to polkit when it is dropped.
            News::Withdrawn(id) => self.waiting.retain(|ask| ask.id != id),
            News::Gone => self.waiting.clear(),
        }
        if self.waiting.front().map(|ask| ask.id) != shown {
            self.last = End::Withdrawn;
            self.begin();
        }
    }

    /// The person typed `secret`.
    pub fn answer(&mut self, secret: Secret) {
        let Some(ask) = self.waiting.front() else {
            return;
        };
        match (&self.step, &self.talk) {
            (Step::Password, _) => {
                self.talks += 1;
                let (talk, tell) = (self.talks, self.tell.clone());
                let person = &ask.request.person.name;
                let started = Talk::start(
                    &self.places,
                    person,
                    &ask.request.cookie,
                    secret,
                    move |said| tell(Told { talk, said }),
                );
                self.talk = Some(started);
            }
            (Step::Question { .. }, Some(talk)) => talk.answer(secret),
            _ => return,
        }
        self.notes.clear();
        self.step = Step::Checking;
    }

    /// The helper said something.
    pub fn told(&mut self, Told { talk, said }: Told) {
        if talk != self.talks || self.talk.is_none() {
            return;
        }
        match said {
            Said::Prompt { text, hidden } => {
                self.step = Step::Question {
                    text: crate::request::plain(&text),
                    hidden,
                };
            }
            Said::Info(text) => self.note(&text, false),
            Said::Error(text) => self.note(&text, true),
            Said::Over(Ok(true)) => self.end(Reply::Authenticated),
            Said::Over(Ok(false)) => {
                self.wrong += 1;
                if self.wrong == TRIES {
                    return self.end(Reply::Failed);
                }
                self.again();
                if !self.notes.iter().any(|note| note.wrong) {
                    self.note("That didn't match. Try again.", true);
                }
            }
            Said::Over(Err(why)) => {
                self.again();
                self.note(&why, true);
            }
        }
    }

    /// The person doesn't want it.
    pub fn cancel(&mut self) {
        self.end(Reply::Dismissed);
    }

    fn note(&mut self, text: &str, wrong: bool) {
        let text = crate::request::plain(text);
        if !text.is_empty() {
            self.notes.push(Note { text, wrong });
        }
    }

    /// The password once more, for the same request.
    fn again(&mut self) {
        self.talk = None;
        self.step = Step::Password;
    }

    fn end(&mut self, reply: Reply) {
        self.last = match reply {
            Reply::Authenticated => End::Done,
            Reply::Failed => End::Failed,
            Reply::Dismissed => End::Dismissed,
        };
        if let Some(ask) = self.waiting.pop_front() {
            ask.reply(reply);
        }
        self.begin();
    }

    /// Whatever is first now, from its start.
    fn begin(&mut self) {
        self.again();
        self.notes.clear();
        self.wrong = 0;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Receiver};
    use std::time::Duration;

    use super::*;
    use crate::testing::{Pam, asked, secret};

    const WAIT: Duration = Duration::from_secs(20);

    fn desk(pam: &Pam) -> (Desk, Receiver<Told>) {
        let (tell, told) = mpsc::channel();
        let tell = move |said| {
            let _ = tell.send(said);
        };
        (Desk::new(pam.places.clone(), tell), told)
    }

    /// Types `password`, and waits until the desk has an answer to it.
    fn try_one(desk: &mut Desk, told: &Receiver<Told>, password: &str) {
        desk.answer(secret(password));
        assert_eq!(desk.view().unwrap().step, &Step::Checking);
        let said = told.recv_timeout(WAIT).expect("an answer");
        desk.told(said);
    }

    #[test]
    fn the_right_password_answers_polkit_and_shows_the_next() {
        let pam = Pam::password("hunter2");
        let (mut desk, told) = desk(&pam);
        assert!(desk.view().is_none());
        let (first, first_reply) = asked(1);
        let (second, second_reply) = asked(2);
        desk.news(News::Asked(first));
        desk.news(News::Asked(second));
        let view = desk.view().unwrap();
        assert_eq!((view.id, view.more), (1, 1));
        assert!(pam.heard().is_empty(), "nothing starts by itself");
        try_one(&mut desk, &told, "hunter2");
        assert_eq!(first_reply.try_recv(), Ok(Reply::Authenticated));
        assert_eq!(desk.last(), End::Done);
        assert!(second_reply.try_recv().is_err());
        let view = desk.view().unwrap();
        assert_eq!((view.id, view.more, view.step), (2, 0, &Step::Password));
        desk.cancel();
        assert_eq!(second_reply.try_recv(), Ok(Reply::Dismissed));
        assert_eq!(desk.last(), End::Dismissed);
        assert!(desk.view().is_none());
    }

    #[test]
    fn a_wrong_one_can_be_tried_again_twice() {
        let pam = Pam::password("hunter2");
        let (mut desk, told) = desk(&pam);
        let (ask, reply) = asked(1);
        desk.news(News::Asked(ask));
        for _ in 0..2 {
            try_one(&mut desk, &told, "wrong");
            let view = desk.view().unwrap();
            assert_eq!(view.step, &Step::Password);
            assert!(view.notes[0].wrong && view.notes.len() == 1);
            assert!(reply.try_recv().is_err());
        }
        try_one(&mut desk, &told, "wrong");
        assert_eq!(reply.try_recv(), Ok(Reply::Failed));
        assert_eq!(desk.last(), End::Failed);
        assert!(desk.view().is_none());
    }

    #[test]
    fn pam_says_why_and_may_ask_for_more() {
        let pam = Pam::new(|pam| {
            pam.asks("PAM_PROMPT_ECHO_OFF Password: ");
            pam.says("PAM_ERROR_MSG The account is locked");
            pam.asks("PAM_PROMPT_ECHO_OFF Code: ") == "1"
        });
        let (mut desk, told) = desk(&pam);
        let (ask, reply) = asked(1);
        desk.news(News::Asked(ask));
        try_one(&mut desk, &told, "pw");
        desk.told(told.recv_timeout(WAIT).unwrap());
        let view = desk.view().unwrap();
        assert_eq!(view.notes[0].text, "The account is locked");
        let question = Step::Question {
            text: "Code:".into(),
            hidden: true,
        };
        assert_eq!(view.step, &question);
        try_one(&mut desk, &told, "1");
        assert_eq!(reply.try_recv(), Ok(Reply::Authenticated));
    }

    #[test]
    fn what_is_withdrawn_is_no_longer_asked_nor_answered() {
        let pam = Pam::password("hunter2");
        let (mut desk, told) = desk(&pam);
        let (first, first_reply) = asked(1);
        let (second, _second_reply) = asked(2);
        desk.news(News::Asked(first));
        desk.news(News::Asked(second));
        // Its answer is on the way when polkit takes it back: it isn't one to the next.
        desk.answer(secret("hunter2"));
        let late = told.recv_timeout(WAIT).unwrap();
        desk.news(News::Withdrawn(1));
        assert!(first_reply.try_recv().is_err() && first_reply.is_closed());
        desk.told(late);
        let view = desk.view().unwrap();
        assert_eq!((view.id, view.step), (2, &Step::Password));
        desk.news(News::Gone);
        assert!(desk.view().is_none());
        assert_eq!(desk.last(), End::Withdrawn);
    }

    #[test]
    fn without_a_helper_the_person_is_told_and_can_cancel() {
        let mut pam = Pam::password("x");
        pam.places.socket = "/nonexistent/socket".into();
        let (mut desk, told) = desk(&pam);
        let (ask, reply) = asked(1);
        desk.news(News::Asked(ask));
        try_one(&mut desk, &told, "x");
        let view = desk.view().unwrap();
        assert!(view.notes[0].text.contains("can't be reached"));
        assert_eq!(view.step, &Step::Password);
        desk.cancel();
        assert_eq!(reply.try_recv(), Ok(Reply::Dismissed));
    }
}
