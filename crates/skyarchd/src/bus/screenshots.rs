//! The user's own screenshots (`screenshots.rs`), on the bus: the object `ai.skyarch.Screenshots1` at
//! `/ai/skyarch/Screenshots1`.
//!
//! - `Freeze(monitor, windows)` takes the monitor with that name, or all where it is empty, as they are now: each one's
//!   name, width, height, bytes in a row, whether blue comes first, and the memory with the pixels. With `windows` it also
//!   takes those in sight, and lists them as JSON, the topmost first.
//! - `Take(window, pointer)` is the user choosing: the window with this address as it was then, in the same form without
//!   the name, or nothing where `window` is empty, for what is cut out of a monitor. `pointer` says that they clicked.
//! - `Close()`: they have it, or want none.
//!
//! Only the shell that systemd runs may call them, by itself and not a program it started: the compositor has other
//! programs ask before they capture, and this would go around that. The shell in turn begins one for a key that Hyprland
//! tells it of, and for its own Apps menu, and has nothing on the bus that does.

use std::os::fd::OwnedFd;

use serde_json::json;
use skyarch_hypr::Address;
use skyarch_wayland::Shared;
use zbus::blocking::Connection;
use zbus::fdo;
use zbus::interface;
use zbus::message::Header;
use zbus::zvariant;

use super::pictures::is_shell;
use super::{POINTER_GUARD, agent_pointed_within, peer};
use crate::audit::aside;
use crate::screenshots::Screens;

pub const PATH: &str = "/ai/skyarch/Screenshots1";

/// Width, height, bytes in a row, whether blue comes first, and the pixels.
type Pixels = (u32, u32, u32, bool, zvariant::OwnedFd);
type Screen = (String, u32, u32, u32, bool, zvariant::OwnedFd);

/// Serves it on the daemon's `connection`.
pub fn start(connection: &Connection, screens: Screens) -> zbus::Result<()> {
    connection
        .object_server()
        .at(PATH, Screenshots1 { screens })
        .map(drop)
}

struct Screenshots1 {
    screens: Screens,
}

fn pixels(taken: Shared) -> Pixels {
    let memory = OwnedFd::from(taken.file).into();
    (taken.width, taken.height, taken.stride, taken.bgr, memory)
}

#[interface(name = "ai.skyarch.Screenshots1")]
impl Screenshots1 {
    /// The screen as it is now.
    async fn freeze(
        &self,
        monitor: String,
        windows: bool,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<(Vec<Screen>, String)> {
        only_the_shell(&header, connection).await?;
        let screens = self.screens.clone();
        // It waits for the compositor.
        let frozen =
            blocking::unblock(move || screens.freeze(&monitor, windows).map_err(|e| e.to_string()));
        let (screens, windows) = frozen.await.map_err(fdo::Error::Failed)?;
        let screens = screens.into_iter().map(|screen| {
            let (width, height, stride, bgr, memory) = pixels(screen.picture);
            (screen.name, width, height, stride, bgr, memory)
        });
        Ok((screens.collect(), windows))
    }

    /// The user takes something of it.
    async fn take(
        &self,
        window: String,
        pointer: bool,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<Vec<Pixels>> {
        only_the_shell(&header, connection).await?;
        let window: Option<Address> = match window.as_str() {
            "" => None,
            window => {
                let address = window.parse();
                Some(address.map_err(|_| fdo::Error::InvalidArgs("no window's address".into()))?)
            }
        };
        let screens = self.screens.clone();
        let taken = blocking::unblock(move || {
            let agents = |since| pointer && agent_pointed_within(POINTER_GUARD.min(since));
            screens.take(window, agents).map_err(|e| e.to_string())
        });
        let taken = taken.await.map_err(fdo::Error::Failed)?;
        Ok(taken.map(pixels).into_iter().collect())
    }

    /// The user has their picture, or wants none.
    async fn close(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        only_the_shell(&header, connection).await?;
        self.screens.close();
        Ok(())
    }
}

/// Refuses any other program.
async fn only_the_shell(header: &Header<'_>, connection: &zbus::Connection) -> fdo::Result<()> {
    let peer = peer(header, connection).await?;
    if is_shell(peer.pid, connection).await.unwrap_or(false) {
        return Ok(());
    }
    let error = "only the running shell takes screenshots";
    aside("screenshot_refused", Some(&peer), json!({ "error": error }));
    Err(fdo::Error::AccessDenied(error.into()))
}
