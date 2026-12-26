//! The colour of the light the outputs give, for a night light: the compositor multiplies every
//! picture by a matrix (Hyprland's `hyprland_ctm_control_v1`), so it's in no screenshot, no
//! window knows of it, and the pointer has it too.

use std::collections::BTreeMap;
use std::fmt;

use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, delegate_noop};

use crate::session::{Error, Result};
use protocol::hyprland_ctm_control_manager_v1::{self, HyprlandCtmControlManagerV1};

/// Generated from Hyprland's description of the protocol (BSD-3-Clause, in the file).
// The generated tables are of raw pointers to each other.
#[allow(unsafe_code)]
mod protocol {
    #![allow(dead_code, non_upper_case_globals, unused_imports, missing_docs)]
    #![allow(missing_debug_implementations, clippy::all)]
    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/hyprland-ctm-control-v1.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!("protocols/hyprland-ctm-control-v1.xml");
}

/// The outputs' colour, for as long as this is kept: without it they are as they were.
pub struct Tint {
    connection: Connection,
    queue: EventQueue<State>,
    state: State,
    globals: GlobalList,
    manager: HyprlandCtmControlManagerV1,
    /// By the number of their global.
    outputs: BTreeMap<u32, WlOutput>,
}

impl fmt::Debug for Tint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tint").finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
struct State {
    /// Another program holds the outputs' colour.
    blocked: bool,
}

impl Tint {
    /// Connects to the compositor of the environment (`WAYLAND_DISPLAY`). An error when it has no
    /// such protocol, or another program (hyprsunset) has the colour already.
    pub fn connect() -> Result<Tint> {
        let connection = Connection::connect_to_env().map_err(|e| Error::Connect(e.to_string()))?;
        let (globals, queue) =
            registry_queue_init::<State>(&connection).map_err(|e| Error::Wayland(e.to_string()))?;
        let manager = globals
            .bind::<HyprlandCtmControlManagerV1, _, _>(&queue.handle(), 1..=2, ())
            .map_err(|_| Error::MissingProtocol("hyprland_ctm_control_manager_v1"))?;
        let mut tint = Tint {
            connection,
            queue,
            state: State::default(),
            globals,
            manager,
            outputs: BTreeMap::new(),
        };
        tint.settle()?;
        if tint.state.blocked {
            return Err(Error::Wayland(
                "another program has the colour of the screens (hyprsunset?)".into(),
            ));
        }
        Ok(tint)
    }

    /// Multiplies red, green and blue on every output there is now. Again after an output came.
    pub fn set(&mut self, [red, green, blue]: [f64; 3]) -> Result<()> {
        // What came and went since.
        self.settle()?;
        let now: BTreeMap<u32, u32> = self
            .globals
            .contents()
            .clone_list()
            .into_iter()
            .filter(|global| global.interface == "wl_output")
            .map(|global| (global.name, global.version))
            .collect();
        self.outputs.retain(|name, _| now.contains_key(name));
        for (name, version) in now {
            let handle = self.queue.handle();
            let registry = self.globals.registry();
            self.outputs
                .entry(name)
                .or_insert_with(|| registry.bind(name, version.min(4), &handle, ()));
        }
        for output in self.outputs.values() {
            self.manager
                .set_ctm_for_output(output, red, 0.0, 0.0, 0.0, green, 0.0, 0.0, 0.0, blue);
        }
        self.manager.commit();
        self.settle()
    }

    fn settle(&mut self) -> Result<()> {
        self.queue
            .roundtrip(&mut self.state)
            .map(drop)
            .map_err(|e| Error::Wayland(e.to_string()))
    }
}

impl Drop for Tint {
    fn drop(&mut self) {
        self.manager.destroy();
        let _ = self.connection.flush();
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut State,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        // The list keeps itself.
    }
}

impl Dispatch<HyprlandCtmControlManagerV1, ()> for State {
    fn event(
        state: &mut State,
        _: &HyprlandCtmControlManagerV1,
        event: hyprland_ctm_control_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        if matches!(event, hyprland_ctm_control_manager_v1::Event::Blocked) {
            state.blocked = true;
        }
    }
}

delegate_noop!(State: ignore WlOutput);

/// How much red, green and blue white has at `kelvin`, against that of 6500 K, which leaves
/// everything as it is. After Tanner Helland's fit of the black body's colour, as redshift and
/// hyprsunset have it.
pub fn warmth(kelvin: u32) -> [f64; 3] {
    let at = |kelvin: f64| {
        let t = kelvin / 100.0;
        // Up to 6600 K, which is all a night light needs.
        let green = 99.470_802_586_1 * t.ln() - 161.119_568_166_1;
        let blue = match t {
            ..=19.0 => 0.0,
            t => 138.517_731_223_1 * (t - 10.0).ln() - 305.044_792_730_7,
        };
        [255.0, green, blue].map(|part: f64| part.clamp(0.0, 255.0))
    };
    let white = at(6500.0);
    let warm = at(f64::from(kelvin.clamp(1000, 6500)));
    std::array::from_fn(|i| (warm[i] / white[i]).min(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warmer_is_less_blue() {
        assert_eq!(warmth(6500), [1.0; 3]);
        assert_eq!(warmth(9000), [1.0; 3]);
        let [red, green, blue] = warmth(4000);
        assert_eq!(red, 1.0);
        assert!((0.75..0.85).contains(&green), "{green}");
        assert!((0.6..0.7).contains(&blue), "{blue}");
        let [_, greener, bluer] = warmth(2500);
        assert!(greener < green && bluer < blue && bluer > 0.0);
    }
}
