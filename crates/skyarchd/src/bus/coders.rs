//! `ai.skyarch.CodingAgents1` at `/ai/skyarch/CodingAgents1`: the developer agents that run in the person's own terminals,
//! whoever started them, and how each stands (`coders.rs`), for the logos in the shell's bar.
//!
//! - `Running` (property): a JSON list, the one started first first. Of each:
//!   - `pid`, `agent`, its ID (`claude-code`), and `name` (`Claude Code`);
//!   - `stands`: `works`, `waits` for the person, `done` and they haven't seen it, `ready`, `failed`, or `unknown`;
//!   - `background`: something else of it runs: a helper, or a command of its own. It may with any of these; one that is
//!     `ready` with it isn't at rest, and has nothing new;
//!   - `window`: Hyprland's address of the window it is in, or null where that can't be told: then `workspace` is the
//!     one that all windows of its terminal are on;
//!   - `front`: its pane is the one that shows in that window; `alone`: nothing but developer agents is in it.
//! - `Show(pid)`: has its pane show in its window, which the shell has given the focus. Only for the shell.
//! - `Turn(word)`: how its own turn goes, and for terminals that keep no reports how it stands, one of
//!   [`skyarch_models::turns::WORDS`]. Only for `skyarch agent turn`, which the
//!   hooks and the plugin of skyarch's package start: it is taken as said of the agent that the caller belongs to, and of
//!   no other.
//!
//! Nothing of what an agent works on is told, nor its folder: who may see that finds it by the process.

use std::sync::{Mutex, MutexGuard, PoisonError};

use zbus::blocking::Connection;
use zbus::message::Header;
use zbus::{fdo, interface};

use super::person;
use crate::coders::Ways;

pub const PATH: &str = "/ai/skyarch/CodingAgents1";

#[derive(Debug, Default)]
pub struct CodingAgents1 {
    shown: Mutex<(String, Ways)>,
}

impl CodingAgents1 {
    fn shown(&self) -> MutexGuard<'_, (String, Ways)> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Tells those that run, and keeps the ways to their panes.
pub fn publish(connection: &Connection, running: String, ways: Ways) -> zbus::Result<()> {
    let server = connection.object_server();
    let object = server.interface::<_, CodingAgents1>(PATH)?;
    let agents = object.get();
    let changed = {
        let mut shown = agents.shown();
        let changed = shown.0 != running;
        *shown = (running, ways);
        changed
    };
    match changed {
        true => zbus::block_on(agents.running_changed(object.signal_emitter())),
        false => Ok(()),
    }
}

#[interface(name = "ai.skyarch.CodingAgents1")]
impl CodingAgents1 {
    /// Those that run, as JSON.
    #[zbus(property)]
    fn running(&self) -> String {
        match &*self.shown().0 {
            "" => "[]".into(),
            running => running.to_owned(),
        }
    }

    /// Has the agent's pane show.
    async fn show(
        &self,
        pid: u32,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        person::decides(&header, connection).await?;
        let way = self.shown().1.get(&u64::from(pid)).copied();
        // One in a terminal that has no panes to choose from.
        let Some(way) = way else { return Ok(()) };
        blocking::unblock(move || way.take())
            .await
            .map_err(fdo::Error::Failed)
    }

    /// How the own turn goes of the agent that started the caller.
    async fn turn(
        &self,
        word: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        let pid = person::of_skyarch(&header, connection).await?;
        // The caller waits, so it still runs and tells whose it is.
        blocking::unblock(move || crate::coders::turn(u64::from(pid), &word)).await;
        Ok(())
    }
}
