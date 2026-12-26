//! `ai.skyarch.Updates1` at `/ai/skyarch/Updates1`: what is newer than what is installed, and updating to it, for the
//! settings ([`crate::updates`]).
//!
//! - `State()` → JSON, [`skyarch_system::updates::State`]; `Changed(json)` tells each change of it.
//! - `Check()` looks now, `Update()` installs all there is, for which the system asks for an administrator's password.
//!   Both return at once. `Stop()` gives up either, as far as it can be.
//! - `SetDaily(on)`: whether it is looked once a day.
//! - `StartAnew()` has the shell ask whether to restart or to sign out, as its power menu does, where an update wants
//!   that. Nothing is done before the person says so there.
//! - `LogOut()` has it ask about signing out where the person's own version of skyarch starts only then
//!   ([`skyarch_own`]), also while an update wants a restart.
//!
//! Anybody of the session may read it; only skyarch's own windows may have something done ([`super::person`]).

use std::sync::Arc;

use skyarch_hypr::{Instance, lua_string};
use skyarch_own::{Places, Runs};
use zbus::blocking::Connection;
use zbus::message::Header;
use zbus::{fdo, interface};

use super::person;
use crate::updates::Updates;

pub use skyarch_system::updates::{INTERFACE, PATH};

/// Serves it on the daemon's `connection`, and looks once a day.
pub fn start(connection: &Connection, hyprland: &Instance) -> zbus::Result<Arc<Updates>> {
    let updates = Updates::here(hyprland);
    let object = Updates1 {
        updates: updates.clone(),
        hyprland: hyprland.clone(),
    };
    connection.object_server().at(PATH, object)?;
    let bus = connection.clone();
    let told = move |state: &skyarch_system::updates::State| {
        let json = serde_json::to_string(state).unwrap_or_default();
        let _ = bus.emit_signal(None::<()>, PATH, INTERFACE, "Changed", &(json,));
    };
    // The daemon's name is there before this is: a window that asked at once found nothing.
    told(&updates.state());
    updates.begin(Arc::new(told));
    Ok(updates)
}

/// Whether the person's own version starts only when they log in again.
fn own_waits() -> bool {
    Places::user().is_some_and(|places| matches!(places.runs(), Runs::AfterLogin(_)))
}

struct Updates1 {
    updates: Arc<Updates>,
    hyprland: Instance,
}

impl Updates1 {
    async fn does(
        &self,
        header: &Header<'_>,
        connection: &zbus::Connection,
        what: impl FnOnce(&Arc<Updates>) -> Result<(), String> + Send + 'static,
    ) -> fdo::Result<()> {
        person::decides(header, connection).await?;
        let updates = self.updates.clone();
        let done = blocking::unblock(move || what(&updates)).await;
        done.map_err(fdo::Error::Failed)
    }
}

#[interface(name = "ai.skyarch.Updates1")]
impl Updates1 {
    async fn state(&self) -> fdo::Result<String> {
        let updates = self.updates.clone();
        let state = blocking::unblock(move || updates.state()).await;
        serde_json::to_string(&state).map_err(|e| fdo::Error::Failed(e.to_string()))
    }

    async fn check(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        self.does(&header, connection, Updates::check).await
    }

    async fn update(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        self.does(&header, connection, Updates::update).await
    }

    async fn stop(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        let stop = |updates: &Arc<Updates>| {
            updates.stop();
            Ok(())
        };
        self.does(&header, connection, stop).await
    }

    async fn set_daily(
        &self,
        on: bool,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        self.does(&header, connection, move |updates| updates.set_daily(on))
            .await
    }

    async fn start_anew(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        let hyprland = self.hyprland.clone();
        let ask = move |updates: &Arc<Updates>| match updates.asks() {
            Some(word) => hyprland
                .dispatch(&format!("hl.dsp.event({})", lua_string(word)))
                .map_err(|e| e.to_string()),
            None => Err("Nothing has to start anew.".into()),
        };
        self.does(&header, connection, ask).await
    }

    async fn log_out(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        let hyprland = self.hyprland.clone();
        let ask = move |_: &Arc<Updates>| match own_waits() {
            true => hyprland
                .dispatch("hl.dsp.event(\"skyarch-power log-out\")")
                .map_err(|e| e.to_string()),
            false => Err("Nothing waits for a new login.".into()),
        };
        self.does(&header, connection, ask).await
    }
}
