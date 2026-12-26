//! Questions the agent asks the person, a few at once, and their answers.
//!
//! A request waits here as for an approval (`approvals.rs`): with the seat let go of, for as long
//! as the person takes. The wait ends with their answers, when they close the card, when they stop
//! the request, or when the agent no longer waits.
//!
//! An answer is information for the agent and nothing more. Nothing here knows of the policy or the
//! approvals, and what the agent then does is judged as it would be without it.
//!
//! Only a request of a chat asks: the card is shown beside its chat. Anything else (a terminal's
//! `skyarch ask`, the bench) has nobody at a card, and gets the question as its reply.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};
use skyarch_tools::control::{Choice, Question};

use crate::audit::Peer;
use crate::chats::{Chats, State, Stopped};
use crate::numbers;
use crate::seat::Taken;
use crate::settled;

/// How often a waiting card looks whether its request was stopped or given up.
const LOOK: Duration = Duration::from_millis(500);

/// The most questions on one card, and choices of one question.
pub const MAX_QUESTIONS: usize = 8;
pub const MAX_CHOICES: usize = 10;
/// The longest texts of a question, in characters.
pub const MAX_QUESTION: usize = 600;
pub const MAX_HEADING: usize = 40;
pub const MAX_CHOICE: usize = 160;
pub const MAX_ABOUT: usize = 300;
/// The longest text the person writes for one question, in characters.
pub const MAX_WRITTEN: usize = 2000;
/// How many requests are remembered whose card the person closed.
const CLOSED: usize = 16;

/// Why a request that belongs to no chat can't ask.
pub const NO_CHAT: &str = "nobody can be asked with a card here: end with the question as your \
reply, and the user answers with their next request";
/// Why it isn't asked again.
const CLOSED_BEFORE: &str = "not asked: the user closed your questions in this request without \
answering. Don't ask again: do what is safe without an answer, or end and say what is open";

/// What the agent gets with the person's answers when they closed the card.
const CLOSED_NOTE: &str = "The user closed the questions without answering any. Don't ask them \
again: do what is safe without an answer, or end and say what is open.";

/// The person's answer to one question.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    /// The choices picked, by their place in the question's list.
    #[serde(default)]
    pub chosen: Vec<usize>,
    /// What they wrote.
    #[serde(default)]
    pub text: String,
}

impl Answer {
    fn skipped(&self) -> bool {
        self.chosen.is_empty() && self.text.is_empty()
    }
}

/// How the wait ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Sent: an answer for each question, those skipped among them.
    Answered(Vec<Answer>, Peer),
    /// The person closed the card without sending.
    Closed(Peer),
    /// They stopped the request.
    Stopped,
    /// The agent no longer waits.
    Gone,
}

/// Questions that are over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    pub id: u32,
    pub outcome: Outcome,
    pub waited: Duration,
}

impl Ended {
    /// For the audit log: how many were answered and how, and none of the words.
    pub fn record(&self, questions: &[Question]) -> Value {
        let mut record = json!({
            "questions": self.id,
            "asked": questions.len(),
            "waited_ms": self.waited.as_millis() as u64,
        });
        let peer = |peer: &Peer| json!({ "pid": peer.pid, "exe": peer.exe });
        match &self.outcome {
            Outcome::Answered(answers, by) => {
                record["peer"] = peer(by);
                record["answers"] = answers
                    .iter()
                    .map(|a| json!({ "chosen": a.chosen.len(), "chars": a.text.chars().count() }))
                    .collect();
            }
            Outcome::Closed(by) => {
                record["peer"] = peer(by);
                record["closed"] = json!(true);
            }
            Outcome::Stopped => record["stopped"] = json!(true),
            Outcome::Gone => record["gone"] = json!(true),
        }
        record
    }

