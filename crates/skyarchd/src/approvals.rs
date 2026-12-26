//! The approvals: actions that wait for the person's answer, one per request and several at once.
//!
//! A request waits here with the seat let go of, for as long as the person takes; what it waits
//! with is what its card shows (`card.rs`). The wait ends with their answer, when they stop the
//! request, or when there is nothing left to approve (the window closed, a harness gave up its
//! call). An answer goes to one approval by its number, once.
//!
//! One kind is for practice ([`Approvals::practise`]): the first login's lesson shows it, and
//! nothing is behind it.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::audit::Peer;
use crate::chats::{Chats, Stopped};
use crate::numbers;
use crate::settled;

/// How often a waiting approval looks whether its request was stopped or its window closed.
const LOOK: Duration = Duration::from_millis(500);
/// How long a practice card stays up.
const PRACTICE: Duration = Duration::from_secs(120);

/// The person's answer to an approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub approved: bool,
    /// How: `pointer` or `key`.
    pub via: String,
    /// Whether it allows what the card offers besides ([`Asking::wider`]).
    pub for_request: bool,
    /// The program that called `Decide`.
    pub peer: Peer,
}

/// An approval that is over: its number, how it ended and how long it waited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    pub id: u32,
    pub outcome: Outcome,
    pub waited: Duration,
}

impl Ended {
    /// For the audit log; `about` is what was asked ([`Asking::record`]).
    pub fn record(&self, about: Value) -> Value {
        let mut record = self.outcome.record(self.waited);
        record["approval"] = json!(self.id);
        record["about"] = about;
        record
    }
}

/// How an approval ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Answered(Answer),
    /// Nobody answered in the time it had; only one with a time limit ends so.
    TimedOut,
    /// The person stopped the request.
    Stopped,
    /// There is nothing left to approve: why.
    Gone(String),
}

impl Outcome {
    /// Nothing when the person approved; otherwise why the action isn't done, `what` being the
    /// action in words.
    pub fn approved(self, what: &str) -> Result<(), Stopped> {
        match self {
            Outcome::Answered(answer) if answer.approved => Ok(()),
            Outcome::Answered(_) => Err(Stopped::declined(format!("you declined: {what}"))),
            Outcome::TimedOut => Err(format!("not done: no answer in time for {what}").into()),
            Outcome::Stopped => Err(Stopped::by_person()),
            Outcome::Gone(why) => Err(Stopped::changed(
                "there was nothing left to approve",
                format!("not done: {why}"),
            )),
        }
    }

    fn record(&self, waited: Duration) -> Value {
        let waited_ms = waited.as_millis() as u64;
        match self {
            Outcome::Answered(answer) => {
                let mut record = json!({
                    "approved": answer.approved,
                    "via": answer.via,
                    "peer": { "pid": answer.peer.pid, "exe": answer.peer.exe },
                    "waited_ms": waited_ms,
                });
                if answer.for_request {
                    record["for_request"] = json!(true);
                }
                record
            }
            Outcome::TimedOut => {
                json!({ "approved": false, "timed_out": true, "waited_ms": waited_ms })
            }
            Outcome::Stopped => {
                json!({ "approved": false, "stopped": true, "waited_ms": waited_ms })
            }
            // Not why: a window is named by its title.
            Outcome::Gone(_) => {
                json!({ "approved": false, "gone": true, "waited_ms": waited_ms })
            }
        }
    }
}

/// Something to know before approving, in a line of its own on the card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact {
    /// What it is about, which picks its icon: `size`.
    pub about: &'static str,
    pub text: String,
    /// Whether it asks for care: it goes far, or can't be taken back.
    pub care: bool,
}

