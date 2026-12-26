//! What the person writes in a chat whose agent is still working (docs/architecture.md, "Messages while
//! an agent works").
//!
//! A message waits here, the same for every agent, and can be changed or removed until the agent has it.
//! It is handed over at the agent's next step, where the agent takes it then ([`steers`]), and belongs to
//! the request that runs. One that is still here as the request ends becomes the chat's next request.
//! After a stop none goes by itself: the shell keeps what waited as not sent.
//!
//! Nothing here waits, or tells anything while it holds its lock.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use crate::attachments::{Attachment, mentioned};
use crate::audit::Peer;
use crate::desktop;
use crate::harness::ChatChoice;

/// The most messages that wait in one chat.
const MAX_WAITING: usize = 16;
/// How long after a request a stop meant for it also stops the message that went on from it: the person
/// saw the request run when they reached for the button.
const JUST_FOLLOWED: Duration = Duration::from_secs(2);

/// Who answers in a chat, or why nobody can, as [`crate::server::Job`] has it.
pub type Chosen = Option<Result<ChatChoice, String>>;

/// The message `number`, and what is to become of it. Each number is one of the requests' own
/// ([`crate::numbers`]): the one it has as a request, if it becomes one.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub number: u32,
    pub chat: String,
    pub text: String,
    /// What came with it.
    pub attached: Vec<Attachment>,
    pub peer: Peer,
    /// The skills it calls by name, by their IDs: whoever answers it gets them.
    pub skills: Vec<String>,
    /// Who answers it, as chosen when it was sent.
    pub choice: Chosen,
    /// It was said, not typed.
    pub spoken: Option<Spoken>,
}

/// What is known of a message that was said.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Spoken {
    /// Where the person was when they began to, for one that is asked at once.
    pub place: Option<Box<desktop::Place>>,
}

/// Where a message is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// It goes with the next step, or as the next request.
    Waits,
    /// The person is changing it: it stays, and those after it go.
    Held,
    /// Given to the agent of this request, which hasn't said yet that it has it.
    Handed(u32),
}

/// When a message that waits is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// At the agent's next step.
    Step,
    /// Once the agent is done.
    End,
}

/// What becomes of a message that was sent.
#[derive(Debug, PartialEq)]
pub enum Sent {
    /// Nothing runs in its chat: it is to be asked now.
    Ask(Box<Message>),
    Waits(When),
}

/// What is told of a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum News {
    /// The agent of this request has it.
    Read(u32),
    /// It isn't sent any more: its request was stopped.
    Unsent,
}

/// What a request leaves as it ends.
#[derive(Debug, Default, PartialEq)]
pub struct Over {
    /// The chat's next request.
    pub next: Option<Message>,
    /// Those that its agent never said it had.
    pub unsent: Vec<u32>,
}

/// A request in a chat.
#[derive(Debug)]
struct Running {
    request: u32,
    chat: String,
    choice: Chosen,
    /// The messages its agent has read.
    read: Vec<String>,
}

/// The request `next`, which went on from `before` by itself.
#[derive(Debug)]
struct Followed {
    before: u32,
    next: u32,
    at: Instant,
}

#[derive(Debug, Default)]
struct Kept {
    running: Vec<Running>,
    waiting: Vec<(Message, Place)>,
    followed: Vec<Followed>,
}

type Tell = Box<dyn Fn(u32, News) + Send + Sync>;

/// See the module's documentation.
#[derive(Default)]
pub struct Messages {
    kept: Mutex<Kept>,
    tell: OnceLock<Tell>,
    spoken: OnceLock<Box<dyn Fn(u32) + Send + Sync>>,
}

impl std::fmt::Debug for Messages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Messages")
    }
}

/// Whether the agent `id` takes a message while it works. Antigravity has no way to.
pub fn steers(id: &str) -> bool {
    id != skyarch_models::antigravity::ID
}

/// Several messages as one text.
pub fn joined(messages: &[Message]) -> String {
    let texts: Vec<&str> = messages.iter().map(|m| m.text.as_str()).collect();
    texts.join("\n\n")
}

/// A request in the user's words and what they `added` while it ran.
pub fn with_added(request: &str, added: &[String]) -> String {
    added.iter().fold(request.to_owned(), |text, more| {
        format!("{text}\n\nThe user added, while it was being done: {more}")
    })
}

impl Message {
    /// It is asked later than it was sent: it begins where the person is by then, as every request does.
    fn waited(&mut self) {
        if let Some(spoken) = &mut self.spoken {
            spoken.place = None;
        }
    }
}