    /// What the agent gets.
    pub fn told(self, questions: &[Question]) -> Result<Value, Stopped> {
        match self.outcome {
            Outcome::Answered(answers, _) => {
                let answers: Vec<Value> = questions
                    .iter()
                    .zip(&answers)
                    .map(|(question, answer)| told(question, answer))
                    .collect();
                Ok(json!({ "status": "answered", "answers": answers }))
            }
            Outcome::Closed(_) => Ok(json!({ "status": "closed", "note": CLOSED_NOTE })),
            Outcome::Stopped => Err(Stopped::by_person()),
            Outcome::Gone => Err("not answered: the agent no longer waits for it".into()),
        }
    }
}

fn told(question: &Question, answer: &Answer) -> Value {
    let mut told = json!({ "question": question.question });
    if answer.skipped() {
        told["skipped"] = json!(true);
        return told;
    }
    if !question.choices.is_empty() {
        told["chosen"] = answer
            .chosen
            .iter()
            .filter_map(|at| question.choices.get(*at))
            .map(|choice| json!(choice.label))
            .collect();
    }
    if !answer.text.is_empty() {
        told["text"] = json!(answer.text);
    }
    told
}

/// What came of it in a line, for the chat.
pub fn said(result: &Value) -> String {
    match given(result) {
        Some(given) => format!("You answered: {given}"),
        None => "You closed the questions without answering".into(),
    }
}

/// The same for the built-in agent's model, which goes on from it.
pub fn history(result: &Value) -> String {
    match given(result) {
        Some(given) => format!("asked the user, who answered: {given}"),
        None => "asked the user, who closed the questions without answering any".into(),
    }
}

/// Each question with its answer: `Which colour? Blue; Which size? skipped`. None when the card was
/// closed.
fn given(result: &Value) -> Option<String> {
    let answers = result["answers"].as_array()?;
    let one = |answer: &Value| {
        let chosen = answer["chosen"].as_array().into_iter().flatten();
        let mut given: Vec<&str> = chosen.filter_map(Value::as_str).collect();
        given.extend(answer["text"].as_str());
        let given = match given.is_empty() {
            true => "skipped".to_owned(),
            false => given.join(", "),
        };
        format!("{} {given}", answer["question"].as_str().unwrap_or("?"))
    };
    let all: Vec<String> = answers.iter().map(one).collect();
    Some(all.join("; "))
}

/// Asks the person `questions` for the request that `held` serves, with the seat let go of, and
/// gives what they answered. The call is `id` in the audit log.
pub fn put(
    held: &mut Taken<'_>,
    id: &str,
    questions: &[Question],
    gave_up: &AtomicBool,
) -> Result<Value, Stopped> {
    let cards = held.agent.questions().clone();
    let request = cards.may_ask(held.desktop.serving())?;
    let chats = held.agent.running().clone();
    chats.state(request, State::Asking);
    let ended = held.away(|| {
        let ended = cards.ask(request, questions, &|| gave_up.load(Ordering::SeqCst));
        // Another chat may hold the seat now.
        chats.state(request, State::Waiting);
        ended
    });
    chats.state(request, State::Acting);
    if let Some(asked) = held.desktop.asked_mut() {
        asked.told();
    }
    held.waited += ended.waited;
    held.audit
        .note(id, "answers", ended.record(questions))
        .map_err(|e| format!("cannot write the audit log: {e}"))?;
    // Stopped or given up while it waited for the seat.
    let stopping = chats.stopping(request);
    Stopped::over(stopping, gave_up.load(Ordering::SeqCst), false)?;
    let result = ended.told(questions)?;
    held.desktop.answered(&said(&result));
    Ok(result)
}

/// Words that say a question is after something nobody may give the agent. The first are looked for
/// anywhere, the others as words of their own with their case.
const SECRETS: [&str; 17] = [
    "password",
    "passphrase",
    "passcode",
    "passwd",
    "pin code",
    "pin number",
    "api key",
    "api token",
    "access token",
    "private key",
    "secret key",
    "recovery code",
    "recovery phrase",
    "seed phrase",
    "verification code",
    "one-time code",
    "card number",
];
const SECRET_WORDS: [&str; 5] = ["PIN", "CVV", "CVC", "OTP", "2FA"];

