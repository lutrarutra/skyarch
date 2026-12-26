//! A key of the user's that Hyprland tells us of when it goes down and when it comes up again,
//! whatever window has the focus: `hyprland-global-shortcuts-v1`. Which key it is stands in the
//! user's Hyprland config (`hl.dsp.global("ai.skyarch:talk")`); this never learns it, nor sees any
//! other key. The agent's virtual keyboard doesn't trigger Hyprland's bindings, so it can't press it.

use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, delegate_noop};

use crate::session::{Error, Result, connect};
use protocol::hyprland_global_shortcut_v1::{Event, HyprlandGlobalShortcutV1};
use protocol::hyprland_global_shortcuts_manager_v1::HyprlandGlobalShortcutsManagerV1;

/// The protocol's messages, generated from its description (`protocols/`, from
/// hyprwm/hyprland-protocols, BSD-3-Clause).
#[allow(missing_docs, missing_debug_implementations, clippy::all)]
mod protocol {
    use wayland_client;

    mod interfaces {
        use wayland_client::backend as wayland_backend;
        wayland_scanner::generate_interfaces!("protocols/hyprland-global-shortcuts-v1.xml");
    }
    use self::interfaces::*;
    wayland_scanner::generate_client_code!("protocols/hyprland-global-shortcuts-v1.xml");
}

/// What the key did, and when, on the compositor's monotonic clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Down(Duration),
    Up(Duration),
}

/// A registered shortcut. Dropping it takes it back.
pub struct Shortcut {
    queue: EventQueue<Presses>,
    presses: Presses,
    /// Kept: with it Hyprland (0.57.2) forgets the shortcuts that were registered through it, though the
    /// protocol says that they stay.
    _manager: HyprlandGlobalShortcutsManagerV1,
    _connection: Connection,
}

impl fmt::Debug for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Shortcut").finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
struct Presses(VecDeque<Press>);

impl Shortcut {
    /// Registers `app:id`, over a connection of its own to `display` (as in
    /// [`Session::connect`](crate::Session::connect)). `description` is what `hyprctl
    /// globalshortcuts` says of it. The protocol refuses a name that another program has, but Hyprland
    /// (0.57.2) swaps the two names where it checks this and finds none: both programs get the key.
    pub fn register(
        display: Option<&str>,
        app: &str,
        id: &str,
        description: &str,
    ) -> Result<Shortcut> {
        let connection = connect(display)?;
        let failed = |e: &dyn fmt::Display| Error::Wayland(e.to_string());
        let (globals, mut queue) =
            registry_queue_init::<Presses>(&connection).map_err(|e| failed(&e))?;
        let handle = queue.handle();
        let manager = globals
            .bind::<HyprlandGlobalShortcutsManagerV1, _, _>(&handle, 1..=1, ())
            .map_err(|_| Error::MissingProtocol("hyprland-global-shortcuts-v1"))?;
        manager.register_shortcut(
            id.into(),
            app.into(),
            description.into(),
            String::new(),
            &handle,
            (),
        );
        let mut presses = Presses::default();
        queue.roundtrip(&mut presses).map_err(|e| failed(&e))?;
        Ok(Shortcut {
            queue,
            presses,
            _manager: manager,
            _connection: connection,
        })
    }

    /// Waits until the key goes down or comes up.
    pub fn wait(&mut self) -> Result<Press> {
        loop {
            if let Some(press) = self.presses.0.pop_front() {
                return Ok(press);
            }
            self.queue
                .blocking_dispatch(&mut self.presses)
                .map_err(|e| Error::Wayland(e.to_string()))?;
        }
    }
}

impl Dispatch<HyprlandGlobalShortcutV1, ()> for Presses {
    fn event(
        presses: &mut Presses,
        _: &HyprlandGlobalShortcutV1,
        event: Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Presses>,
    ) {
        presses.0.push_back(match event {
            Event::Pressed {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
            } => Press::Down(at(tv_sec_hi, tv_sec_lo, tv_nsec)),
            Event::Released {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
            } => Press::Up(at(tv_sec_hi, tv_sec_lo, tv_nsec)),
        });
    }
}

fn at(high: u32, low: u32, nanoseconds: u32) -> Duration {
    Duration::from_secs(u64::from(high) << 32 | u64::from(low))
        + Duration::from_nanos(nanoseconds.into())
}

impl Dispatch<WlRegistry, GlobalListContents> for Presses {
    fn event(
        _: &mut Presses,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Presses>,
    ) {
    }
}

delegate_noop!(Presses: HyprlandGlobalShortcutsManagerV1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_comes_in_three_parts() {
        assert_eq!(at(0, 5, 250_000_000), Duration::from_millis(5250));
        assert_eq!(at(1, 0, 0), Duration::from_secs(1 << 32));
    }
}
