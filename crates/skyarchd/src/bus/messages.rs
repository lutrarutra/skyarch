//! What the person sends in the shell's chats (`messages.rs`) on the bus: `ai.skyarch.Messages1` at
//! `/ai/skyarch/Messages1`.
//!
//! - `Send(chat, text, agent, model, effort, attached)` → `(number, waits)`, with the numbers of what is
//!   attached, whose text may then be empty: as `AskIn` of `ai.skyarch.Agent1` where
//!   nothing runs in the chat, `waits` being empty. Otherwise the message waits: for the agent's next `step`, or
//!   for its `end`. The number is the request's, if it becomes one.
//! - `SendWith(…, skills)`: `Send` of a message that calls these skills by name, by their IDs (`/morning-routine`):
//!   whoever answers gets them whole. Each has to be on. `ChangeWith(number, text, skills)` is `Change` so.
//! - `Hold(number)`: the person begins to change it, so it stays. `Change(number, text)` → `waits`: they are
//!   done, and it goes on with this text. `Remove(number)`: they took it back. All three fail once the agent
//!   has it.
//! - `Forget(chat)`: the chat was closed; what waits in it is never sent, and what was attached is deleted.
//! - `Attach(name, file)` → `(number, about, thumb)`: what can be read from `file` is copied, to be
//!   attached to a message (`attachments.rs`). `about` is JSON: its `kind` (`picture`, `pdf` or
//!   `text`), `name`, `bytes`, and a picture's `width` and `height` or a text's `lines`. `thumb` is a small PNG of
//!   a picture. `Detach(numbers)`: the person took them out.
//! - `Told(number, news, request)`: `read` when the agent of `request` has the message, told before the
//!   steps that follow it; `unsent` when it won't be sent, its request having been stopped or its agent
//!   having ended. One that becomes a request itself is told by `Started`.
//!
//! Only the shell that systemd runs may call them, by itself and not a program it started: whoever steers an
//! agent speaks for the person, in a request that may have been given leave for things already. Others ask
//! with `AskIn`, which is always a request of its own.

use std::fs;
use std::io::Read;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::{Value, json};
use zbus::blocking::Connection;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::OwnedFd;
use zbus::{fdo, interface};

use super::{MAX_CHAT, MAX_REQUEST, peer, pictures};
use crate::attachments::{self, Attachment, Kind};
use crate::audit::{Peer, aside};
use crate::chats::Chats;
use crate::messages::{Message, News, Sent, Spoken, When};
use crate::server::{self, Job};
use crate::{harness, numbers};

pub const PATH: &str = "/ai/skyarch/Messages1";

#[derive(Debug)]
pub struct Messages1 {
    jobs: Mutex<Sender<Job>>,
    chats: Arc<Chats>,
}

/// Has the shell told on `connection` what becomes of the messages.
pub fn tell(connection: Connection, chats: &Chats) -> std::io::Result<()> {
    let say = move |number: u32, news: News| {
        let (news, request) = match news {
            News::Read(request) => ("read", request),
            News::Unsent => ("unsent", 0),
        };
        let emitter = SignalEmitter::new(connection.inner(), PATH);
        let told = emitter.and_then(|e| {
            zbus::block_on(async move { Messages1::told(&e, number, news, request).await })
        });
        if let Err(e) = told {
            eprintln!("skyarchd: could not tell the bus of a message: {e}");
        }
    };
    let say = Arc::new(say);
    let (aside, later) = mpsc::channel::<(u32, News)>();
    let tells = say.clone();
    thread::Builder::new()
        .name("messages".into())
        .spawn(move || later.iter().for_each(|(number, news)| tells(number, news)))?;
    let aside = Mutex::new(aside);
    chats
        .messages
        .tell(Box::new(move |number, news| match news {
            // On the request's own thread, before its next step.
            News::Read(_) => say(number, news),
            // A method of the bus may have brought it about, and never waits for what tells the bus.
            News::Unsent => {
                let _ = aside.lock().map(|aside| aside.send((number, news)));
            }
        }));
    Ok(())
}

/// What a message waits for, in the bus's word.
fn waits(when: When) -> &'static str {
    match when {
        When::Step => "step",
        When::End => "end",
    }
}

/// The request of a message that is only what is attached to it.
const ATTACHED: &str = "See what I attached.";

fn text(text: &str, attached: bool) -> Result<&str, String> {
    match text.trim() {
        "" if attached => Ok(ATTACHED),
        "" => Err("the message is empty".into()),
        long if long.len() > MAX_REQUEST => Err("the message is too long".into()),
        text => Ok(text),
    }
}

async fn by_shell(
    what: &str,
    header: &Header<'_>,
    connection: &zbus::Connection,
) -> fdo::Result<Peer> {
    let peer = peer(header, connection).await?;
    match pictures::is_shell(peer.pid, connection).await {
        Ok(true) => Ok(peer),
        _ => {
            aside("message_refused", Some(&peer), json!({ "call": what }));
            let why = "only the running shell sends messages to an agent that works";
            Err(fdo::Error::AccessDenied(why.into()))
        }
    }
}