/// Whether the question, by its words, asks for a password or the like.
fn asks_secret(question: &Question) -> bool {
    let choices = question
        .choices
        .iter()
        .flat_map(|c| [c.label.as_str(), c.about.as_str()]);
    [question.question.as_str(), question.heading.as_str()]
        .into_iter()
        .chain(choices)
        .any(|text| {
            let lower = text.to_lowercase();
            SECRETS.iter().any(|word| lower.contains(word))
                || text
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|word| SECRET_WORDS.contains(&word))
        })
}

/// The questions as they are asked: trimmed, and without a field to write in where one would be
/// for a password. The error tells the agent what is wrong with them.
pub fn checked(questions: Vec<Question>) -> Result<Vec<Question>, String> {
    if questions.is_empty() || questions.len() > MAX_QUESTIONS {
        return Err(format!(
            "ask 1 to {MAX_QUESTIONS} questions at once, not {}",
            questions.len()
        ));
    }
    let trimmed = |text: &str| text.trim().to_owned();
    let mut checked = Vec::with_capacity(questions.len());
    for (at, question) in questions.into_iter().enumerate() {
        let number = at + 1;
        let within = |what: &str, text: &str, most: usize| match text.chars().count() > most {
            true => Err(format!(
                "question {number}: {what} has more than {most} characters"
            )),
            false => Ok(()),
        };
        let mut question = Question {
            question: trimmed(&question.question),
            heading: trimmed(&question.heading),
            choices: question
                .choices
                .iter()
                .map(|c| Choice {
                    label: trimmed(&c.label),
                    about: trimmed(&c.about),
                })
                .collect(),
            ..question
        };
        if question.question.is_empty() {
            return Err(format!("question {number} has no text"));
        }
        within("its text", &question.question, MAX_QUESTION)?;
        within("its heading", &question.heading, MAX_HEADING)?;
        if question.choices.len() > MAX_CHOICES {
            return Err(format!(
                "question {number} has more than {MAX_CHOICES} choices"
            ));
        }
        for (i, choice) in question.choices.iter().enumerate() {
            if choice.label.is_empty() {
                return Err(format!("question {number} has a choice without a text"));
            }
            within("a choice", &choice.label, MAX_CHOICE)?;
            within("what is said of a choice", &choice.about, MAX_ABOUT)?;
            if question.choices[..i]
                .iter()
                .any(|c| c.label == choice.label)
            {
                return Err(format!(
                    "question {number} has the choice {:?} twice",
                    choice.label
                ));
            }
        }
        if asks_secret(&question) {
            if question.choices.is_empty() {
                return Err(format!(
                    "question {number} isn't asked: passwords, codes and keys are never asked for. \
                     The user enters them where they belong themselves. If it is about something \
                     else, say it otherwise or give choices"
                ));
            }
            question.text = false;
        }
        if question.choices.is_empty() && !question.text {
            return Err(format!(
                "question {number} can't be answered: give it choices, or a text field"
            ));
        }
        checked.push(question);
    }
    Ok(checked)
}

/// Whether `answers` are ones the card of `questions` can give; with their texts trimmed.
fn fitting(questions: &[Question], answers: Vec<Answer>) -> Result<Vec<Answer>, String> {
    if answers.len() != questions.len() {
        return Err(format!(
            "{} answers for {} questions",
            answers.len(),
            questions.len()
        ));
    }
    let fits = |(question, answer): (&Question, Answer)| {
        let mut chosen = answer.chosen;
        chosen.sort_unstable();
        chosen.dedup();
        let text = answer.text.trim().to_owned();
        if chosen.last().is_some_and(|c| *c >= question.choices.len()) {
            Err("there is no such choice")
        } else if chosen.len() > 1 && !question.several {
            Err("only one choice may be picked")
        } else if !text.is_empty() && !question.text {
            Err("that question takes no text")
        } else if text.chars().count() > MAX_WRITTEN {
            Err("the text is too long")
        } else {
            Ok(Answer { chosen, text })
        }
    };
    questions
        .iter()
        .zip(answers)
        .map(fits)
        .collect::<Result<_, _>>()
        .map_err(str::to_owned)
}