/// An action to approve, as the shell shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Asking {
    /// 1 or 2.
    pub tier: u8,
    /// The action in words: `Press Enter`.
    pub action: String,
    /// What it is done to.
    pub target: String,
    /// Where that is, when it isn't on the screen: `workspace 3`; else empty.
    pub away: String,
    /// Why it needs approval.
    pub why: String,
    /// More to see, such as the terminal's command line; may be empty.
    pub detail: String,
    /// The same as facts, where it is that.
    pub facts: Vec<Fact>,
    /// A script that would run, to read; else empty.
    pub script: String,
    /// The command that would run, whole; else empty.
    pub command: String,
    /// What "Allow for this request" would allow, in words; empty where the card doesn't offer it.
    pub wider: String,
    /// Why it is asked again, if an approval of it no longer fitted; may be empty.
    pub again: String,
    /// The request it is for (the one the desktop serves); `None` for a call outside a request.
    pub request: Option<u32>,
}

impl Asking {
    /// What it is done to and, when the user doesn't see it, where that is. Where isn't part of what
    /// they agree to: they may go there and look before they answer.
    fn target_said(&self) -> String {
        match (self.target.as_str(), self.away.as_str()) {
            (target, "") => target.to_owned(),
            ("", away) => format!("a window on {away}"),
            (target, away) => format!("{target}, on {away}"),
        }
    }

    /// What it was about, for the audit log: the `kind` of action, its `target` as the log has it,
    /// and the `size` of the text it goes into. None of the card's text, which is somebody's
    /// command or words.
    pub fn record(&self, kind: &str, target: &str, size: Option<Size>) -> Value {
        let mut record = json!({
            "kind": kind,
            "tier": self.tier,
            "target": target,
            "why": self.why,
        });
        if !self.again.is_empty() {
            record["again"] = json!(true);
        }
        if let Some(size) = size {
            record["text"] = json!({
                "chars": size.chars,
                "lines": size.lines,
                "whole": size.whole,
            });
        }
        record
    }
}

/// How long a text is that isn't recorded: a terminal's command line, a field's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub chars: usize,
    pub lines: usize,
    /// Whether it could be read in full.
    pub whole: bool,
}

impl Size {
    pub fn of(text: &str, whole: bool) -> Size {
        Size {
            chars: text.chars().count(),
            lines: text.lines().count(),
            whole,
        }
    }
}

/// An approval waiting for its answer.
#[derive(Debug)]
struct Waiting {
    id: u32,
    request: Option<u32>,
    /// As the shell shows it.
    shown: Value,
    /// Where the outcome goes; taken by the first.
    outcome: Option<Sender<Outcome>>,
}

/// Something to tell of each change: the approvals waiting, oldest first.
pub type Tell = Box<dyn Fn(&[Value]) + Send>;

#[derive(Default)]
struct Shared {
    list: Mutex<Vec<Waiting>>,
    tell: Mutex<Option<Tell>>,
    chats: Arc<Chats>,
}

/// See the module's documentation: a handle, which clones share.
#[derive(Clone)]
pub struct Approvals(Arc<Shared>);

impl std::fmt::Debug for Approvals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Approvals").field(&*self.list()).finish()
    }
}

impl Approvals {
    /// `chats` says whose request each approval is, and whether it was stopped.
    pub fn new(chats: Arc<Chats>) -> Approvals {
        Approvals(Arc::new(Shared {
            chats,
            ..Shared::default()
        }))
    }

    /// Has each change told.
    pub fn tell(&self, tell: Tell) {
        *self.0.tell.lock().unwrap_or_else(|e| e.into_inner()) = Some(tell);
    }

    /// Shows `asking` and waits for the answer, up to `within` if given. `gone` says why there is
    /// nothing left to approve, once so. Blocks the caller, who has let go of the seat unless the
    /// wait is short.
    pub fn ask(
        &self,
        asking: &Asking,
        within: Option<Duration>,
        gone: &dyn Fn() -> Option<String>,
    ) -> Ended {
        let (id, answered) = self
            .enlist(asking, within, false)
            .expect("only practice may be refused");
        self.wait(id, &answered, asking.request, within, gone)
    }

