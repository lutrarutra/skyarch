//! The agent's questions (`questions.rs`) on the bus: `ai.skyarch.Questions1` at
//! `/ai/skyarch/Questions1`, for the shell's card.
//!
//! - `Asked` (property): the cards that wait, oldest first, as a JSON list of `id`, `request`, `chat`,
//!   `workspace`, `goal` and `questions`, each with `question`, `heading`, `choices` (`label` and
//!   `about`), `several` (more than one may be picked) and `text` (it takes text).
//! - `Answer(id, answers)`: every question's answer at once, as a JSON list in their order, each with
//!   `chosen` (places in the list of choices) and `text`; one without either was skipped.
//! - `Close(id)`: the person closed the card without answering.
//!
//! Only the shell that systemd runs may call them, by itself and not a program it started: the agent
//! has terminals to work in, and must not answer itself. Nor are answers taken right after an agent's
//! own click, or on a locked screen.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use serde_json::{Value, json};
use zbus::blocking::Connection;
use zbus::message::Header;
use zbus::{fdo, interface};

use super::{POINTER_GUARD, agent_pointed_within, peer, pictures};
use crate::audit::{Peer, aside};
use crate::away::Locked;
use crate::questions::{Answer, Questions};

pub const PATH: &str = "/ai/skyarch/Questions1";
/// The longest answers taken, in bytes: every question's longest text, in characters of four.
const MAX_ANSWERS: usize = 80 * 1024;

#[derive(Debug)]
pub struct Questions1 {
    asked: Mutex<String>,
    questions: Questions,
    locked: Locked,
}

impl Questions1 {
    pub fn new(questions: Questions, locked: Locked) -> Questions1 {
        Questions1 {
            asked: Mutex::new("[]".into()),
            questions,
            locked,
        }
    }

    /// What the property says, for a moment: not to be held while anything is told or waited for.
    fn shown(&self) -> MutexGuard<'_, String> {
        self.asked.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Refuses answers that nobody can have given now. The error says why.
    fn by_hand(&self) -> Result<(), String> {
        if agent_pointed_within(POINTER_GUARD) {
            return Err("the agent has just used the pointer itself: click again".into());
        }
        self.locked.may_approve(Instant::now())?;
        Ok(())
    }
}

async fn by_shell(peer: &Peer, connection: &zbus::Connection) -> Result<(), String> {
    match pictures::is_shell(peer.pid, connection).await {
        Ok(true) => Ok(()),
        _ => Err("only the running shell answers".into()),
    }
}

/// Tells the cards that wait.
pub fn publish(connection: &Connection, list: &[Value]) -> zbus::Result<()> {
    let object = connection
        .object_server()
        .interface::<_, Questions1>(PATH)?;
    let questions = object.get();
    *questions.shown() = json!(list).to_string();
    zbus::block_on(questions.asked_changed(object.signal_emitter()))
}

fn refused(id: u32, peer: &Peer, why: String) -> fdo::Error {
    let fields = json!({ "questions": id, "error": why });
    aside("questions_answer_refused", Some(peer), fields);
    fdo::Error::Failed(why)
}

fn read(answers: &str) -> Result<Vec<Answer>, String> {
    if answers.len() > MAX_ANSWERS {
        return Err("the answers are too long".into());
    }
    // Not what serde says, which may hold the words.
    serde_json::from_str(answers).map_err(|_| "those aren't answers".into())
}

#[interface(name = "ai.skyarch.Questions1")]
impl Questions1 {
    /// The cards that wait, as JSON.
    #[zbus(property)]
    fn asked(&self) -> String {
        self.shown().clone()
    }

    /// The person sent their answers to the card `id`.
    async fn answer(
        &self,
        id: u32,
        answers: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        let peer = peer(&header, connection).await?;
        let taken = by_shell(&peer, connection)
            .await
            .and_then(|()| self.by_hand())
            .and_then(|()| read(&answers))
            .and_then(|given| self.questions.answer(id, given, peer.clone()));
        taken.map_err(|why| refused(id, &peer, why))
    }

    /// The person closed the card `id`.
    async fn close(
        &self,
        id: u32,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        let peer = peer(&header, connection).await?;
        let taken = by_shell(&peer, connection)
            .await
            .and_then(|()| self.questions.close(id, peer.clone()));
        taken.map_err(|why| refused(id, &peer, why))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_read_and_nothing_else_is() {
        let given = read(r#"[{"chosen":[1],"text":"dark"},{}]"#).unwrap();
        assert_eq!(given[0].chosen, [1]);
        assert_eq!(given[0].text, "dark");
        assert_eq!(given[1], Answer::default());
        let why = read(r#"[{"chosen":"hunter2"}]"#).unwrap_err();
        assert!(!why.contains("hunter2"));
        assert!(read(r#"[{"approved":true}]"#).is_err());
        assert!(read(&" ".repeat(MAX_ANSWERS + 1)).is_err());
    }
}
