//! Which displays can change their colours at all. Hyprland takes a [`Tint`](crate::Tint) for any and
//! tells nobody that a display dropped it. It gives the matrix to the kernel as the `CTM` property
//! of the display's CRTC, which some drivers haven't got (every virtual machine's). So this looks
//! whether that is there, with the look at the graphics card that the compositor hands to
//! programs which would lease a display (`wp_drm_lease_device_v1`): nothing is leased, and the
//! file can't change anything.

use std::collections::BTreeMap;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

use drm::control::Device as _;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{Connection, Dispatch, QueueHandle, event_created_child};
use wayland_protocols::wp::drm_lease::v1::client::{
    wp_drm_lease_connector_v1::{self, WpDrmLeaseConnectorV1},
    wp_drm_lease_device_v1::{self, WpDrmLeaseDeviceV1},
};

use crate::session::{Error, Result};

/// The displays in use by their connector (`DP-1`), and whether each can change its colours; None
/// where that isn't known, as without a graphics card.
pub fn tintable() -> Result<BTreeMap<String, Option<bool>>> {
    let connection = Connection::connect_to_env().map_err(|e| Error::Connect(e.to_string()))?;
    let (globals, mut queue) =
        registry_queue_init::<State>(&connection).map_err(|e| Error::Wayland(e.to_string()))?;
    let (handle, registry) = (queue.handle(), globals.registry());
    let mut devices = Vec::new();
    for global in globals.contents().clone_list() {
        match &*global.interface {
            // The name comes with the fourth.
            "wl_output" if global.version >= 4 => {
                registry.bind::<WlOutput, _, _>(global.name, 4, &handle, ());
            }
            "wp_drm_lease_device_v1" => {
                devices.push(registry.bind::<WpDrmLeaseDeviceV1, _, _>(
                    global.name,
                    1,
                    &handle,
                    (),
                ));
            }
            _ => {}
        }
    }
    let mut state = State::default();
    queue
        .roundtrip(&mut state)
        .map_err(|e| Error::Wayland(e.to_string()))?;
    for device in devices {
        device.release();
    }
    let _ = connection.flush();
    let mut known = BTreeMap::new();
    for card in state.cards {
        // One that can't be asked says nothing of its displays.
        for (name, can) in ask(&Card(card)).unwrap_or_default() {
            // Two cards may both have an HDMI-A-1. Not wrong about the one that can.
            *known.entry(name).or_insert(can) |= can;
        }
    }
    let outputs = state.outputs.into_iter();
    Ok(outputs
        .map(|name| {
            let can = known.get(&name).copied();
            (name, can)
        })
        .collect())
}

/// What the displays of this card that show something can do.
fn ask(card: &Card) -> io::Result<Vec<(String, bool)>> {
    let mut found = Vec::new();
    for connector in card.resource_handles()?.connectors() {
        let connector = card.get_connector(*connector, false)?;
        let Some(encoder) = connector.current_encoder() else {
            continue;
        };
        let Some(crtc) = card.get_encoder(encoder)?.crtc() else {
            continue;
        };
        let mut can = false;
        for (property, _) in card.get_properties(crtc)?.iter() {
            can |= card.get_property(*property)?.name() == c"CTM";
        }
        let kind = connector.interface().as_str();
        found.push((format!("{kind}-{}", connector.interface_id()), can));
    }
    Ok(found)
}

struct Card(OwnedFd);

impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl drm::Device for Card {}
impl drm::control::Device for Card {}

#[derive(Default)]
struct State {
    outputs: Vec<String>,
    cards: Vec<OwnedFd>,
}

impl Dispatch<WlOutput, ()> for State {
    fn event(
        state: &mut State,
        _: &WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        if let wl_output::Event::Name { name } = event {
            state.outputs.push(name);
        }
    }
}

impl Dispatch<WpDrmLeaseDeviceV1, ()> for State {
    fn event(
        state: &mut State,
        _: &WpDrmLeaseDeviceV1,
        event: wp_drm_lease_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        if let wp_drm_lease_device_v1::Event::DrmFd { fd } = event {
            state.cards.push(fd);
        }
    }

    event_created_child!(State, WpDrmLeaseDeviceV1, [
        wp_drm_lease_device_v1::EVT_CONNECTOR_OPCODE => (WpDrmLeaseConnectorV1, ()),
    ]);
}

impl Dispatch<WpDrmLeaseConnectorV1, ()> for State {
    fn event(
        _: &mut State,
        _: &WpDrmLeaseConnectorV1,
        _: wp_drm_lease_connector_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        // A headset to lease, which is nobody's display.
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
    }
}
