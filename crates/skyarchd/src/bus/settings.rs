//! `ai.skyarch.Settings1` at `/ai/skyarch/Settings1`: the settings the agent can change
//! (`skyarch_tools::settings`), for the shell's settings panel, through the same path as the
//! agent's own changes.
//!
//! - `List()` → `a(sssss)`: each of the computer's own settings (`Setting::always`), with its key, title, the values it takes, its value now, and
//!   why it can't be read or changed on this computer (empty when it can).
//! - `Set(setting, value)` → the value set: a `set` action on the desktop thread, judged by the
//!   policy and written to the audit log like any other, and undone by `Revert`. A change asked
//!   here comes from the person at the panel, so a risky one isn't asked to be kept.
//! - `Revert()` → the setting put back.
//! - `Changed(setting, value)`: skyarch changed a setting, whoever asked (the agent, the grammar,
//!   `skyarch set`, this interface). Changes made elsewhere (another settings app) aren't told
//!   here: their own services say so.

use std::sync::Mutex;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use serde_json::Value;
use skyarch_hypr::Instance;
use skyarch_tools::Action;
use skyarch_tools::control::{Call, PROTOCOL, Request};
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::{fdo, interface};

use crate::server::Job;
use crate::settings::Settings;

pub const PATH: &str = "/ai/skyarch/Settings1";

/// The longest a change waits for the desktop thread, which may be busy with a request.
const WAIT: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub struct Settings1 {
    jobs: Mutex<Sender<Job>>,
}

impl Settings1 {
    pub fn new(jobs: Sender<Job>) -> Settings1 {
        Settings1 {
            jobs: Mutex::new(jobs),
        }
    }

    /// Carries out `action` on the desktop thread, as the bus's, and waits for its result.
    async fn act(
        &self,
        action: Action,
        header: &Header<'_>,
        connection: &zbus::Connection,
    ) -> fdo::Result<Value> {
        let peer = super::peer(header, connection).await?;
        let (reply, replied) = mpsc::channel();
        let job = Job {
            request: Request {
                v: PROTOCOL,
                id: 0,
                actor: "bus".into(),
                call: Call::Act { action },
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
        let stopping = || fdo::Error::Failed("the daemon is stopping".into());
        self.jobs
            .lock()
            .map_err(|_| stopping())?
            .send(job)
            .map_err(|_| stopping())?;
        let reply = blocking::unblock(move || replied.recv_timeout(WAIT))
            .await
            .map_err(|_| fdo::Error::Failed("the desktop is busy; try again".into()))?;
        match (reply.ok, reply.result, reply.error) {
            (true, Some(result), _) => Ok(result),
            (_, _, error) => Err(fdo::Error::Failed(
                error.unwrap_or_else(|| "it failed".into()),
            )),
        }
    }
}

#[interface(name = "ai.skyarch.Settings1")]
impl Settings1 {
    /// Every setting: key, title, the values it takes, its value now, why it's unavailable.
    async fn list(&self) -> Vec<(String, String, String, String, String)> {
        blocking::unblock(|| {
            let settings = Instance::find().map_or_else(|_| Settings::default(), Settings::new);
            // What the panel shows; the pages read the rest where it is kept.
            skyarch_tools::settings::SETTINGS
                .iter()
                .filter(|s| s.always)
                .map(|s| {
                    let (value, unavailable) = match settings.get(s.key) {
                        Ok(value) => (value, String::new()),
                        Err(why) => (String::new(), why.to_string()),
                    };
                    (s.key.into(), s.title.into(), s.takes(), value, unavailable)
                })
                .collect()
        })
        .await
    }

    /// Changes a setting; returns the value it was given (`"Dark"` is set as `dark`).
    async fn set(
        &self,
        setting: String,
        value: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<String> {
        let result = self
            .act(Action::Set { setting, value }, &header, connection)
            .await?;
        Ok(result["value"].as_str().unwrap_or_default().to_owned())
    }

    /// Puts back the setting changed last; returns its key.
    async fn revert(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<String> {
        let result = self.act(Action::Revert, &header, connection).await?;
        Ok(result["setting"].as_str().unwrap_or_default().to_owned())
    }

    /// skyarch changed a setting.
    #[zbus(signal)]
    pub async fn changed(
        emitter: &SignalEmitter<'_>,
        setting: &str,
        value: &str,
    ) -> zbus::Result<()>;
}
