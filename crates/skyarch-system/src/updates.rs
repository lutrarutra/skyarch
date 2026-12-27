//! What there is that is newer, and having it installed: skyarch's daemon does it (`ai.skyarch.Updates1`), and tells it
//! in these words, for the settings and the shell.

use std::fmt;

use async_channel::Receiver;
use serde::{Deserialize, Serialize};
use zbus::blocking::Connection;

use crate::Error;
use crate::agents::{SERVICE, refused};
use crate::bus::{self, proxy};

pub const PATH: &str = "/ai/skyarch/Updates1";
pub const INTERFACE: &str = "ai.skyarch.Updates1";

/// All there is to show. Times are seconds since 1970.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// Whether it is looked once a day.
    pub daily: bool,
    /// When all of it was last looked for with success.
    pub checked: Option<i64>,
    /// Why the last look came to nothing, as a sentence.
    pub problem: String,
    pub found: Found,
    pub busy: Option<Busy>,
    /// What came of the last update, while there is something to say of it.
    pub ended: Option<Ended>,
    pub anew: Anew,
    /// Why, as a sentence; empty where nothing has to.
    pub anew_why: String,
    /// The last update broke off, or not all of it went well: the computer may not come up again as it is. What to do
    /// is in [`State::ended`].
    pub unfinished: bool,
    /// Packages are being changed now, by whatever program: what is said of the last update is of the one before.
    pub changing: bool,
    /// Somebody asked for the last look, rather than it being the daily one.
    pub asked: bool,
    pub last: Option<Last>,
    /// Why it is better to wait.
    pub hold: Option<Hold>,
    pub news: Vec<News>,
}

/// What is newer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Found {
    pub skyarch: Part,
    pub system: Part,
    pub apps: Part,
    /// Packages that go, as others take their place.
    pub goes: Vec<String>,
    /// Packages that pacman's settings hold back.
    pub held: Vec<String>,
    /// Repositories that packages come from unsigned.
    pub unsigned: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Part {
    pub items: Vec<Item>,
    /// What is to be fetched, in bytes.
    pub download: u64,
}

/// A package or an app that there is a newer version of.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    pub name: String,
    /// The versions, now and then. Of an app `from` is Flatpak's own number and `to` is empty; `from` is empty for
    /// what comes along new.
    pub from: String,
    pub to: String,
    /// An app: what Flatpak calls it.
    pub reference: String,
    /// What an app may reach from then on.
    pub reaches: Vec<String>,
}

impl Found {
    pub fn is_empty(&self) -> bool {
        self.count() == 0
    }

    pub fn count(&self) -> usize {
        self.skyarch.items.len() + self.system.items.len() + self.apps.items.len()
    }

    pub fn download(&self) -> u64 {
        self.skyarch.download + self.system.download + self.apps.download
    }
}

/// It is looking or installing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Busy {
    /// Rather than only looking.
    pub installs: bool,
    /// How far it is, in words, and of a hundred where that is known.
    pub words: String,
    pub percent: Option<u8>,
    /// It can still be given up.
    pub stops: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ended {
    pub ok: bool,
    /// Why it isn't done, or what they have to know though it is.
    pub why: String,
}

/// What has to start anew for what is installed to be used.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anew {
    #[default]
    Nothing,
    /// The person signs out and in.
    Session,
    Computer,
}

/// The last update of the system, by whatever program.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Last {
    pub at: i64,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hold {
    pub why: String,
    /// When it is over by itself.
    pub until: i64,
}

/// One of Arch's news since the last update.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct News {
    pub title: String,
    pub link: String,
    pub at: i64,
}

/// What the page needs. Every call may wait.
pub trait Updates: fmt::Debug + Send + Sync {
    /// Everything there is to show, whenever it changed; None when the daemon went away.
    fn follow(&self) -> Result<Receiver<Option<State>>, Error>;
    fn state(&self) -> Result<State, Error>;
    /// Looks now.
    fn check(&self) -> Result<(), Error>;
    /// Installs all of it. The system asks for a password.
    fn update(&self) -> Result<(), Error>;
    /// Gives up either.
    fn stop(&self) -> Result<(), Error>;
    fn set_daily(&self, on: bool) -> Result<(), Error>;
    /// Has the shell ask whether to restart, or to sign out: what [`State::anew`] says.
    fn start_anew(&self) -> Result<(), Error>;
    /// Has the shell ask whether to log out, where the person's own version of skyarch waits for that.
    fn log_out(&self) -> Result<(), Error>;
}

/// skyarch's daemon.
#[derive(Debug, Clone, Default)]
pub struct Daemon;

impl Daemon {
    fn ask(&self, method: &str) -> Result<(), Error> {
        self.with(method, &())
    }

    fn with(
        &self,
        method: &str,
        body: &(impl zbus::export::serde::Serialize + zbus::zvariant::DynamicType),
    ) -> Result<(), Error> {
        let bus = Connection::session()?;
        proxy(&bus, SERVICE, PATH, INTERFACE)
            .and_then(|updates| bus::unhurried(&updates, method, body))
            .map_err(refused)
    }
}

fn read(bus: &Connection) -> Result<State, Error> {
    let told: String = proxy(bus, SERVICE, PATH, INTERFACE)
        .and_then(|updates| bus::get(&updates, "State", &()))
        .map_err(refused)?;
    understood(&told)
}

fn understood(json: &str) -> Result<State, Error> {
    serde_json::from_str(json)
        .map_err(|e| Error::Failed(format!("The skyarch daemon is of another version: {e}.")))
}

impl Updates for Daemon {
    fn follow(&self) -> Result<Receiver<Option<State>>, Error> {
        let bus = Connection::session()?;
        let on = bus.clone();
        Ok(bus::hear(&bus, SERVICE, PATH, move |message| {
            let told = message.and_then(|message| {
                let changed = message.header().member().is_some_and(|m| m == "Changed");
                let json: Option<String> = message.body().deserialize().ok();
                json.filter(|_| changed)
            });
            // At first, and when the daemon comes or goes, it is asked.
            vec![match told {
                Some(json) => understood(&json).ok(),
                None => read(&on).ok(),
            }]
        }))
    }

    fn state(&self) -> Result<State, Error> {
        read(&Connection::session()?)
    }

    fn check(&self) -> Result<(), Error> {
        self.ask("Check")
    }

    fn update(&self) -> Result<(), Error> {
        self.ask("Update")
    }

    fn stop(&self) -> Result<(), Error> {
        self.ask("Stop")
    }

    fn set_daily(&self, on: bool) -> Result<(), Error> {
        self.with("SetDaily", &(on,))
    }

    fn start_anew(&self) -> Result<(), Error> {
        self.ask("StartAnew")
    }

    fn log_out(&self) -> Result<(), Error> {
        self.ask("LogOut")
    }
}
