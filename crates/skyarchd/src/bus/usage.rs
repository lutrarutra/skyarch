//! `ai.skyarch.AgentUsage1` at `/ai/skyarch/AgentUsage1`: what the agents' accounts may still use,
//! and what their paid requests cost. (How much the user uses their apps is something else:
//! `skyarch usage`.)
//!
//! Times are seconds since 1970, percentages 0 to 100 (or more), and a field that is absent or null
//! wasn't reported: it isn't 0.
//!
//! - `Limits` (property, JSON): for each harness agent `agent` (its ID), `name`, and
//!   - `billing`: `subscription`, `pay-per-use` (an API key or a cloud platform: no limits, see
//!     `Spend`), `signed-out`, or `unknown` when it was never read;
//!   - `plan`, in words; `read_at`, the last reading; `reading`, whether one is being made;
//!     `error`, why the last one failed (the readings before it are kept);
//!   - `limits`: whatever limits the provider reports, zero or more, in its order. Each has an
//!     `id`, a `label` for people, and any of `window_minutes`, `covers` (`{kind, name}`: one model
//!     or feature; absent: everything), `used_percent`, the amounts `used`, `max` and `left` in
//!     `unit` (`credits`, `USD`, …), `unlimited`, `beyond_plan` (drawn on only once the plan's own
//!     are used up), `resets_at`, `has_reset`, `read_at`, and a `state`: `ok`, `near`, `reached` or
//!     `unknown`.
//!     Show each by its label; no kind of limit is certain to be there, and new ones may come;
//!   - `tightest`: the ID of the one closest to running out, to show where there is room for one.
//!
//!   A limit that has reset since it was read says `has_reset`, has no `used_percent` and is
//!   `unknown`: the property changes when it resets.
//! - `Spend` (property, JSON): `currency`, `day` (today, in the user's time zone), `since` (the
//!   first day recorded), and the totals `today`, `month` and `all`, each with `usd`, the tokens
//!   (`input`, `cache_read`, `cache_write`, `cache_write_long`, `output`, `reasoning`), `estimated`
//!   (some of it is computed from list prices), `unpriced` (some requests have no known price and
//!   aren't in `usd`, which is null when none has one), and `models`: the same for each `agent`,
//!   `provider` and `model`, with the `prices` used (`source`, `checked`). `chats` has the same for
//!   each `chat` of the last day. Local models and subscriptions cost nothing by use and aren't
//!   listed.
//! - `Refresh(agent)`: reads an agent's limits again (empty: every installed one's). It returns at
//!   once and the property tells the rest; readings are minutes apart however often it is called, so
//!   what shows the limits can call it when it opens and every few minutes while it is open.

use std::sync::{Mutex, MutexGuard, PoisonError};

use skyarch_models::agents::{AGENTS, Agent};
use zbus::{fdo, interface};

use crate::meter;

pub const PATH: &str = "/ai/skyarch/AgentUsage1";

/// The object on the bus.
#[derive(Debug)]
pub struct AgentUsage1 {
    shown: Mutex<Shown>,
}

/// What its properties say.
#[derive(Debug)]
struct Shown {
    limits: String,
    spend: String,
}

impl AgentUsage1 {
    pub fn new() -> AgentUsage1 {
        AgentUsage1 {
            shown: Mutex::new(Shown {
                limits: "[]".into(),
                spend: "{}".into(),
            }),
        }
    }

    /// What the properties say, for a moment: not to be held while anything is told or waited for.
    fn shown(&self) -> MutexGuard<'_, Shown> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Tells the bus the limits and the spend, as JSON, where they changed.
pub fn publish(connection: &zbus::blocking::Connection, limits: String, spend: String) {
    let outcome = (|| -> zbus::Result<()> {
        let object = connection
            .object_server()
            .interface::<_, AgentUsage1>(PATH)?;
        let usage = object.get();
        let (limits_changed, spend_changed) = {
            let mut shown = usage.shown();
            let changed = (shown.limits != limits, shown.spend != spend);
            *shown = Shown { limits, spend };
            changed
        };
        let emitter = object.signal_emitter();
        zbus::block_on(async {
            if limits_changed {
                usage.limits_changed(emitter).await?;
            }
            if spend_changed {
                usage.spend_changed(emitter).await?;
            }
            Ok(())
        })
    })();
    if let Err(e) = outcome {
        eprintln!("skyarchd: could not tell the bus the agents' usage: {e}");
    }
}

#[interface(name = "ai.skyarch.AgentUsage1")]
impl AgentUsage1 {
    /// The agents' usage limits, as JSON.
    #[zbus(property)]
    fn limits(&self) -> String {
        self.shown().limits.clone()
    }

    /// What paid requests cost, as JSON.
    #[zbus(property)]
    fn spend(&self) -> String {
        self.shown().spend.clone()
    }

    /// Reads `agent`'s limits again; every harness's when empty.
    async fn refresh(&self, agent: String) -> fdo::Result<()> {
        let agent = agent.trim();
        if agent.is_empty() {
            AGENTS
                .iter()
                .filter(|a| a.is_harness())
                .for_each(meter::refresh);
            return Ok(());
        }
        let agent = Agent::find(agent)
            .ok_or_else(|| fdo::Error::InvalidArgs(format!("no agent {agent:?}")))?;
        meter::refresh(agent);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;
    use zbus::blocking::connection::Builder;

    /// Over a connection of its own, without a session bus.
    #[test]
    fn what_changed_is_told_and_only_that() {
        let (daemon, shell) = UnixStream::pair().unwrap();
        let guid = zbus::Guid::generate();
        let serving = std::thread::spawn(move || {
            Builder::async_io_unix_stream(daemon)
                .server(guid)
                .unwrap()
                .p2p()
                .serve_at(PATH, AgentUsage1::new())
                .unwrap()
                .build()
                .unwrap()
        });
        let shell = Builder::async_io_unix_stream(shell).p2p().build().unwrap();
        let daemon = serving.join().unwrap();
        let mut heard = zbus::blocking::MessageIterator::from(&shell);
        publish(&daemon, "[1]".into(), "{}".into());
        let changed = heard
            .find_map(|m| {
                let m = m.unwrap();
                (m.header().member()?.as_str() == "PropertiesChanged").then_some(m)
            })
            .unwrap();
        let body = changed.body();
        let (interface, properties, _): (
            String,
            std::collections::HashMap<String, zbus::zvariant::Value<'_>>,
            Vec<String>,
        ) = body.deserialize().unwrap();
        assert_eq!(interface, "ai.skyarch.AgentUsage1");
        assert_eq!(properties.keys().collect::<Vec<_>>(), ["Limits"]);
        let call = |agent: &str| {
            shell.call_method(
                None::<()>,
                PATH,
                Some(interface.as_str()),
                "Refresh",
                &agent,
            )
        };
        assert!(call("codex").is_ok() && call("").is_ok());
        assert!(call("no-such-agent").is_err());
    }
}