impl Messages {
    /// Has what becomes of the messages told. Called on the thread that brought it about, so that a
    /// message is told as read before the steps that follow it.
    pub fn tell(&self, tell: Tell) {
        let _ = self.tell.set(tell);
    }

    /// Has `heard` told of each request whose agent has read a message that was said: what comes of it is an
    /// answer to that, too.
    pub fn when_spoken(&self, heard: Box<dyn Fn(u32) + Send + Sync>) {
        let _ = self.spoken.set(heard);
    }

    fn told(&self, numbers: impl IntoIterator<Item = u32>, news: News) {
        if let Some(tell) = self.tell.get() {
            numbers.into_iter().for_each(|number| tell(number, news));
        }
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Request `request` is to run in `chat`: what is sent there from now on waits for it.
    pub fn begins(&self, request: u32, chat: &str, choice: &Chosen) {
        self.kept().begins(request, chat, choice);
    }

    /// The person sent `message`.
    pub fn send(&self, message: Message) -> Result<Sent, String> {
        let mut kept = self.kept();
        kept.forget_the_gone();
        let chat = message.chat.as_str();
        if kept.running.iter().all(|r| r.chat != chat) {
            kept.begins(message.number, chat, &message.choice);
            return Ok(Sent::Ask(Box::new(message)));
        }
        if kept.waiting.iter().filter(|(m, _)| m.chat == chat).count() >= MAX_WAITING {
            return Err(format!("{MAX_WAITING} messages wait in this chat already"));
        }
        let when = kept.when(&message);
        kept.waiting.push((message, Place::Waits));
        Ok(Sent::Waits(when))
    }

    /// The person begins to change the message `number`, which stays until they are done. False: the agent
    /// has it already, or it is gone.
    pub fn hold(&self, number: u32) -> bool {
        match self.kept().still_here(number) {
            Some((_, place)) => {
                *place = Place::Held;
                true
            }
            None => false,
        }
    }

    /// The person is done changing it: it says `text`, and calls `skills`. `None` when the agent has it already.
    pub fn change(&self, number: u32, text: &str, skills: Vec<String>) -> Option<Sent> {
        let mut kept = self.kept();
        let (message, place) = kept.still_here(number)?;
        text.clone_into(&mut message.text);
        message.skills = skills;
        *place = Place::Waits;
        let mut message = message.clone();
        if kept.running.iter().any(|r| r.chat == message.chat) {
            return Some(Sent::Waits(kept.when(&message)));
        }
        // Its chat's request ended meanwhile.
        kept.waiting.retain(|(m, _)| m.number != number);
        message.waited();
        kept.begins(number, &message.chat, &message.choice);
        Some(Sent::Ask(Box::new(message)))
    }

    /// What is attached to the message `number`, while it waits.
    pub fn attached(&self, number: u32) -> Vec<Attachment> {
        let mut kept = self.kept();
        let message = kept.still_here(number);
        message.map(|(m, _)| m.attached.clone()).unwrap_or_default()
    }

    /// The person took the message back. False when the agent has it already.
    pub fn remove(&self, number: u32) -> bool {
        let mut kept = self.kept();
        let here = kept.still_here(number).is_some();
        if here {
            kept.waiting.retain(|(m, _)| m.number != number);
        }
        here
    }

    /// The person closed `chat`: what waits there is never sent.
    pub fn forget(&self, chat: &str) {
        let mut kept = self.kept();
        kept.waiting
            .retain(|(m, place)| m.chat != chat || matches!(place, Place::Handed(_)));
    }

    /// The person stopped `request`: what waits in its chat isn't sent.
    pub fn stop(&self, request: u32) {
        let gone = {
            let mut kept = self.kept();
            let Some(running) = kept.running.iter().find(|r| r.request == request) else {
                return;
            };
            let chat = running.chat.clone();
            let goes = |(m, place): &(Message, Place)| {
                m.chat == chat && !matches!(place, Place::Handed(_))
            };
            let gone = kept
                .waiting
                .iter()
                .filter(|m| goes(m))
                .map(|(m, _)| m.number);
            let gone: Vec<u32> = gone.collect();
            kept.waiting.retain(|m| !goes(m));
            gone
        };
        self.told(gone, News::Unsent);
    }

    /// The request that went on from `request` a moment ago, which a stop of `request` is meant for.
    pub fn just_followed(&self, request: u32) -> Option<u32> {
        let kept = self.kept();
        let mut followed = kept.followed.iter();
        let followed = followed.find(|f| f.before == request)?;
        (followed.at.elapsed() < JUST_FOLLOWED).then_some(followed.next)
    }

    /// The agent of `request` is at a step where it takes messages: those for it, in order. They can't be
    /// changed any more; [`Messages::read`] or [`Messages::back`] says how that went. One for another
    /// agent or model, chosen since, waits for the end, and so do those after it.
    pub fn hand(&self, request: u32) -> Vec<Message> {
        let mut kept = self.kept();
        kept.forget_the_gone();
        let Some(running) = kept.running.iter().find(|r| r.request == request) else {
            return Vec::new();
        };
        let (chat, choice) = (running.chat.clone(), running.choice.clone());
        let mut handed = Vec::new();
        for (message, place) in kept.waiting.iter_mut().filter(|(m, _)| m.chat == chat) {
            match place {
                Place::Held => continue,
                // One at a time: what was handed before comes first.
                Place::Handed(_) => break,
                Place::Waits if message.choice != choice => break,
                Place::Waits => *place = Place::Handed(request),
            }
            handed.push(message.clone());
        }
        handed
    }

    /// The agent of `request` has what was handed to it.
    pub fn read(&self, request: u32) {
        let read: Vec<Message> = {
            let mut kept = self.kept();
            let read = kept.take_handed(request);
            if let Some(running) = kept.running.iter_mut().find(|r| r.request == request) {
                let words = read.iter().map(|m| mentioned(&m.text, &m.attached));
                running.read.extend(words);
            }
            read
        };
        self.told(read.iter().map(|m| m.number), News::Read(request));
        if read.iter().any(|m| m.spoken.is_some())
            && let Some(heard) = self.spoken.get()
        {
            heard(request);
        }
    }

    /// The agent of `request` didn't take what was handed to it: it waits again.
    pub fn back(&self, request: u32) {
        for (_, place) in &mut self.kept().waiting {
            if *place == Place::Handed(request) {
                *place = Place::Waits;
            }
        }
    }

    /// What the agent of `request` read while it ran.
    pub fn read_in(&self, request: u32) -> Vec<String> {
        let kept = self.kept();
        let running = kept.running.iter().find(|r| r.request == request);
        running.map(|r| r.read.clone()).unwrap_or_default()
    }

    /// `request` ended, or never began. Its chat's next message runs from here on, if there is one and
    /// nothing else runs there.
    pub fn over(&self, request: u32) -> Over {
        let mut kept = self.kept();
        kept.forget_the_gone();
        let unsent = kept.take_handed(request);
        let mut over = Over {
            next: None,
            unsent: unsent.into_iter().map(|m| m.number).collect(),
        };
        let Some(at) = kept.running.iter().position(|r| r.request == request) else {
            return over;
        };
        let chat = kept.running.remove(at).chat;
        if kept.running.iter().any(|r| r.chat == chat) {
            return over;
        }
        let first = |(m, place): &(Message, Place)| m.chat == chat && *place == Place::Waits;
        if let Some(at) = kept.waiting.iter().position(first) {
            let (mut message, _) = kept.waiting.remove(at);
            message.waited();
            kept.begins(message.number, &chat, &message.choice);
            kept.followed.retain(|f| f.at.elapsed() < JUST_FOLLOWED);
            kept.followed.push(Followed {
                before: request,
                next: message.number,
                at: Instant::now(),
            });
            over.next = Some(message);
        }
        over
    }

    /// Tells that these aren't sent.
    pub fn unsent(&self, numbers: Vec<u32>) {
        self.told(numbers, News::Unsent);
    }
}

impl Kept {
    fn begins(&mut self, request: u32, chat: &str, choice: &Chosen) {
        if self.running.iter().all(|r| r.request != request) {
            self.running.push(Running {
                request,
                chat: chat.to_owned(),
                choice: choice.clone(),
                read: Vec::new(),
            });
        }
    }

