//! Whether the screen is locked, as Hyprland tells it: `hyprland-lock-notify-v1`. It counts from when
//! the lock screen is drawn on every monitor until it is unlocked.

use std::collections::VecDeque;
use std::fmt;

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, delegate_noop};

use crate::session::{Error, Result, connect};
use protocol::hyprland_lock_notification_v1::{Event, HyprlandLockNotificationV1};
use protocol::hyprland_lock_notifier_v1::HyprlandLockNotifierV1;

/// The protocol's messages, generated from its description (`protocols/`, from
/// hyprwm/hyprland-protocols, BSD-3-Clause).
#[allow(missing_docs, missing_debug_implementations, clippy::all)]
mod protocol {
    use wayland_client;

    mod interfaces {
        use wayland_client::backend as wayland_backend;
        wayland_scanner::generate_interfaces!("protocols/hyprland-lock-notify-v1.xml");
    }
    use self::interfaces::*;
    wayland_scanner::generate_client_code!("protocols/hyprland-lock-notify-v1.xml");
}

/// Follows the lock screen.
pub struct Lock {
    queue: EventQueue<Changes>,
    changes: Changes,
    _connection: Connection,
}

impl fmt::Debug for Lock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Lock").finish_non_exhaustive()
    }
}

/// Whether it was locked, at each change.
#[derive(Debug, Default)]
struct Changes(VecDeque<bool>);

impl Lock {
    /// Follows the lock screen of the compositor at `display` (as in
    /// [`Session::connect`](crate::Session::connect)), over a connection of its own. Returns whether it
    /// is locked now, too.
    pub fn follow(display: Option<&str>) -> Result<(Lock, bool)> {
        let connection = connect(display)?;
        let failed = |e: &dyn fmt::Display| Error::Wayland(e.to_string());
        let (globals, mut queue) =
            registry_queue_init::<Changes>(&connection).map_err(|e| failed(&e))?;
        let handle = queue.handle();
        let notifier = globals
            .bind::<HyprlandLockNotifierV1, _, _>(&handle, 1..=1, ())
            .map_err(|_| Error::MissingProtocol("hyprland-lock-notify-v1"))?;
        notifier.get_lock_notification(&handle, ());
        notifier.destroy();
        let mut changes = Changes::default();
        // It says so at once if it is locked, and nothing if it isn't.
        queue.roundtrip(&mut changes).map_err(|e| failed(&e))?;
        let locked = changes.0.drain(..).next_back().unwrap_or(false);
        let lock = Lock {
            queue,
            changes,
            _connection: connection,
        };
        Ok((lock, locked))
    }

    /// Waits until it is locked (true) or unlocked.
    pub fn wait(&mut self) -> Result<bool> {
        loop {
            if let Some(locked) = self.changes.0.pop_front() {
                return Ok(locked);
            }
            self.queue
                .blocking_dispatch(&mut self.changes)
                .map_err(|e| Error::Wayland(e.to_string()))?;
        }
    }
}

impl Dispatch<HyprlandLockNotificationV1, ()> for Changes {
    fn event(
        changes: &mut Changes,
        _: &HyprlandLockNotificationV1,
        event: Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Changes>,
    ) {
        changes.0.push_back(matches!(event, Event::Locked));
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Changes {
    fn event(
        _: &mut Changes,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Changes>,
    ) {
    }
}

delegate_noop!(Changes: HyprlandLockNotifierV1);