#[derive(Debug)]
struct Waiting {
    id: u32,
    request: u32,
    questions: Vec<Question>,
    /// As the shell shows it.
    shown: Value,
    /// Where the outcome goes; taken by the first.
    outcome: Option<Sender<Outcome>>,
}

/// Something to tell of each change: the cards waiting, oldest first.
pub type Tell = Box<dyn Fn(&[Value]) + Send>;

#[derive(Default)]
struct Shared {
    list: Mutex<Vec<Waiting>>,
    tell: Mutex<Option<Tell>>,
    /// The requests whose card the person closed, the latest last.
    closed: Mutex<Vec<u32>>,
    chats: Arc<Chats>,
}

/// See the module's documentation: a handle, which clones share.
#[derive(Clone)]
pub struct Questions(Arc<Shared>);

impl std::fmt::Debug for Questions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Questions").field(&*self.list()).finish()
    }
}

impl Questions {
    /// `chats` says whose request each card is, and whether it was stopped.
    pub fn new(chats: Arc<Chats>) -> Questions {
        Questions(Arc::new(Shared {
            chats,
            ..Shared::default()
        }))
    }

    /// Has each change told.
    pub fn tell(&self, tell: Tell) {
        *self.0.tell.lock().unwrap_or_else(|e| e.into_inner()) = Some(tell);
    }

    /// Whether any waits for the person's answers.
    pub fn any_waits(&self) -> bool {
        !self.list().is_empty()
    }

    /// Whether `request` may ask with a card; the error says why not.
    pub fn may_ask(&self, request: Option<u32>) -> Result<u32, &'static str> {
        let chats = self.0.chats.snapshot();
        let request = request
            .filter(|r| chats.iter().any(|c| c.request == *r && c.chat.is_some()))
            .ok_or(NO_CHAT)?;
        match self.closed().contains(&request) {
            true => Err(CLOSED_BEFORE),
            false => Ok(request),
        }
    }

    /// Shows `questions` of `request` and waits for how that ends. `gave_up` says whether the agent
    /// no longer waits. Blocks the caller, who has let go of the seat.
    pub fn ask(&self, request: u32, questions: &[Question], gave_up: &dyn Fn() -> bool) -> Ended {
        let started = Instant::now();
        let (outcome, answered) = mpsc::channel();
        let id = numbers::next();
        self.enlist(id, request, questions, outcome);
        let listed = Listed {
            questions: self,
            id,
        };
        self.publish();
        let ended = || {
            if self.0.chats.stopping(request) {
                return Some(Outcome::Stopped);
            }
            gave_up().then_some(Outcome::Gone)
        };
        let outcome = loop {
            if let Some(ended) = ended() {
                break ended;
            }
            match answered.recv_timeout(LOOK) {
                // Stopped at the moment they were sent.
                Ok(outcome) => break ended().unwrap_or(outcome),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break Outcome::Gone,
            }
        };
        if matches!(outcome, Outcome::Closed(_)) {
            let mut closed = self.closed();
            if closed.len() == CLOSED {
                closed.remove(0);
            }
            closed.push(request);
        }
        drop(listed);
        Ended {
            id,
            outcome,
            waited: started.elapsed(),
        }
    }

    /// Gives the person's `answers` to the card `id`; the error says why they aren't taken.
    pub fn answer(&self, id: u32, answers: Vec<Answer>, peer: Peer) -> Result<(), String> {
        let mut list = self.list();
        let waiting = waiting(&mut list, id)?;
        let answers = fitting(&waiting.questions, answers)?;
        waiting.end(Outcome::Answered(answers, peer))
    }

    /// The person closed the card `id`.
    pub fn close(&self, id: u32, peer: Peer) -> Result<(), String> {
        waiting(&mut self.list(), id)?.end(Outcome::Closed(peer))
    }

    /// Ends the wait of `request`, which the person stopped.
    pub fn stop(&self, request: u32) {
        for waiting in self.list().iter_mut().filter(|w| w.request == request) {
            let _ = waiting.end(Outcome::Stopped);
        }
    }

    fn list(&self) -> MutexGuard<'_, Vec<Waiting>> {
        self.0.list.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn closed(&self) -> MutexGuard<'_, Vec<u32>> {
        self.0.closed.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn enlist(&self, id: u32, request: u32, questions: &[Question], outcome: Sender<Outcome>) {
        let chats = self.0.chats.snapshot();
        let chat = chats.iter().find(|c| c.request == request);
        // As on an approval's card: nothing may read as something it isn't, nor show what went into
        // a password field.
        let shown = |text: &str| {
            let chats = &self.0.chats;
            chats.by_secrets(Some(request), |s| {
                settled::visible(&s.certain().masked(text))
            })
        };
        let list: Vec<Value> = questions
            .iter()
            .map(|q| {
                let choices = q.choices.iter();
                json!({
                    "question": shown(&q.question),
                    "heading": shown(&q.heading),
                    "choices": choices.map(|c| json!({
                        "label": shown(&c.label),
                        "about": shown(&c.about),
                    })).collect::<Vec<_>>(),
                    "several": q.several,
                    "text": q.text,
                })
            })
            .collect();
        let shown = json!({
            "id": id,
            "request": request,
            "chat": chat.and_then(|c| c.chat.clone()),
            "workspace": chat.map(|c| c.workspace.clone()),
            "goal": chat.map(|c| settled::visible(&c.goal)),
            "questions": list,
        });
        self.list().push(Waiting {
            id,
            request,
            questions: questions.to_vec(),
            shown,
            outcome: Some(outcome),
        });
    }

    /// Tells the cards waiting now. Read with the teller held, so that of two changes at once the
    /// last told is the last made.
    fn publish(&self) {
        let tell = self.0.tell.lock().unwrap_or_else(|e| e.into_inner());
        let shown: Vec<Value> = self.list().iter().map(|w| w.shown.clone()).collect();
        if let Some(tell) = &*tell {
            tell(&shown);
        }
    }
}

