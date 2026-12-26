//! `ai.skyarch.Desktop1` at `/ai/skyarch/Desktop1`: the displays, the keyboard and the pointers,
//! and the night light, for the settings window. [`skyarch_system::desktop`] has the client and
//! the types; here they are JSON, so that a new field breaks nobody.
//!
//! - `Displays()` → `Displays`: what is plugged in, how it's set, and for how many seconds more
//!   what is tried stays.
//! - `TryDisplays([Layout])` → seconds: sets them; they go back after that time by themselves,
//!   wherever the window that asked is by then, unless `KeepDisplays()`. `RevertDisplays()` puts
//!   them back at once.
//! - `Input()` → `Input`, `SetInput(InputChange)`: changed and kept at once.
//! - `Night()` → `Night`, `SetNight([When, warmth])`.
//! - `Forget(what)`: leaves the `displays` or the `input` to Hyprland's own config again.
//! - `Shortcuts()` → `Shortcuts`: all that Hyprland has. `ChangeShortcuts(Changes)` gives some of skyarch's other keys, all of
//!   them or none; only the settings' window may, and no command of the agent's. `Choosing(on)`: it waits for keys, for some
//!   seconds, so the key to talk with rests, and the one that stops the agent goes on to that window as well.
//! - `Changed(what)`: `displays`, `input`, `night` or `shortcuts` changed, whoever did it. What the agent changes
//!   through its settings (the scale, mirroring, the layout) is told by `Settings1`.
//!
//! The person at the window asks, so none of it waits for an approval; the audit log has it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use skyarch_system::desktop::{InputChange, Layout, When};
use skyarch_system::shortcuts::Changes;
use zbus::blocking::Connection;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::{fdo, interface};

use crate::audit::{Peer, aside};
use crate::desktop::Error;
use crate::displays::Displays;
use crate::input;
use crate::night::Night;
use crate::shortcuts;

pub const PATH: &str = skyarch_system::desktop::PATH;
/// The settings' program, beside the daemon.
pub(super) const SETTINGS: &str = "skyarch-settings";
/// The shell's, which has a tour of the shortcuts.
const SHELL: &str = "skyarch-shell";

#[derive(Debug)]
pub struct Desktop1 {
    displays: Arc<Displays>,
    night: Night,
}

impl Desktop1 {
    pub fn new(displays: Arc<Displays>, night: Night) -> Desktop1 {
        Desktop1 { displays, night }
    }

    /// Reads something, away from the bus's thread.
    async fn read<T: Serialize>(
        &self,
        read: impl FnOnce(&Displays) -> Result<T, Error> + Send + 'static,
    ) -> fdo::Result<String> {
        let displays = self.displays.clone();
        blocking::unblock(move || Ok(serde_json::to_string(&read(&displays)?)?))
            .await
            .map_err(failed)
    }

    /// Does what `peer` asked for, and writes it down.
    async fn act<T: Send + 'static>(
        &self,
        header: &Header<'_>,
        connection: &zbus::Connection,
        asked: Value,
        act: impl FnOnce(&Arc<Displays>) -> Result<T, Error> + Send + 'static,
    ) -> fdo::Result<T> {
        let peer = super::peer(header, connection).await?;
        let displays = self.displays.clone();
        let done = blocking::unblock(move || {
            let done = act(&displays).map_err(|e| e.to_string());
            let error = done.as_ref().err();
            let fields = json!({ "asked": asked, "ok": error.is_none(), "error": error });
            aside("desktop", Some(&peer), fields);
            done
        });
        done.await.map_err(fdo::Error::Failed)
    }
}

/// Refuses all but skyarch's own settings and its shell, whose tour of the shortcuts changes them too; and those as
/// well when a command of the agent's started them: with a shortcut of its choice it could have the person do something
/// else than they mean, or take the kill switch from them. In the settings' window its clicks and keys wait for an
/// approval, and in the shell's it has none (policy.json).
fn by_our_windows(peer: &Peer) -> fdo::Result<()> {
    super::by_a_person(peer)?;
    let own = std::env::current_exe().map(|own| installed(&own));
    if let (Ok(own), Some(exe)) = (own, &peer.exe) {
        let exe = installed(exe);
        if [SETTINGS, SHELL]
            .iter()
            .any(|name| exe == own.with_file_name(name))
        {
            return Ok(());
        }
    }
    Err(fdo::Error::AccessDenied(
        "shortcuts are changed in skyarch's settings and its tour alone".into(),
    ))
}

/// Where a program that runs was started from; the kernel says so of one that an update replaced since.
pub(super) fn installed(exe: &Path) -> PathBuf {
    let gone = exe.to_str().and_then(|exe| exe.strip_suffix(" (deleted)"));
    gone.map_or_else(|| exe.to_owned(), PathBuf::from)
}

