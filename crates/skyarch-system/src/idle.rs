//! What the computer does when nobody uses it, by skyarch's own service (`skyarch-idle`):
//! `ai.skyarch.Idle1` at `/ai/skyarch/Idle1`. What it tells and takes is JSON, so that a new field
//! breaks nobody.

use async_channel::Receiver;
use serde::{Deserialize, Serialize};
use zbus::blocking::Connection;

use crate::Error;
use crate::bus::{self, Of, proxy};

pub const SERVICE: &str = "ai.skyarch.Idle";
pub const PATH: &str = "/ai/skyarch/Idle1";
const INTERFACE: &str = "ai.skyarch.Idle1";
const NAME: &str = "skyarch's service for an idle computer";

/// After how many minutes; 0 for never.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct After {
    /// The screens go off.
    pub screen: u32,
    pub lock: u32,
    pub suspend: u32,
}

/// Of [`After`], what the person chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AfterChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspend: Option<u32>,
}

impl AfterChoice {
    fn is_empty(&self) -> bool {
        *self == AfterChoice::default()
    }

    /// The choice over what holds without one.
    pub fn over(self, usual: After) -> After {
        After {
            screen: self.screen.unwrap_or(usual.screen),
            lock: self.lock.unwrap_or(usual.lock),
            suspend: self.suspend.unwrap_or(usual.suspend),
        }
    }

    fn take(&mut self, change: AfterChoice) {
        self.screen = change.screen.or(self.screen);
        self.lock = change.lock.or(self.lock);
        self.suspend = change.suspend.or(self.suspend);
    }
}

/// What closing the lid does. With another display on, the computer goes on in any case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lid {
    #[default]
    Suspend,
    Lock,
    Nothing,
}

/// What the person chose: all of it, as it's kept, or a change of some of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Choice {
    #[serde(default, skip_serializing_if = "AfterChoice::is_empty")]
    pub battery: AfterChoice,
    #[serde(default, skip_serializing_if = "AfterChoice::is_empty")]
    pub plugged: AfterChoice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lid: Option<Lid>,
}

impl Choice {
    pub fn take(&mut self, change: Choice) {
        self.battery.take(change.battery);
        self.plugged.take(change.plugged);
        self.lid = change.lid.or(self.lid);
    }
}

/// A program that keeps the computer awake over `org.freedesktop.ScreenSaver`. Its name and reason
/// are its own words, cut short: any program may call itself anything.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Holder {
    /// For [`Service::end`].
    pub id: u32,
    pub name: String,
    pub reason: String,
}

/// How it is now.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Idle {
    pub battery: After,
    pub plugged: After,
    pub lid: Lid,
    /// Whether the computer has a battery.
    pub has_battery: bool,
    pub has_lid: bool,
    /// Until when it's kept awake, in seconds since 1970; 0 until that is turned off.
    pub awake: Option<u64>,
    /// What else keeps it awake: a program and why.
    pub held: Vec<String>,
    /// Who asked for a screen that stays on, and can be told no.
    #[serde(default)]
    pub holders: Vec<Holder>,
    pub locked: bool,
    /// What doesn't work, as a sentence; else empty.
    #[serde(default)]
    pub problem: String,
}

/// The service.
#[derive(Debug, Clone)]
pub struct Service {
    bus: Connection,
}

impl Service {
    pub fn new(bus: Connection) -> Service {
        Service { bus }
    }

    /// Over the session bus.
    pub fn session() -> Result<Service, Error> {
        Ok(Service::new(Connection::session()?))
    }

    pub fn read(&self) -> Result<Idle, Error> {
        let text: String = self.call("State", &())?;
        serde_json::from_str(&text)
            .map_err(|e| Error::Failed(format!("{NAME} is of another version: {e}.")))
    }

    /// [`read`](Self::read), now and after every change, until what it gave is dropped.
    pub fn watch(&self) -> Receiver<Result<Idle, Error>> {
        let service = self.clone();
        bus::watch(&self.bus, &[Of::Object(SERVICE, PATH)], move || {
            service.read()
        })
    }

    pub fn choose(&self, change: Choice) -> Result<(), Error> {
        let change = serde_json::to_string(&change).map_err(|e| Error::Failed(e.to_string()))?;
        self.call("Choose", &(change,))
    }

    /// Keeps the computer awake for so many minutes; 0 until [`rest`](Self::rest).
    pub fn keep_awake(&self, minutes: u32) -> Result<(), Error> {
        self.call("KeepAwake", &(minutes,))
    }

    /// Ends that.
    pub fn rest(&self) -> Result<(), Error> {
        self.call("Rest", &())
    }

    /// Ends what the [`Holder`] with this ID asked for until now.
    pub fn end(&self, id: u32) -> Result<(), Error> {
        self.call("End", &(id,))
    }

    pub fn lock(&self) -> Result<(), Error> {
        self.call("Lock", &())
    }

    fn call<R>(
        &self,
        method: &str,
        body: &(impl Serialize + zbus::zvariant::DynamicType),
    ) -> Result<R, Error>
    where
        R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
    {
        proxy(&self.bus, SERVICE, PATH, INTERFACE)
            .and_then(|service| bus::get(&service, method, body))
            .map_err(|error| Error::of(error, NAME))
    }
}
