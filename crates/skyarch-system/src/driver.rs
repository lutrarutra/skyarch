//! NVIDIA's driver being installed, as skyarch's daemon does it (`ai.skyarch.Graphics1`). Whether there is a card for it is
//! `skyarch_nvidia`'s to say.

use std::fmt::Debug;

use async_channel::Receiver;
use zbus::blocking::Connection;

use crate::Error;
/// As it is told: the words are those of llama.cpp, which is installed the same way.
pub use crate::agents::{Busy, Ended, Program};
use crate::agents::{SERVICE, refused};
use crate::bus::{self, proxy};

const PATH: &str = "/ai/skyarch/Graphics1";
const INTERFACE: &str = "ai.skyarch.Graphics1";

/// What the page needs. Every call may wait.
pub trait Driver: Debug + Send + Sync {
    /// How it is, now and after each change, until it's dropped. None when the daemon went away.
    fn follow(&self) -> Result<Receiver<Option<Program>>, Error>;
    /// The system asks for a password.
    fn install(&self) -> Result<(), Error>;
    /// Gives it up, as far as it can be.
    fn stop(&self) -> Result<(), Error>;
}

/// The daemon's, over the session bus.
#[derive(Debug, Clone, Copy, Default)]
pub struct Graphics1;

impl Graphics1 {
    fn ask(self, method: &str) -> Result<(), Error> {
        proxy(&Connection::session()?, SERVICE, PATH, INTERFACE)
            .and_then(|object| bus::unhurried(&object, method, &()))
            .map_err(refused)
    }
}

impl Driver for Graphics1 {
    fn follow(&self) -> Result<Receiver<Option<Program>>, Error> {
        let bus = Connection::session()?;
        let on = bus.clone();
        Ok(bus::hear(&bus, SERVICE, PATH, move |message| {
            let told = message.and_then(|message| {
                let changed = message
                    .header()
                    .member()
                    .is_some_and(|m| m == "DriverChanged");
                let json: Option<String> = message.body().deserialize().ok();
                json.filter(|_| changed)
            });
            // At first, and when the daemon comes or goes, it is asked.
            let json = told.or_else(|| {
                proxy(&on, SERVICE, PATH, INTERFACE)
                    .and_then(|object| bus::unhurried(&object, "Driver", &()))
                    .ok()
            });
            vec![json.and_then(|json| serde_json::from_str(&json).ok())]
        }))
    }

    fn install(&self) -> Result<(), Error> {
        self.ask("InstallDriver")
    }

    fn stop(&self) -> Result<(), Error> {
        self.ask("StopDriver")
    }
}
