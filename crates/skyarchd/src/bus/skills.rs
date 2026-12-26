//! Turning skills on and off by hand: `ai.skyarch.Skills1` at `/ai/skyarch/Skills1`, for the settings and the
//! list of skills under the field where the person asks.
//!
//! - `Turn(skill, on)`: returns once it is so. One without tools is turned on by the person's click there; one
//!   with tools shows the card with all it may do first, and waits for their answer (`skills.rs`).
//! - `Instructions()`: what the system agent is told now, the original, and that which the person's was made from
//!   ([`crate::instructions`]); `SetInstructions(text)` has it told that from its next request on.
//!
//! Only skyarch's own windows may call it, as for what else only the person decides ([`super::person`]). What the
//! skills are and which are on is in the files, which those windows read themselves (`skyarch_skills::list`).

use std::sync::Mutex;
use std::sync::mpsc::{self, Sender};

use serde_json::json;
use skyarch_tools::control::{Call, PROTOCOL, Request};
use zbus::message::Header;
use zbus::{fdo, interface};

use super::{POINTER_GUARD, agent_pointed_within, person};
use crate::audit::{Peer, aside};
use crate::server::Job;
use crate::{instructions, skills};

pub const PATH: &str = "/ai/skyarch/Skills1";
#[cfg(test)]
pub const INTERFACE: &str = "ai.skyarch.Skills1";

#[derive(Debug)]
pub struct Skills1 {
    jobs: Mutex<Sender<Job>>,
}

impl Skills1 {
    pub fn new(jobs: Sender<Job>) -> Skills1 {
        Skills1 {
            jobs: Mutex::new(jobs),
        }
    }

    /// Turns on the skill `skill` with the person's consent on a card, however long they take.
    async fn with_a_card(&self, peer: Peer, skill: String) -> Result<(), String> {
        const STOPPING: &str = "the daemon is stopping";
        let (reply, replied) = mpsc::channel();
        let job = Job {
            request: Request {
                v: PROTOCOL,
                id: 0,
                actor: "bus".into(),
                call: Call::Skill { skill, on: true },
            },
            peer,
            reply,
            left: Default::default(),
            asked: None,
            chat: None,
            choice: None,
            place: None,
            attached: Vec::new(),
        };
        let sent = self.jobs.lock().is_ok_and(|jobs| jobs.send(job).is_ok());
        if !sent {
            return Err(STOPPING.into());
        }
        let reply = blocking::unblock(move || replied.recv()).await;
        match reply.map_err(|_| STOPPING)? {
            reply if reply.ok => Ok(()),
            reply => Err(reply.error.unwrap_or_else(|| "it failed".into())),
        }
    }
}

#[interface(name = "ai.skyarch.Skills1")]
impl Skills1 {
    async fn turn(
        &self,
        skill: String,
        on: bool,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        person::decides(&header, connection).await?;
        let peer = super::peer(&header, connection).await?;
        // The click may be the agent's, landing on a window that came up under it.
        let agents = on && agent_pointed_within(POINTER_GUARD);
        let done = {
            let (peer, skill) = (peer.clone(), skill.clone());
            blocking::unblock(move || match agents {
                true => Ok(false),
                false => skills::by_hand(&peer, &skill, on),
            })
            .await
        };
        match done {
            Ok(true) => Ok(()),
            Ok(false) => self
                .with_a_card(peer, skill)
                .await
                .map_err(fdo::Error::Failed),
            Err(why) => Err(fdo::Error::Failed(why)),
        }
    }

    async fn instructions(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<(String, String, String)> {
        person::decides(&header, connection).await?;
        Ok(blocking::unblock(instructions::shown).await)
    }

    async fn set_instructions(
        &self,
        text: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        person::decides(&header, connection).await?;
        // The click may be the agent's, as above, and there is no card for this.
        if agent_pointed_within(POINTER_GUARD) {
            let why = "The agent used the pointer a moment ago. Press Save again.";
            return Err(fdo::Error::Failed(why.into()));
        }
        let peer = super::peer(&header, connection).await?;
        let chars = text.chars().count();
        blocking::unblock(move || instructions::set(&text))
            .await
            .map_err(fdo::Error::Failed)?;
        aside("instructions", Some(&peer), json!({ "chars": chars }));
        Ok(())
    }
}