impl Messages1 {
    pub fn new(jobs: Sender<Job>, chats: Arc<Chats>) -> Messages1 {
        Messages1 {
            jobs: Mutex::new(jobs),
            chats,
        }
    }

    /// Has one that needn't wait asked. What it waits for otherwise.
    fn go(&self, sent: Sent) -> Result<&'static str, String> {
        match sent {
            Sent::Waits(when) => Ok(waits(when)),
            Sent::Ask(message) => {
                let number = message.number;
                let jobs = self.jobs.lock().map(|jobs| jobs.clone());
                if jobs.is_ok_and(|jobs| server::ask(&jobs, &self.chats, *message)) {
                    return Ok("");
                }
                self.chats.messages.over(number);
                Err("the daemon is stopping".into())
            }
        }
    }

    /// Sends `words` in `chat`: to the agent that works there, else as a request. One that was said may come from a
    /// shell that isn't the session's own (`steers` is false): that is always a request.
    #[allow(clippy::too_many_arguments)]
    pub fn send_as(
        &self,
        peer: Peer,
        chat: &str,
        words: &str,
        [agent, model, effort]: [&str; 3],
        attached: &[u32],
        skills: Vec<String>,
        spoken: Option<Spoken>,
        steers: bool,
    ) -> Result<(u32, &'static str), String> {
        let chat = chat.trim();
        if chat.is_empty() || chat.len() > MAX_CHAT {
            return Err(format!("the chat's name is 1 to {MAX_CHAT} bytes"));
        }
        let attached = self.chats.attachments.take(chat, attached)?;
        let text = text(words, !attached.is_empty())?.to_owned();
        let choice = harness::choose_for_chat(chat, agent.trim(), model, effort)?;
        if let Ok(choice) = &choice {
            attachments::can_have(choice.agent, &attached)?;
        }
        crate::skills::may_call(&skills)?;
        let number = numbers::next();
        let message = Message {
            number,
            chat: chat.to_owned(),
            text,
            attached,
            skills,
            peer,
            choice: Some(choice),
            spoken,
        };
        let sent = if steers {
            self.chats.messages.send(message)?
        } else {
            let messages = &self.chats.messages;
            messages.begins(number, &message.chat, &message.choice);
            Sent::Ask(Box::new(message))
        };
        Ok((number, self.go(sent)?))
    }

    fn changed(
        &self,
        number: u32,
        words: &str,
        skills: Vec<String>,
    ) -> Result<&'static str, String> {
        let messages = &self.chats.messages;
        let attached = !messages.attached(number).is_empty();
        let text = text(words, attached)?;
        crate::skills::may_call(&skills)?;
        let changed = messages.change(number, text, skills);
        self.go(changed.ok_or_else(had)?)
    }
}

/// An attachment, for the shell.
fn about(attachment: &Attachment) -> Value {
    let mut about = attachment.record();
    about["name"] = json!(attachment.name);
    match attachment.kind {
        Kind::Picture(_, width, height) => {
            (about["width"], about["height"]) = (json!(width), json!(height));
        }
        Kind::Text(lines) => about["lines"] = json!(lines),
        Kind::Pdf => {}
    }
    about
}

/// Why nothing can be done about a message any more.
fn had() -> String {
    "the agent has this message already".into()
}

fn done(here: bool) -> fdo::Result<()> {
    here.then_some(()).ok_or_else(|| fdo::Error::Failed(had()))
}