    /// Shows a card that carries out nothing, marked as practice, and gives its number; `ended` is
    /// told how it ended. Not while anything else waits, or the person could answer that instead.
    pub fn practise(&self, ended: impl FnOnce(Ended) + Send + 'static) -> Result<u32, String> {
        let card = Asking {
            tier: 1,
            action: "Delete holiday.txt".into(),
            target: String::new(),
            away: String::new(),
            why: "this is for practice: there is no such file, and nothing is deleted".into(),
            detail: String::new(),
            facts: Vec::new(),
            script: String::new(),
            command: String::new(),
            wider: String::new(),
            again: String::new(),
            request: None,
        };
        // Its number is known here, and only the thread tells of it: a method of the bus calls this,
        // and may not wait for what tells the bus.
        let (id, answered) = self
            .enlist(&card, Some(PRACTICE), true)
            .ok_or("another approval waits: answer it first")?;
        let approvals = self.clone();
        let waits = thread::Builder::new()
            .name("practice".into())
            .spawn(move || {
                ended(approvals.wait(id, &answered, None, Some(PRACTICE), &|| None));
            });
        if let Err(e) = waits {
            // Nobody was told of it.
            self.list().retain(|w| w.id != id);
            return Err(e.to_string());
        }
        Ok(id)
    }

    /// Tells of the approval `id`, on the list already and for `request`, and waits for how it ends.
    fn wait(
        &self,
        id: u32,
        answered: &Receiver<Outcome>,
        request: Option<u32>,
        within: Option<Duration>,
        gone: &dyn Fn() -> Option<String>,
    ) -> Ended {
        let started = Instant::now();
        let listed = Listed {
            approvals: self,
            id,
        };
        self.publish();
        let ended = || {
            if request.is_some_and(|r| self.0.chats.stopping(r)) {
                return Some(Outcome::Stopped);
            }
            gone().map(Outcome::Gone)
        };
        let outcome = loop {
            if let Some(ended) = ended() {
                break ended;
            }
            let left = within.map(|w| w.saturating_sub(started.elapsed()));
            if left.is_some_and(|l| l.is_zero()) {
                break Outcome::TimedOut;
            }
            match answered.recv_timeout(left.map_or(LOOK, |l| l.min(LOOK))) {
                // Stopped, or its window closed, at the moment it was approved: not approved.
                Ok(Outcome::Answered(answer)) if answer.approved => {
                    break ended().unwrap_or(Outcome::Answered(answer));
                }
                Ok(outcome) => break outcome,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    break Outcome::Gone("nobody can answer it any more".into());
                }
            }
        };
        drop(listed);
        Ended {
            id,
            outcome,
            waited: started.elapsed(),
        }
    }

    /// Gives the person's answer to the approval `id`; false when it isn't waiting (any more), or its card
    /// doesn't offer what the answer allows.
    pub fn decide(&self, id: u32, answer: Answer) -> bool {
        let offers = |w: &Waiting| w.shown["wider"].as_str().is_some_and(|w| !w.is_empty());
        let sender = self
            .list()
            .iter_mut()
            .find(|w| w.id == id && (!answer.for_request || (answer.approved && offers(w))))
            .and_then(|w| w.outcome.take());
        sender.is_some_and(|s| s.send(Outcome::Answered(answer)).is_ok())
    }

    /// Takes the practice card `id` away; false when there is none, or it is a real approval.
    pub fn end_practice(&self, id: u32) -> bool {
        let sender = self
            .list()
            .iter_mut()
            .find(|w| w.id == id && w.shown["practice"] == json!(true))
            .and_then(|w| w.outcome.take());
        sender.is_some_and(|s| s.send(Outcome::Gone("the lesson was left".into())).is_ok())
    }

    /// Ends the wait of `request`, which the person stopped.
    pub fn stop(&self, request: u32) {
        for waiting in self.list().iter_mut() {
            if waiting.request == Some(request)
                && let Some(sender) = waiting.outcome.take()
            {
                let _ = sender.send(Outcome::Stopped);
            }
        }
    }

    /// Whether an action waits for the person's answer.
    pub fn any_waits(&self) -> bool {
        !self.list().is_empty()
    }

    fn list(&self) -> MutexGuard<'_, Vec<Waiting>> {
        self.0.list.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Puts `asking` on the list, and gives its number and where its outcome comes; nobody is told
    /// yet. None for `practice` while anything else is on it.
    fn enlist(
        &self,
        asking: &Asking,
        within: Option<Duration>,
        practice: bool,
    ) -> Option<(u32, Receiver<Outcome>)> {
        // A card left over from a daemon that stopped can't answer an approval of this one.
        let id = numbers::next();
        let chats = self.0.chats.snapshot();
        let chat = chats.iter().find(|c| Some(c.request) == asking.request);
        let (outcome, answered) = mpsc::channel();
        // Whoever made it: nothing on a card may read as something it isn't.
        let shown = |text: &str| settled::visible(text);
        // Nor does it show what surely went into a password field before. What only may have is no
        // reason to leave a part of it out.
        let hidden = |text: &str| {
            let chats = &self.0.chats;
            chats.by_secrets(asking.request, |s| shown(&s.certain().masked(text)))
        };
        let waiting = Waiting {
            id,
            request: asking.request,
            shown: json!({
                "id": id,
                "tier": asking.tier,
                "action": hidden(&asking.action),
                "target": hidden(&asking.target_said()),
                "why": hidden(&asking.why),
                "detail": hidden(&asking.detail),
                "facts": asking.facts.iter().map(|fact| json!({
                    "about": fact.about,
                    "text": hidden(&fact.text),
                    "care": fact.care,
                })).collect::<Vec<_>>(),
                // As it came from outside: nothing typed here is in it, but by chance.
                "script": shown(&asking.script),
                "command": hidden(&asking.command),
                "wider": shown(&asking.wider),
                "again": hidden(&asking.again),
                "request": asking.request,
                "chat": chat.and_then(|c| c.chat.clone()),
                "workspace": chat.map(|c| c.workspace.clone()),
                "goal": chat.map(|c| shown(&c.goal)),
                "within_s": within.map(|w| w.as_secs()),
                "practice": practice,
            }),
            outcome: Some(outcome),
        };
        let mut list = self.list();
        if practice && !list.is_empty() {
            return None;
        }
        list.push(waiting);
        Some((id, answered))
    }

    /// Tells the approvals waiting now. Read with the teller held, so that of two changes at once
    /// the last told is the last made.
    fn publish(&self) {
        let tell = self.0.tell.lock().unwrap_or_else(|e| e.into_inner());
        let shown: Vec<Value> = self.list().iter().map(|w| w.shown.clone()).collect();
        if let Some(tell) = &*tell {
            tell(&shown);
        }
    }
}