fn waiting(list: &mut [Waiting], id: u32) -> Result<&mut Waiting, String> {
    list.iter_mut()
        .find(|w| w.id == id && w.outcome.is_some())
        .ok_or_else(|| over(id))
}

fn over(id: u32) -> String {
    format!("no questions {id} are waiting")
}

impl Waiting {
    fn end(&mut self, outcome: Outcome) -> Result<(), String> {
        let sent = self.outcome.take().map(|sender| sender.send(outcome));
        match sent {
            Some(Ok(())) => Ok(()),
            _ => Err(over(self.id)),
        }
    }
}

/// A card on the list, taken off it when dropped, however the wait ended.
struct Listed<'a> {
    questions: &'a Questions,
    id: u32,
}

impl Drop for Listed<'_> {
    fn drop(&mut self) {
        self.questions.list().retain(|w| w.id != self.id);
        self.questions.publish();
    }
}

#[cfg(test)]
mod tests {
    use std::thread::{self, JoinHandle};

    use super::*;

    fn question(text: &str, choices: &[&str]) -> Question {
        Question {
            question: text.into(),
            choices: choices
                .iter()
                .map(|label| Choice {
                    label: (*label).into(),
                    about: String::new(),
                })
                .collect(),
            text: true,
            ..Question::default()
        }
    }

    fn two() -> Vec<Question> {
        let mut parts = question("Which parts?", &["Text", "Pictures", "Links"]);
        parts.several = true;
        vec![question("Which colour?", &["Blue", "Red"]), parts]
    }

    fn peer() -> Peer {
        Peer { pid: 1, exe: None }
    }

    fn chosen(chosen: &[usize], text: &str) -> Answer {
        Answer {
            chosen: chosen.to_vec(),
            text: text.into(),
        }
    }

