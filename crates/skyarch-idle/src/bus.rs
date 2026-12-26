//! `ai.skyarch.Idle1`: how it's set and how it is, for the settings; [`skyarch_system::idle`] has
//! the client and the types. The person at the window asks, as for the other settings.

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};

use skyarch_system::Error;
use skyarch_system::idle::{Choice, Idle};
use zbus::object_server::SignalEmitter;
use zbus::{fdo, interface};

use crate::Message;

/// What the bus may ask for.
#[derive(Debug, Clone, Copy)]
pub enum Asked {
    Choose(Choice),
    /// For so many minutes; 0 until [`Rest`](Self::Rest).
    KeepAwake(u32),
    Rest,
    /// What a program holds, by [`Holder::id`](skyarch_system::idle::Holder::id).
    End(u32),
    Lock,
}

#[derive(Debug)]
pub struct Idle1 {
    pub now: Arc<Mutex<Idle>>,
    pub messages: Sender<Message>,
}

impl Idle1 {
    async fn ask(&self, asked: Asked) -> fdo::Result<()> {
        ask(&self.messages, asked).await
    }
}

/// Has the service do it, and waits until it did.
pub async fn ask(messages: &Sender<Message>, asked: Asked) -> fdo::Result<()> {
    let (sender, answer) = async_channel::bounded::<Result<(), Error>>(1);
    let gone = || fdo::Error::Failed("The service is ending.".into());
    messages
        .send(Message::Asked(asked, sender))
        .map_err(|_| gone())?;
    let answer = answer.recv().await.map_err(|_| gone())?;
    answer.map_err(|e| fdo::Error::Failed(e.to_string()))
}

#[interface(name = "ai.skyarch.Idle1")]
impl Idle1 {
    fn state(&self) -> fdo::Result<String> {
        let now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        serde_json::to_string(&*now).map_err(|e| fdo::Error::Failed(e.to_string()))
    }

    async fn choose(&self, change: &str) -> fdo::Result<()> {
        let change =
            serde_json::from_str(change).map_err(|e| fdo::Error::InvalidArgs(e.to_string()))?;
        self.ask(Asked::Choose(change)).await
    }

    async fn keep_awake(&self, minutes: u32) -> fdo::Result<()> {
        self.ask(Asked::KeepAwake(minutes)).await
    }

    async fn rest(&self) -> fdo::Result<()> {
        self.ask(Asked::Rest).await
    }

    async fn end(&self, id: u32) -> fdo::Result<()> {
        self.ask(Asked::End(id)).await
    }

    async fn lock(&self) -> fdo::Result<()> {
        self.ask(Asked::Lock).await
    }

    /// `State` gives something else now.
    #[zbus(signal)]
    pub async fn changed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}