#[interface(name = "ai.skyarch.Messages1")]
impl Messages1 {
    #[allow(clippy::too_many_arguments)]
    async fn send(
        &self,
        chat: String,
        text: String,
        agent: String,
        model: String,
        effort: String,
        attached: Vec<u32>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<(u32, String)> {
        let peer = by_shell("send", &header, connection).await?;
        let who = [agent.as_str(), &model, &effort];
        self.send_as(peer, &chat, &text, who, &attached, Vec::new(), None, true)
            .map(|(number, waits)| (number, waits.to_owned()))
            .map_err(fdo::Error::Failed)
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_with(
        &self,
        chat: String,
        text: String,
        agent: String,
        model: String,
        effort: String,
        attached: Vec<u32>,
        skills: Vec<String>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<(u32, String)> {
        let peer = by_shell("send_with", &header, connection).await?;
        let who = [agent.as_str(), &model, &effort];
        self.send_as(peer, &chat, &text, who, &attached, skills, None, true)
            .map(|(number, waits)| (number, waits.to_owned()))
            .map_err(fdo::Error::Failed)
    }

    async fn hold(
        &self,
        number: u32,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        by_shell("hold", &header, connection).await?;
        done(self.chats.messages.hold(number))
    }

    async fn change(
        &self,
        number: u32,
        text: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<String> {
        by_shell("change", &header, connection).await?;
        self.changed(number, &text, Vec::new())
            .map(str::to_owned)
            .map_err(fdo::Error::Failed)
    }

    async fn change_with(
        &self,
        number: u32,
        text: String,
        skills: Vec<String>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<String> {
        by_shell("change_with", &header, connection).await?;
        self.changed(number, &text, skills)
            .map(str::to_owned)
            .map_err(fdo::Error::Failed)
    }

    async fn remove(
        &self,
        number: u32,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        by_shell("remove", &header, connection).await?;
        let attached = self.chats.messages.attached(number);
        let removed = self.chats.messages.remove(number);
        if removed {
            let numbers: Vec<u32> = attached.iter().map(|a| a.number).collect();
            self.chats.attachments.drop(&numbers);
        }
        done(removed)
    }

    async fn forget(
        &self,
        chat: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        by_shell("forget", &header, connection).await?;
        self.chats.messages.forget(&chat);
        self.chats.attachments.forget(&chat);
        Ok(())
    }

    async fn attach(
        &self,
        name: String,
        file: OwnedFd,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<(u32, String, Vec<u8>)> {
        let peer = by_shell("attach", &header, connection).await?;
        let chats = self.chats.clone();
        // Reading it, and a picture's pixels, takes a while.
        blocking::unblock(move || {
            let mut bytes = Vec::new();
            fs::File::from(std::os::fd::OwnedFd::from(file))
                .take(attachments::MOST_PICTURE + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("it can't be read: {e}"))?;
            let attached = chats.attachments.attach(peer.pid, &name, bytes);
            attached.map(|(attachment, thumb)| {
                (attachment.number, about(&attachment).to_string(), thumb)
            })
        })
        .await
        .map_err(fdo::Error::Failed)
    }

    async fn detach(
        &self,
        numbers: Vec<u32>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        by_shell("detach", &header, connection).await?;
        self.chats.attachments.drop(&numbers);
        Ok(())
    }

    /// What became of the message `number`: see the module's documentation.
    #[zbus(signal)]
    async fn told(
        emitter: &SignalEmitter<'_>,
        number: u32,
        news: &str,
        request: u32,
    ) -> zbus::Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn me() -> Peer {
        Peer {
            pid: std::process::id(),
            exe: None,
        }
    }

    #[test]
    fn a_message_is_asked_where_nothing_runs_and_waits_where_something_does() {
        let (jobs, asked) = mpsc::channel();
        let chats = Arc::<Chats>::default();
        let messages = Messages1::new(jobs, chats.clone());
        let own = ["skyarch", "local/qwen", ""];
        let send = |text: &str| {
            messages.send_as(me(), "chat-steered", text, own, &[], Vec::new(), None, true)
        };
        let (first, waits) = send(" open the notes ").unwrap();
        assert_eq!(waits, "");
        let job = asked.try_recv().unwrap();
        assert_eq!(
            (job.asked, job.chat.as_deref()),
            (Some(first), Some("chat-steered"))
        );
        // It can be stopped before it has begun.
        assert!(chats.stop(first));
        let (second, waits) = send("in dark").unwrap();
        assert_eq!(waits, "step");
        assert!(second != first && asked.try_recv().is_err());
        assert_eq!(messages.changed(second, "in light", Vec::new()), Ok("step"));
        assert!(messages.changed(second, " ", Vec::new()).is_err() && send("").is_err());
        assert!(send(&"a".repeat(MAX_REQUEST + 1)).is_err());
        // Its request over, it is the next, as it was changed.
        let next = chats.messages.over(first).next.unwrap();
        assert_eq!((next.number, &*next.text), (second, "in light"));
        assert!(messages.changed(second, "too late", Vec::new()).is_err());
    }

    #[test]
    fn a_message_may_be_only_what_is_attached() {
        let (jobs, asked) = mpsc::channel();
        let dir = tempfile::tempdir().unwrap();
        let mut chats = Arc::<Chats>::default();
        Arc::get_mut(&mut chats).unwrap().attachments = attachments::for_test(dir.path());
        let messages = Messages1::new(jobs, chats.clone());
        let attach = |bytes: &[u8]| {
            let attached = chats
                .attachments
                .attach(me().pid, "notes.txt", bytes.to_vec());
            attached.unwrap().0
        };
        let notes = attach(b"one\ntwo\n");
        assert_eq!(
            about(&notes),
            json!({ "kind": "text", "bytes": 8, "name": "notes.txt", "lines": 2 })
        );
        let send = |agent: &str, text: &str, attached: &[u32]| {
            messages.send_as(
                me(),
                "chat-attached",
                text,
                [agent, "", ""],
                attached,
                Vec::new(),
                None,
                true,
            )
        };
        // One that was taken out, or never was.
        assert!(
            send("skyarch", "read it", &[u32::MAX])
                .unwrap_err()
                .contains("attach it again")
        );
        let (first, _) = send("skyarch", " ", &[notes.number]).unwrap();
        let job = asked.try_recv().unwrap();
        assert_eq!(job.attached, [notes]);
        // What waits keeps its own as it is changed, also to nothing but that.
        let more = attach(b"three");
        let (second, _) = send("skyarch", "and this", &[more.number]).unwrap();
        assert!(messages.changed(second, "", Vec::new()).is_ok());
        let next = chats.messages.over(first).next.unwrap();
        assert_eq!((next.attached, &*next.text), (vec![more], ATTACHED));
    }
}