    /// Request 1 of chat `a`, request 2 of none, their questions, and the lists told.
    fn desk() -> (Arc<Chats>, Questions, mpsc::Receiver<Vec<Value>>) {
        let chats = Arc::new(Chats::default());
        chats.begin(1, Some("a"), (1, "1"), "make a poster");
        chats.begin(2, None, (2, "2"), "write a mail");
        let questions = Questions::new(chats.clone());
        let (tell, told) = mpsc::channel();
        questions.tell(Box::new(move |list| {
            let _ = tell.send(list.to_vec());
        }));
        (chats, questions, told)
    }

    fn wait(questions: &Questions, asked: Vec<Question>) -> JoinHandle<Outcome> {
        let questions = questions.clone();
        thread::spawn(move || questions.ask(1, &asked, &|| false).outcome)
    }

    fn id(shown: &Value) -> u32 {
        shown["id"].as_u64().unwrap() as u32
    }

    #[test]
    fn all_answers_come_back_at_once_and_only_once() {
        let (_, questions, told) = desk();
        let waits = wait(&questions, two());
        let list = told.recv().unwrap();
        assert_eq!(list[0]["chat"], "a");
        assert_eq!(list[0]["workspace"], "1");
        assert_eq!(list[0]["questions"][1]["several"], true);
        assert_eq!(list[0]["questions"][0]["choices"][1]["label"], "Red");
        let id = id(&list[0]);
        let answers = vec![chosen(&[1], ""), chosen(&[2, 0, 2], " and a map ")];
        questions.answer(id, answers.clone(), peer()).unwrap();
        assert!(questions.answer(id, answers, peer()).is_err(), "once");
        let outcome = waits.join().unwrap();
        let ended = Ended {
            id,
            outcome,
            waited: Duration::from_secs(2),
        };
        let record = ended.record(&two());
        assert_eq!(record["answers"][1], json!({ "chosen": 2, "chars": 9 }));
        assert!(!record.to_string().contains("map"), "no words in the log");
        let result = ended.told(&two()).unwrap();
        assert_eq!(
            result,
            json!({ "status": "answered", "answers": [
                { "question": "Which colour?", "chosen": ["Red"] },
                { "question": "Which parts?", "chosen": ["Text", "Links"], "text": "and a map" },
            ]})
        );
        assert_eq!(
            said(&result),
            "You answered: Which colour? Red; Which parts? Text, Links, and a map"
        );
        assert!(told.recv().unwrap().is_empty());
    }

    #[test]
    fn a_skipped_one_says_so() {
        let answers = vec![Answer::default(), chosen(&[], "none of them")];
        let ended = Ended {
            id: 1,
            outcome: Outcome::Answered(answers, peer()),
            waited: Duration::ZERO,
        };
        let result = ended.told(&two()).unwrap();
        assert_eq!(result["answers"][0]["skipped"], true);
        assert!(result["answers"][0].get("chosen").is_none());
        assert_eq!(result["answers"][1]["chosen"], json!([]));
        assert_eq!(result["answers"][1]["text"], "none of them");
        assert!(said(&result).contains("Which colour? skipped"));
    }

    #[test]
    fn a_closed_card_is_an_answer_too_and_isnt_put_up_again() {
        let (_, questions, told) = desk();
        assert_eq!(questions.may_ask(Some(1)), Ok(1));
        let waits = wait(&questions, two());
        let list = told.recv().unwrap();
        questions.close(id(&list[0]), peer()).unwrap();
        let outcome = waits.join().unwrap();
        assert_eq!(outcome, Outcome::Closed(peer()));
        let ended = Ended {
            id: 1,
            outcome,
            waited: Duration::ZERO,
        };
        assert_eq!(ended.told(&two()).unwrap()["status"], "closed");
        assert_eq!(questions.may_ask(Some(1)), Err(CLOSED_BEFORE));
    }

    #[test]
    fn only_a_request_of_a_chat_asks() {
        let (_, questions, _told) = desk();
        assert_eq!(questions.may_ask(Some(2)), Err(NO_CHAT));
        assert_eq!(questions.may_ask(None), Err(NO_CHAT));
    }

