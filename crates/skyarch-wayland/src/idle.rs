//! Whether anybody uses the computer, as the compositor tells it (`ext-idle-notify-v1`).

use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, delegate_noop};
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notification_v1::{
    Event, ExtIdleNotificationV1,
};
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notifier_v1::ExtIdleNotifierV1;

use crate::session::{Error, Result, connect};

/// Whether the computer is in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rest {
    /// No key, pointer or touch.
    pub untouched: bool,
    /// Nor an application that keeps the screen on (a video), for as long as it's shown.
    pub unused: bool,
}

/// Follows whether the computer is in use.
pub struct Idle {
    queue: EventQueue<Changes>,
    changes: Changes,
    _connection: Connection,
}

impl fmt::Debug for Idle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Idle").finish_non_exhaustive()
    }
}

/// How it is, and was at each change that nobody heard of yet.
#[derive(Debug, Default)]
struct Changes {
    now: Rest,
    unheard: VecDeque<Rest>,
}

/// What a notification is about.
#[derive(Debug, Clone, Copy)]
enum About {
    Touch,
    Use,
}

impl Idle {
    /// Follows the compositor at `display` (as in [`Session::connect`](crate::Session::connect)),
    /// over a connection of its own. It counts as not in use once nothing came for `after`.
    pub fn follow(display: Option<&str>, after: Duration) -> Result<Idle> {
        let connection = connect(display)?;
        let failed = |e: &dyn fmt::Display| Error::Wayland(e.to_string());
        let (globals, mut queue) =
            registry_queue_init::<Changes>(&connection).map_err(|e| failed(&e))?;
        let handle = queue.handle();
        let seat = globals
            .bind::<WlSeat, _, _>(&handle, 1..=7, ())
            .map_err(|_| Error::MissingProtocol("wl_seat"))?;
        let notifier = globals
            // The first version can't tell a video from a hand on the keyboard.
            .bind::<ExtIdleNotifierV1, _, _>(&handle, 2..=2, ())
            .map_err(|_| Error::MissingProtocol("ext-idle-notify-v1, version 2"))?;
        let after = u32::try_from(after.as_millis()).unwrap_or(u32::MAX);
        notifier.get_idle_notification(after, &seat, &handle, About::Use);
        notifier.get_input_idle_notification(after, &seat, &handle, About::Touch);
        let mut changes = Changes::default();
        queue.roundtrip(&mut changes).map_err(|e| failed(&e))?;
        Ok(Idle {
            queue,
            changes,
            _connection: connection,
        })
    }

    /// Waits until that changes, and says how it is then. It begins as in use.
    pub fn wait(&mut self) -> Result<Rest> {
        loop {
            if let Some(rest) = self.changes.unheard.pop_front() {
                return Ok(rest);
            }
            self.queue
                .blocking_dispatch(&mut self.changes)
                .map_err(|e| Error::Wayland(e.to_string()))?;
        }
    }
}

impl Dispatch<ExtIdleNotificationV1, About> for Changes {
    fn event(
        changes: &mut Changes,
        _: &ExtIdleNotificationV1,
        event: Event,
        about: &About,
        _: &Connection,
        _: &QueueHandle<Changes>,
    ) {
        let idle = match event {
            Event::Idled => true,
            Event::Resumed => false,
            _ => return,
        };
        match about {
            About::Touch => changes.now.untouched = idle,
            About::Use => changes.now.unused = idle,
        }
        changes.unheard.push_back(changes.now);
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

delegate_noop!(Changes: ignore WlSeat);
delegate_noop!(Changes: ExtIdleNotifierV1);
