//! Pictures of the windows for the shell's map of all workspaces (`overview.rs`), on the bus: the object
//! `ai.skyarch.Overview1` at `/ai/skyarch/Overview1`.
//!
//! - `Picture(window, width, height)` gives what the window with this address shows, at most so large in pixels: its
//!   width, height and packed RGB rows; none of it when it is as it was the last time, or shows nothing.
//! - `Close()` says that the map has closed.
//!
//! Only the shell that systemd runs gets one, by itself and not a program it started: the compositor has other
//! programs ask the person before they capture, and this would go around that.

use serde_json::json;
use skyarch_hypr::Address;
use zbus::blocking::Connection;
use zbus::fdo;
use zbus::interface;
use zbus::message::Header;

use super::peer;
use super::pictures::is_shell;
use crate::audit::aside;
use crate::overview::Lens;

pub const PATH: &str = "/ai/skyarch/Overview1";

/// Serves it on the daemon's `connection`.
pub fn start(connection: &Connection, lens: Lens) -> zbus::Result<()> {
    connection
        .object_server()
        .at(PATH, Overview1 { lens })
        .map(drop)
}

struct Overview1 {
    lens: Lens,
}

#[interface(name = "ai.skyarch.Overview1")]
impl Overview1 {
    /// What a window shows.
    async fn picture(
        &self,
        window: String,
        width: u32,
        height: u32,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<(u32, u32, Vec<u8>)> {
        only_the_shell(&header, connection).await?;
        let address: Address = window
            .parse()
            .map_err(|_| fdo::Error::InvalidArgs("no window's address".into()))?;
        let lens = self.lens.clone();
        // It waits for the compositor.
        let taken = blocking::unblock(move || {
            lens.picture(address, width, height)
                .map_err(|e| e.to_string())
        })
        .await;
        match taken.map_err(fdo::Error::Failed)? {
            Some(small) => Ok((small.width, small.height, small.rgb)),
            None => Ok((0, 0, Vec::new())),
        }
    }

    /// The map has closed.
    async fn close(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        only_the_shell(&header, connection).await?;
        let lens = self.lens.clone();
        blocking::unblock(move || lens.close()).await;
        Ok(())
    }
}

/// Refuses any other program.
async fn only_the_shell(header: &Header<'_>, connection: &zbus::Connection) -> fdo::Result<()> {
    let peer = peer(header, connection).await?;
    if is_shell(peer.pid, connection).await.unwrap_or(false) {
        return Ok(());
    }
    let error = "only the running shell gets pictures of the windows";
    aside("overview_refused", Some(&peer), json!({ "error": error }));
    Err(fdo::Error::AccessDenied(error.into()))
}