    #[test]
    fn stop_ends_the_wait_and_so_does_an_agent_that_gave_up() {
        let (chats, questions, told) = desk();
        let waits = wait(&questions, two());
        assert_eq!(told.recv().unwrap().len(), 1);
        assert!(chats.stop(1));
        questions.stop(1);
        assert_eq!(waits.join().unwrap(), Outcome::Stopped);

        let (_, questions, told) = desk();
        let gave_up = Arc::new(AtomicBool::new(false));
        let (given_up, asks) = (gave_up.clone(), questions.clone());
        let waits = thread::spawn(move || {
            asks.ask(1, &two(), &|| given_up.load(Ordering::SeqCst))
                .outcome
        });
        assert_eq!(told.recv().unwrap().len(), 1);
        gave_up.store(true, Ordering::SeqCst);
        assert_eq!(waits.join().unwrap(), Outcome::Gone);
        assert!(told.recv().unwrap().is_empty(), "its card is gone");
    }

    #[test]
    fn answers_that_no_card_gives_arent_taken() {
        let one = |answer| fitting(&two()[..1], vec![answer]);
        assert!(one(chosen(&[2], "")).is_err(), "no such choice");
        assert!(one(chosen(&[0, 1], "")).is_err(), "one only");
        assert!(one(chosen(&[], &"x".repeat(MAX_WRITTEN + 1))).is_err());
        assert!(fitting(&two(), vec![Answer::default()]).is_err());
        let mut fixed = two();
        fixed[0].text = false;
        assert!(fitting(&fixed[..1], vec![chosen(&[], "green")]).is_err());
        assert_eq!(one(chosen(&[0], "  ")), Ok(vec![chosen(&[0], "")]));
    }

    #[test]
    fn a_password_is_never_asked_for() {
        for text in [
            "What is your Password?",
            "Your PIN, please",
            "Paste the API key",
        ] {
            assert!(checked(vec![question(text, &[])]).is_err(), "{text}");
        }
        // One that can be answered by a choice has no field to write it in.
        let manager = question("Which password manager?", &["KeePassXC", "Bitwarden"]);
        assert!(!checked(vec![manager]).unwrap()[0].text);
        let pin = question("Which app should I pin to the dock?", &[]);
        assert!(checked(vec![pin]).unwrap()[0].text);
    }

    #[test]
    fn questions_that_cant_be_shown_or_answered_are_refused() {
        assert!(checked(Vec::new()).is_err());
        assert!(checked(vec![question("Why?", &[]); MAX_QUESTIONS + 1]).is_err());
        assert!(checked(vec![question("  ", &["a"])]).is_err());
        assert!(checked(vec![question("Which?", &["a", " a "])]).is_err());
        assert!(checked(vec![question(&"x".repeat(MAX_QUESTION + 1), &["a"])]).is_err());
        let mut closed = question("Which?", &[]);
        closed.text = false;
        assert!(checked(vec![closed]).is_err());
        assert_eq!(
            checked(vec![question(" Which? ", &["a"])]).unwrap()[0].question,
            "Which?"
        );
    }

    #[test]
    fn what_cant_be_seen_is_written_out_and_a_typed_password_hidden() {
        let (chats, questions, told) = desk();
        let typed = skyarch_tools::Action::Type {
            text: "hunter2".into(),
        };
        chats.judged_secret(1, &typed, true);
        let asked = vec![question("Is hunter2 \u{202e}right?", &["<b>yes</b>"])];
        let waits = wait(&questions, asked);
        let list = told.recv().unwrap();
        let shown = &list[0]["questions"][0];
        let text = shown["question"].as_str().unwrap();
        assert!(!text.contains("hunter2") && text.contains("⟨U+202E⟩"));
        // The shell shows it as it is, never as markup.
        assert_eq!(shown["choices"][0]["label"], "<b>yes</b>");
        questions.close(id(&list[0]), peer()).unwrap();
        waits.join().unwrap();
    }
}