fn failed(error: Error) -> fdo::Error {
    fdo::Error::Failed(error.to_string())
}

fn parsed<T: DeserializeOwned>(text: &str) -> fdo::Result<T> {
    serde_json::from_str(text).map_err(|e| fdo::Error::InvalidArgs(e.to_string()))
}

#[interface(name = "ai.skyarch.Desktop1")]
impl Desktop1 {
    async fn displays(&self) -> fdo::Result<String> {
        self.read(Displays::read).await
    }

    async fn try_displays(
        &self,
        layouts: &str,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<u32> {
        let layouts: Vec<Layout> = parsed(layouts)?;
        let asked = json!({ "try": layouts });
        self.act(&header, connection, asked, |displays| {
            displays.attempt(layouts)
        })
        .await
    }

    async fn keep_displays(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        self.act(&header, connection, json!("keep"), |displays| {
            displays.keep()
        })
        .await
    }

    async fn revert_displays(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        self.act(&header, connection, json!("revert"), |displays| {
            displays.revert()
        })
        .await
    }

    async fn input(&self) -> fdo::Result<String> {
        self.read(|displays| input::read(displays.hyprland())).await
    }

    async fn set_input(
        &self,
        change: &str,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        let change: InputChange = parsed(change)?;
        let asked = json!({ "input": change });
        self.act(&header, connection, asked, |displays| {
            let done = input::change(displays.hyprland(), change);
            displays.changed("input");
            done
        })
        .await
    }

    async fn night(&self) -> fdo::Result<String> {
        let night = self.night.read();
        self.read(move |_| Ok(night)).await
    }

    async fn set_night(
        &self,
        night: &str,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        let (when, warmth): (When, u32) = parsed(night)?;
        let light = self.night.clone();
        let asked = json!({ "night": when, "warmth": warmth });
        self.act(&header, connection, asked, move |displays| {
            let done = light.set(when, warmth);
            displays.changed("night");
            done
        })
        .await
    }

    async fn forget(
        &self,
        what: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        let asked = json!({ "forget": what });
        self.act(&header, connection, asked, move |displays| {
            displays.forget(&what)
        })
        .await
    }

    async fn shortcuts(&self) -> fdo::Result<String> {
        self.read(|displays| shortcuts::read(displays.hyprland()))
            .await
    }

    async fn change_shortcuts(
        &self,
        changes: &str,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        let changes: Changes = parsed(changes)?;
        let asked = json!({ "shortcuts": changes });
        let peer = super::peer(&header, connection).await?;
        if let Err(refused) = by_our_windows(&peer) {
            let fields = json!({ "asked": asked, "ok": false, "error": refused.to_string() });
            aside("desktop", Some(&peer), fields);
            return Err(refused);
        }
        self.act(&header, connection, asked, move |displays| {
            let done = shortcuts::change(displays.hyprland(), &changes);
            displays.changed("shortcuts");
            done
        })
        .await
    }

    /// Keys are being chosen in the settings, for some seconds at most.
    async fn choosing(
        &self,
        on: bool,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        by_our_windows(&super::peer(&header, connection).await?)?;
        let displays = self.displays.clone();
        blocking::unblock(move || shortcuts::choosing(displays.hyprland(), on))
            .await
            .map_err(failed)
    }

    /// Something changed.
    #[zbus(signal)]
    pub async fn changed(emitter: &SignalEmitter<'_>, what: &str) -> zbus::Result<()>;
}

/// What tells the bus of a change.
pub fn tell(connection: &Connection) -> Box<dyn Fn(&str) + Send + Sync> {
    let connection = connection.clone();
    Box::new(move |what| {
        let outcome = SignalEmitter::new(connection.inner(), PATH)
            .and_then(|emitter| zbus::block_on(Desktop1::changed(&emitter, what)));
        if let Err(e) = outcome {
            eprintln!("skyarchd: could not tell the bus of the desktop: {e}");
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_settings_and_the_shell_change_shortcuts() {
        let own = std::env::current_exe().unwrap();
        let from = |exe: Option<PathBuf>| by_our_windows(&Peer { pid: 1, exe }).is_ok();
        assert!(from(Some(own.with_file_name(SETTINGS))));
        assert!(from(Some(own.with_file_name(SHELL))));
        // Replaced by an update while it ran.
        assert!(from(Some(
            own.with_file_name(format!("{SETTINGS} (deleted)"))
        )));
        for other in [
            "/usr/bin/busctl",
            "/tmp/skyarch-settings",
            "/tmp/skyarch-shell",
        ] {
            assert!(!from(Some(other.into())), "{other}");
        }
        assert!(!from(None));
    }
}