/// An approval on the list, taken off it when dropped, however the wait ended.
struct Listed<'a> {
    approvals: &'a Approvals,
    id: u32,
}

impl Drop for Listed<'_> {
    fn drop(&mut self) {
        self.approvals.list().retain(|w| w.id != self.id);
        self.approvals.publish();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread::JoinHandle;

    use super::*;
    use crate::chats::State;

    fn asking(action: &str, request: u32) -> Asking {
        Asking {
            tier: 1,
            action: action.into(),
            target: "kitty".into(),
            away: String::new(),
            why: "it runs a command".into(),
            request: Some(request),
            ..Asking::default()
        }
    }

    fn answer(approved: bool) -> Answer {
        Answer {
            approved,
            via: "key".into(),
            for_request: false,
            peer: Peer { pid: 1, exe: None },
        }
    }

    /// Requests 1 and 2 running, their approvals, and the lists told.
    fn desk() -> (Arc<Chats>, Approvals, mpsc::Receiver<Vec<Value>>) {
        let chats = Arc::new(Chats::default());
        chats.begin(1, Some("a"), (1, "1"), "run the tests");
        chats.begin(2, Some("b"), (2, "2"), "write a mail");
        let approvals = Approvals::new(chats.clone());
        let (tell, told) = mpsc::channel();
        approvals.tell(Box::new(move |list| {
            let _ = tell.send(list.to_vec());
        }));
        (chats, approvals, told)
    }

    fn wait(
        approvals: &Approvals,
        asking: Asking,
        gone: impl Fn() -> Option<String> + Send + 'static,
    ) -> JoinHandle<Outcome> {
        let approvals = approvals.clone();
        thread::spawn(move || approvals.ask(&asking, None, &gone).outcome)
    }

    fn id(shown: &Value) -> u32 {
        shown["id"].as_u64().unwrap() as u32
    }

    #[test]
    fn a_card_says_where_its_target_is_when_that_isnt_on_the_screen() {
        let mut asked = asking("Press Enter", 1);
        assert_eq!(asked.target_said(), "kitty");
        asked.away = "workspace 3".into();
        assert_eq!(asked.target_said(), "kitty, on workspace 3");
        asked.target.clear();
        assert_eq!(asked.target_said(), "a window on workspace 3");
    }

    #[test]
    fn two_wait_at_once_and_are_answered_in_the_opposite_order() {
        let (_, approvals, told) = desk();
        let one = wait(&approvals, asking("Press Enter", 1), || None);
        assert_eq!(told.recv().unwrap().len(), 1);
        let two = wait(&approvals, asking("Click", 2), || None);
        let list = told.recv().unwrap();
        // Oldest first, each with whose it is.
        assert_eq!(list[0]["action"], "Press Enter");
        assert_eq!(list[1]["chat"], "b");
        assert_eq!(list[1]["workspace"], "2");
        assert_eq!(list[1]["goal"], "write a mail");
        assert!(approvals.decide(id(&list[1]), answer(true)));
        assert_eq!(two.join().unwrap(), Outcome::Answered(answer(true)));
        assert!(!one.is_finished(), "the other's answer isn't this one's");
        assert_eq!(told.recv().unwrap(), list[..1]);
        assert!(approvals.decide(id(&list[0]), answer(false)));
        assert_eq!(one.join().unwrap(), Outcome::Answered(answer(false)));
        assert!(told.recv().unwrap().is_empty());
    }

    #[test]
    fn a_password_is_on_no_later_card_of_its_request() {
        let (chats, approvals, told) = desk();
        let typed = skyarch_tools::Action::Type {
            text: "hunter2\n".into(),
        };
        chats.judged_secret(1, &typed, false);
        let shown = |request| {
            let mut asked = asking("Type “hunter2”", request);
            asked.detail = "In the field:\nmy hunter2".into();
            let waits = wait(&approvals, asked, || None);
            let list = told.iter().find(|l| !l.is_empty()).unwrap();
            assert!(approvals.decide(id(&list[0]), answer(false)));
            waits.join().unwrap();
            list[0].clone()
        };
        // It only may have been a password's field: what is asked for is on the card all the same.
        assert_eq!(shown(1)["action"], "Type “hunter2”");
        assert_eq!(shown(1)["target"], "kitty");
        chats.judged_secret(1, &typed, true);
        let card = shown(1);
        assert_eq!(card["action"], "Type “(7 characters, hidden)”");
        assert_eq!(card["detail"], "In the field:\nmy (7 characters, hidden)");
        assert_eq!(shown(2)["action"], "Type “hunter2”", "another chat's word");
        let outcome = Err("the text hunter2 isn't there".to_owned().into());
        let ended = chats.outcome_without(1, outcome).unwrap_err();
        assert_eq!(ended.why, "the text (7 characters, hidden) isn't there");
        // Kept no longer than the request runs.
        chats.finish(1, &Err(ended));
        assert!(!chats.by_secrets(Some(1), |secrets| secrets.are_in("hunter2")));
    }

    #[test]
    fn an_answer_counts_once_and_only_for_its_own() {
        let (_, approvals, told) = desk();
        let one = wait(&approvals, asking("Press Enter", 1), || None);
        let first = id(&told.recv().unwrap()[0]);
        assert!(!approvals.decide(first - 1, answer(true)), "never asked");
        assert!(approvals.decide(first, answer(true)));
        assert!(!approvals.decide(first, answer(true)), "answered already");
        one.join().unwrap();
        let two = wait(&approvals, asking("Press Enter", 1), || None);
        let list = told.iter().find(|l| !l.is_empty()).unwrap();
        assert_ne!(id(&list[0]), first);
        assert!(!approvals.decide(first, answer(true)), "over");
        assert!(!two.is_finished());
        approvals.decide(id(&list[0]), answer(false));
        two.join().unwrap();
    }

    #[test]
    fn stopping_a_request_ends_its_wait_alone() {
        let (chats, approvals, told) = desk();
        let one = wait(&approvals, asking("Press Enter", 1), || None);
        told.recv().unwrap();
        let two = wait(&approvals, asking("Click", 2), || None);
        let list = told.recv().unwrap();
        assert!(chats.stop(1));
        approvals.stop(1);
        assert_eq!(one.join().unwrap(), Outcome::Stopped);
        assert!(!approvals.decide(id(&list[0]), answer(true)));
        assert!(!two.is_finished());
        // One asked after its request was stopped doesn't wait.
        let late = wait(&approvals, asking("Press Enter", 1), || None);
        assert_eq!(late.join().unwrap(), Outcome::Stopped);
        approvals.decide(id(&list[1]), answer(true));
        two.join().unwrap();
    }

    #[test]
    fn one_with_nothing_left_to_approve_goes() {
        let (_, approvals, told) = desk();
        let closed = Arc::new(AtomicBool::new(false));
        let gone = closed.clone();
        let one = wait(&approvals, asking("Click", 1), move || {
            gone.load(Ordering::SeqCst).then(|| "kitty closed".into())
        });
        let first = id(&told.recv().unwrap()[0]);
        // Approved just as the window closes: the window is looked for once more.
        closed.store(true, Ordering::SeqCst);
        approvals.decide(first, answer(true));
        let outcome = one.join().unwrap();
        assert_eq!(outcome, Outcome::Gone("kitty closed".into()));
        assert!(told.recv().unwrap().is_empty(), "its card is taken down");
        let stopped = outcome.approved("Click on kitty").unwrap_err();
        assert!(stopped.changed);
    }

    #[test]
    fn a_practice_card_says_so_and_waits_alone() {
        let (_, approvals, told) = desk();
        let (tell, ended) = mpsc::channel();
        let practise = || {
            let tell = tell.clone();
            approvals.practise(move |e| tell.send(e).unwrap())
        };
        let first = practise().unwrap();
        let list = told.recv().unwrap();
        assert_eq!(id(&list[0]), first);
        assert_eq!(list[0]["practice"], true);
        assert_eq!(list[0]["request"], Value::Null);
        assert!(practise().is_err(), "one at a time");
        assert!(approvals.decide(first, answer(false)));
        let over = ended.recv().unwrap();
        assert_eq!(
            (over.id, over.outcome),
            (first, Outcome::Answered(answer(false)))
        );
        assert!(told.recv().unwrap().is_empty());
        // Nor beside a real one, which isn't marked.
        let real = wait(&approvals, asking("Press Enter", 1), || None);
        let list = told.recv().unwrap();
        assert_eq!(list[0]["practice"], false);
        assert!(practise().is_err());
        assert!(!approvals.end_practice(id(&list[0])), "a real one stays");
        approvals.decide(id(&list[0]), answer(true));
        real.join().unwrap();
        assert!(told.recv().unwrap().is_empty());
        // Left half way.
        let left = practise().unwrap();
        assert!(approvals.end_practice(left));
        let over = ended.recv().unwrap();
        assert_eq!(over.id, left);
        assert!(matches!(over.outcome, Outcome::Gone(_)));
        assert!(!approvals.end_practice(left));
    }

    #[test]
    fn practising_waits_for_nobody_who_tells_of_it() {
        let (_, approvals, _) = desk();
        // As the bus does while a method of its object runs, and this is called by one.
        let (runs, returned) = mpsc::channel::<()>();
        let (tell, told) = mpsc::channel();
        approvals.tell(Box::new(move |list| {
            let _ = returned.recv();
            let _ = tell.send(list.len());
        }));
        let (number, practised) = mpsc::channel();
        let asks = approvals.clone();
        thread::spawn(move || number.send(asks.practise(|_| ())));
        let id = practised.recv_timeout(Duration::from_secs(10));
        let id = id.expect("it returns at once").unwrap();
        // It can be answered from then on.
        assert!(approvals.decide(id, answer(true)));
        drop(runs);
        assert_eq!(told.recv(), Ok(1));
        assert_eq!(told.recv(), Ok(0));
    }

    #[test]
    fn only_one_with_a_time_limit_times_out() {
        let (_, approvals, _told) = desk();
        let within = Some(Duration::from_millis(20));
        let ended = approvals.ask(&asking("Keep it", 1), within, &|| None);
        assert_eq!(ended.outcome, Outcome::TimedOut);
        assert!(ended.waited >= Duration::from_millis(20));
    }

    #[test]
    fn the_log_says_which_approval_it_was_and_what_about() {
        let ended = Ended {
            id: 7,
            outcome: Outcome::Answered(answer(true)),
            waited: Duration::from_secs(3),
        };
        let mut card = asking("Press Enter", 1);
        card.detail = "$ TOKEN=hunter2 make\ninstall".into();
        card.again = "the title is now “hunter2”, it was “kitty”".into();
        let size = Size::of(&card.detail, true);
        let record = ended.record(card.record("key", "kitty", Some(size)));
        assert_eq!(record["approval"], 7);
        assert_eq!(record["approved"], true);
        assert_eq!(record["about"]["target"], "kitty");
        assert_eq!(record["about"]["again"], true);
        assert_eq!(
            record["about"]["text"],
            json!({ "chars": 28, "lines": 2, "whole": true })
        );
        assert!(!record.to_string().contains("hunter2"));
    }

    #[test]
    fn an_outcome_says_how_the_request_ends() {
        let ends = |outcome: Outcome| outcome.approved("Press Enter on kitty");
        assert_eq!(ends(Outcome::Answered(answer(true))), Ok(()));
        let declined = ends(Outcome::Answered(answer(false))).unwrap_err();
        assert_eq!(declined.state, State::Declined);
        assert_eq!(declined.why, "you declined: Press Enter on kitty");
        assert_eq!(ends(Outcome::Stopped).unwrap_err().state, State::Stopped);
        assert_eq!(ends(Outcome::TimedOut).unwrap_err().state, State::Failed);
    }

    #[test]
    fn only_a_card_that_offers_more_allows_more() {
        let (_chats, approvals, told) = desk();
        let approvals = Arc::new(approvals);
        let ask = |asking: Asking| {
            let approvals = approvals.clone();
            let asked = std::thread::spawn(move || approvals.ask(&asking, None, &|| None));
            let list = told.recv_timeout(Duration::from_secs(5)).unwrap();
            (
                asked,
                u32::try_from(list[0]["id"].as_u64().unwrap()).unwrap(),
                list,
            )
        };
        let wider = |approved| Answer {
            for_request: true,
            ..answer(approved)
        };
        let (plain, id, _) = ask(asking("Run a command", 1));
        assert!(!approvals.decide(id, wider(true)), "it doesn't offer that");
        assert!(approvals.decide(id, answer(true)));
        assert!(matches!(plain.join().unwrap().outcome, Outcome::Answered(a) if !a.for_request));
        let _ = told.recv_timeout(Duration::from_secs(5));
        let (offers, id, list) = ask(Asking {
            command: "ls".into(),
            wider: "Allows looking".into(),
            ..asking("Run a command", 1)
        });
        assert_eq!(
            (&list[0]["command"], &list[0]["wider"]),
            (&json!("ls"), &json!("Allows looking"))
        );
        assert!(!approvals.decide(id, wider(false)), "a no allows nothing");
        assert!(approvals.decide(id, wider(true)));
        let ended = offers.join().unwrap();
        let record = ended.record(json!({}));
        assert_eq!(record["for_request"], true, "{record}");
    }
}
