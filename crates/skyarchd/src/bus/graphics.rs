//! `ai.skyarch.Graphics1` at `/ai/skyarch/Graphics1`: NVIDIA's driver, for the page of the first setup.
//!
//! - `Driver()` → JSON: how it is with it, in the words of [`crate::llama::State`]. Where there is nothing to install,
//!   all of it is empty.
//! - `InstallDriver()` and `StopDriver()` return at once; `DriverChanged(json)` tells each change, and what came of it.
//!   They aren't taken from what the agent started ([`person`]).

use std::sync::Mutex;

use zbus::message::Header;
use zbus::{fdo, interface};

use super::person;
use crate::llama::{Llama, State};
use crate::nvidia;

pub const PATH: &str = "/ai/skyarch/Graphics1";
pub const INTERFACE: &str = "ai.skyarch.Graphics1";

type Result<T> = std::result::Result<T, fdo::Error>;

/// The object on the bus.
#[derive(Debug, Default)]
pub struct Graphics1 {
    /// Kept from the first time that it is asked for: it knows what is being done.
    driver: Mutex<Option<Llama>>,
}

impl Graphics1 {
    fn offered(&self) -> Option<Llama> {
        let mut driver = self.driver.lock().unwrap_or_else(|e| e.into_inner());
        if driver.as_ref().is_none_or(|driver| !driver.is_busy()) {
            // The card or the kernels may be others by now.
            *driver = nvidia::driver();
        }
        driver.clone()
    }

    async fn begin(&self, connection: &zbus::Connection) -> Result<()> {
        let driver = self
            .offered()
            .ok_or_else(|| fdo::Error::Failed("There is no driver for this computer".into()))?;
        let bus = zbus::blocking::Connection::from(connection.clone());
        let begun = blocking::unblock(move || {
            driver.begin(false, move |state| {
                let json = serde_json::to_string(state).unwrap_or_default();
                let _ = bus.emit_signal(None::<()>, PATH, INTERFACE, "DriverChanged", &(json,));
            })
        });
        begun.await.map_err(fdo::Error::Failed)
    }
}

#[interface(name = "ai.skyarch.Graphics1")]
impl Graphics1 {
    async fn driver(&self) -> Result<String> {
        let driver = self.offered();
        let state = blocking::unblock(move || driver.map_or_else(State::default, |d| d.state()));
        serde_json::to_string(&state.await).map_err(|e| fdo::Error::Failed(e.to_string()))
    }

    async fn install_driver(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::decides(&header, connection).await?;
        self.begin(connection).await
    }

    async fn stop_driver(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::decides(&header, connection).await?;
        let driver = self
            .driver
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(driver) = driver {
            driver.stop();
        }
        Ok(())
    }

    #[zbus(signal)]
    async fn driver_changed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        json: &str,
    ) -> zbus::Result<()>;
}