    /// The message `number`, if no agent was given it.
    fn still_here(&mut self, number: u32) -> Option<&mut (Message, Place)> {
        let here = |(m, place): &&mut (Message, Place)| {
            m.number == number && !matches!(place, Place::Handed(_))
        };
        self.waiting.iter_mut().find(here)
    }

    fn take_handed(&mut self, request: u32) -> Vec<Message> {
        let handed = |(_, place): &mut (Message, Place)| *place == Place::Handed(request);
        let taken = self.waiting.extract_if(.., handed);
        taken.map(|(message, _)| message).collect()
    }

    fn when(&self, message: &Message) -> When {
        let running = self.running.iter().find(|r| r.chat == message.chat);
        let steers = running.is_some_and(|r| {
            let choice = r.choice.as_ref().and_then(|c| c.as_ref().ok());
            r.choice == message.choice && choice.is_some_and(|c| steers(c.agent.id))
        });
        match steers {
            true => When::Step,
            false => When::End,
        }
    }

    /// What a shell left that is gone, with its chats, isn't sent: nobody would see it go.
    fn forget_the_gone(&mut self) {
        self.waiting.retain(|(m, place)| {
            matches!(place, Place::Handed(_))
                || Path::new("/proc").join(m.peer.pid.to_string()).exists()
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    type Told = Arc<Mutex<Vec<(u32, News)>>>;

    fn chosen(agent: &str) -> Chosen {
        Some(Ok(ChatChoice {
            agent: skyarch_models::agents::Agent::find(agent).unwrap(),
            model: None,
            effort: None,
        }))
    }

    fn message(number: u32, agent: &str) -> Message {
        Message {
            number,
            chat: "a".into(),
            text: format!("message {number}"),
            attached: Vec::new(),
            skills: Vec::new(),
            peer: Peer {
                pid: std::process::id(),
                exe: None,
            },
            choice: chosen(agent),
            spoken: None,
        }
    }

    /// With request 1 of Claude Code's running in the chat `a`, and what is told.
    fn busy() -> (Messages, Told) {
        let messages = Messages::default();
        let told = Told::default();
        let tells = told.clone();
        messages.tell(Box::new(move |number, news| {
            tells.lock().unwrap().push((number, news));
        }));
        let sent = messages.send(message(1, "claude-code")).unwrap();
        assert!(matches!(sent, Sent::Ask(m) if m.number == 1));
        (messages, told)
    }

    fn waits(messages: &Messages, number: u32) {
        let sent = messages.send(message(number, "claude-code")).unwrap();
        assert_eq!(sent, Sent::Waits(When::Step));
    }

    fn numbers(messages: &[Message]) -> Vec<u32> {
        messages.iter().map(|m| m.number).collect()
    }

    #[test]
    fn two_messages_at_once_go_in_order_with_the_next_step() {
        let (messages, told) = busy();
        waits(&messages, 2);
        waits(&messages, 3);
        let handed = messages.hand(1);
        assert_eq!(numbers(&handed), [2, 3]);
        assert_eq!(joined(&handed), "message 2\n\nmessage 3");
        // Neither again, nor changed, nor taken back.
        assert!(messages.hand(1).is_empty());
        assert!(!messages.hold(2) && !messages.remove(3));
        assert_eq!(messages.change(2, "other", Vec::new()), None);
        messages.read(1);
        assert_eq!(
            *told.lock().unwrap(),
            [(2, News::Read(1)), (3, News::Read(1))]
        );
        assert_eq!(messages.read_in(1), ["message 2", "message 3"]);
        assert_eq!(messages.over(1), Over::default());
    }

    #[test]
    fn what_was_said_steers_as_what_was_typed_and_is_told_as_said() {
        let (messages, told) = busy();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let hears = heard.clone();
        messages.when_spoken(Box::new(move |request| hears.lock().unwrap().push(request)));
        let place = Some(Box::default());
        let said = |number| Message {
            spoken: Some(Spoken {
                place: place.clone(),
            }),
            ..message(number, "claude-code")
        };
        waits(&messages, 2);
        messages.hand(1);
        messages.read(1);
        assert!(heard.lock().unwrap().is_empty(), "that one was typed");
        assert_eq!(messages.send(said(3)), Ok(Sent::Waits(When::Step)));
        assert!(messages.hold(3));
        messages.change(3, "in green", Vec::new());
        messages.hand(1);
        messages.read(1);
        assert_eq!(*heard.lock().unwrap(), [1]);
        // One that comes too late is the next request, still as said, where the person is then.
        messages.send(said(4)).unwrap();
        let next = messages.over(1).next.unwrap();
        assert_eq!(next.spoken, Some(Spoken { place: None }));
        messages.send(said(5)).unwrap();
        messages.stop(4);
        assert_eq!(told.lock().unwrap().last(), Some(&(5, News::Unsent)));
        assert_eq!(messages.over(4), Over::default());
        // Where nothing runs, it is asked at once.
        assert!(
            matches!(messages.send(said(6)), Ok(Sent::Ask(m)) if m.spoken.as_ref().is_some_and(|s| s.place == place))
        );
    }

    #[test]
    fn one_that_lost_the_race_with_the_end_is_the_next_request_once() {
        let (messages, told) = busy();
        waits(&messages, 2);
        waits(&messages, 3);
        assert_eq!(messages.hand(1).len(), 2);
        // The agent said it was done already.
        messages.back(1);
        let over = messages.over(1);
        assert_eq!(over.next.unwrap().number, 2);
        assert!(over.unsent.is_empty() && told.lock().unwrap().is_empty());
        // The other goes with it, or after it.
        assert_eq!(numbers(&messages.hand(2)), [3]);
        messages.back(2);
        assert_eq!(messages.over(2).next.unwrap().number, 3);
        assert_eq!(messages.over(3), Over::default());
        // What is sent now is asked at once.
        let sent = messages.send(message(4, "pi")).unwrap();
        assert!(matches!(sent, Sent::Ask(_)));
    }

    #[test]
    fn nothing_that_waits_goes_after_a_stop() {
        let (messages, told) = busy();
        waits(&messages, 2);
        waits(&messages, 3);
        assert!(messages.hold(3));
        messages.stop(1);
        assert_eq!(
            *told.lock().unwrap(),
            [(2, News::Unsent), (3, News::Unsent)]
        );
        assert!(messages.hand(1).is_empty());
        // One written after it was, does.
        waits(&messages, 4);
        assert_eq!(messages.over(1).next.unwrap().number, 4);
        // A stop that came as the next had just begun is meant for it too.
        assert_eq!(messages.just_followed(1), Some(4));
        assert_eq!(messages.just_followed(4), None);
    }

    #[test]
    fn one_whose_agent_died_before_it_said_it_had_it_isnt_sent_twice() {
        let (messages, _) = busy();
        waits(&messages, 2);
        waits(&messages, 3);
        assert!(messages.hold(3));
        assert_eq!(numbers(&messages.hand(1)), [2]);
        let over = messages.over(1);
        assert_eq!((over.next, over.unsent), (None, vec![2]));
        // The one being changed goes once that is done.
        let Some(Sent::Ask(changed)) = messages.change(3, "rather this", vec!["focus".into()])
        else {
            panic!("nothing runs there");
        };
        assert_eq!((changed.number, &*changed.text), (3, "rather this"));
        assert_eq!(messages.over(3), Over::default());
    }

    #[test]
    fn one_that_is_changed_or_removed_goes_so_or_not_at_all() {
        let (messages, _) = busy();
        for number in 2..5 {
            waits(&messages, number);
        }
        assert!(messages.hold(2));
        assert!(messages.remove(3) && !messages.remove(3));
        // Those after one that is being changed don't wait for it.
        assert_eq!(numbers(&messages.hand(1)), [4]);
        messages.read(1);
        assert_eq!(
            messages.change(2, "new", Vec::new()),
            Some(Sent::Waits(When::Step))
        );
        assert_eq!(messages.hand(1)[0].text, "new");
    }

    #[test]
    fn a_closed_chat_sends_nothing_more_and_another_isnt_touched() {
        let (messages, _) = busy();
        messages.begins(10, "b", &chosen("codex"));
        waits(&messages, 2);
        let other = Message {
            chat: "b".into(),
            ..message(11, "codex")
        };
        assert_eq!(messages.send(other), Ok(Sent::Waits(When::Step)));
        messages.forget("a");
        assert_eq!(messages.over(1), Over::default());
        assert_eq!(messages.over(10).next.unwrap().number, 11);
    }

    #[test]
    fn one_for_another_agent_or_for_one_that_cant_waits_for_the_end() {
        let (messages, _) = busy();
        let to_codex = messages.send(message(2, "codex"));
        assert_eq!(to_codex, Ok(Sent::Waits(When::End)));
        waits(&messages, 3);
        // In order: the last doesn't overtake it.
        assert!(messages.hand(1).is_empty());
        assert_eq!(messages.over(1).next.unwrap().number, 2);
        messages.begins(20, "c", &chosen("antigravity"));
        let more = Message {
            chat: "c".into(),
            ..message(21, "antigravity")
        };
        assert_eq!(messages.send(more), Ok(Sent::Waits(When::End)));
    }

    #[test]
    fn what_a_shell_left_that_is_gone_isnt_sent() {
        let (messages, _) = busy();
        let gone = Message {
            peer: Peer {
                pid: u32::MAX,
                exe: None,
            },
            ..message(2, "claude-code")
        };
        messages.send(gone).unwrap();
        assert!(messages.hand(1).is_empty());
        assert_eq!(messages.over(1), Over::default());
    }

    #[test]
    fn not_more_wait_than_may() {
        let (messages, _) = busy();
        for number in 0..MAX_WAITING as u32 {
            waits(&messages, 10 + number);
        }
        assert!(messages.send(message(99, "claude-code")).is_err());
    }

    #[test]
    fn what_was_added_is_told_apart() {
        assert_eq!(with_added("open it", &[]), "open it");
        let all = with_added("open it", &["in dark".into()]);
        assert_eq!(
            all,
            "open it\n\nThe user added, while it was being done: in dark"
        );
    }
}
