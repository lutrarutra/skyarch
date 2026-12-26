//! The computer's state, over D-Bus: battery (UPower), network (NetworkManager) and what is
//! playing (MPRIS). Each says something on the status line only when it is worth saying: a low
//! battery, no network, music playing.

use std::time::Duration;

use zbus::blocking::Connection;
use zbus::blocking::connection::Builder;
use zbus::zvariant::OwnedValue;

use super::{Line, Provider, World};

/// How long a property may take: a stuck service mustn't hold up a request.
const CALL_TIMEOUT: Duration = Duration::from_millis(300);
/// Below this, the battery is worth a line.
const LOW_BATTERY: f64 = 20.0;

const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

fn connect(system: bool) -> Option<Connection> {
    let builder = if system {
        Builder::system()
    } else {
        Builder::session()
    };
    builder.ok()?.method_timeout(CALL_TIMEOUT).build().ok()
}

fn property(
    bus: &Connection,
    name: &str,
    path: &str,
    interface: &str,
    property: &str,
) -> Option<OwnedValue> {
    bus.call_method(
        Some(name),
        path,
        Some(PROPERTIES),
        "Get",
        &(interface, property),
    )
    .ok()?
    .body()
    .deserialize::<OwnedValue>()
    .ok()
}

/// What the battery and the network say.
#[derive(Debug, Default, PartialEq)]
struct Power {
    /// Percent, if there is a battery.
    battery: Option<f64>,
    charging: bool,
    /// NetworkManager's state: 70 is fully connected, 60 site only, 50 local only, below is not
    /// connected; `None` without NetworkManager.
    network: Option<u32>,
}

impl Power {
    fn read() -> Power {
        let Some(bus) = connect(true) else {
            return Power::default();
        };
        const DEVICE: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
        const UPOWER: &str = "org.freedesktop.UPower";
        let present = property(
            &bus,
            UPOWER,
            DEVICE,
            "org.freedesktop.UPower.Device",
            "IsPresent",
        )
        .and_then(|v| bool::try_from(v).ok())
        .unwrap_or(false);
        let battery = present
            .then(|| {
                property(
                    &bus,
                    UPOWER,
                    DEVICE,
                    "org.freedesktop.UPower.Device",
                    "Percentage",
                )
                .and_then(|v| f64::try_from(v).ok())
            })
            .flatten();
        // UPower's State: 1 charging, 4 fully charged, 5 pending charge.
        let charging = property(
            &bus,
            UPOWER,
            DEVICE,
            "org.freedesktop.UPower.Device",
            "State",
        )
        .and_then(|v| u32::try_from(v).ok())
        .is_some_and(|s| matches!(s, 1 | 4 | 5));
        let network = property(
            &bus,
            "org.freedesktop.NetworkManager",
            "/org/freedesktop/NetworkManager",
            "org.freedesktop.NetworkManager",
            "State",
        )
        .and_then(|v| u32::try_from(v).ok());
        Power {
            battery,
            charging,
            network,
        }
    }

    /// The exceptions, in words.
    fn worth_saying(&self) -> Vec<String> {
        let mut said = Vec::new();
        if let Some(percent) = self.battery
            && percent < LOW_BATTERY
            && !self.charging
        {
            said.push(format!("battery low ({percent:.0}%, not charging)"));
        }
        match self.network {
            Some(0..50) => said.push("no network connection".into()),
            Some(50..70) => said.push("network without internet".into()),
            _ => {}
        }
        said
    }

    fn describe(&self) -> Vec<String> {
        let mut said = Vec::new();
        match self.battery {
            Some(percent) => said.push(format!(
                "battery {percent:.0}%, {}",
                if self.charging {
                    "charging or full"
                } else {
                    "on battery"
                }
            )),
            None => said.push("no battery (mains power)".into()),
        }
        said.push(match self.network {
            Some(70..) => "online".into(),
            Some(50..70) => "network without internet".into(),
            Some(_) => "no network connection".into(),
            None => "network state unknown".into(),
        });
        said
    }
}

/// Battery and network.
#[derive(Debug)]
pub struct System;

impl Provider for System {
    fn name(&self) -> &'static str {
        "system"
    }

    fn about(&self) -> &'static str {
        "battery and network"
    }

    fn status(&self, _world: &World<'_>) -> Option<Line> {
        let said = Power::read().worth_saying();
        (!said.is_empty()).then(|| Line::new(self.name(), format!("System: {}", said.join(", "))))
    }

    fn lookup(&self, _world: &World<'_>, _query: &str) -> Vec<Line> {
        vec![Line::new(
            self.name(),
            format!("System: {}", Power::read().describe().join(", ")),
        )]
    }
}

/// A media player's state.
#[derive(Debug, Clone, PartialEq)]
struct Playing {
    player: String,
    status: String,
    title: Option<String>,
    artist: Option<String>,
}

impl Playing {
    fn describe(&self) -> String {
        let what = match (&self.artist, &self.title) {
            (Some(artist), Some(title)) => format!("{artist} – {title}"),
            (None, Some(title)) => title.clone(),
            _ => "something".into(),
        };
        format!("{} in {}: {what}", self.status, self.player)
    }
}

/// The MPRIS players on the session bus.
fn players() -> Vec<Playing> {
    let Some(bus) = connect(false) else {
        return Vec::new();
    };
    let names: Vec<String> = bus
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "ListNames",
            &(),
        )
        .ok()
        .and_then(|reply| reply.body().deserialize().ok())
        .unwrap_or_default();
    const PATH: &str = "/org/mpris/MediaPlayer2";
    names
        .iter()
        .filter(|n| n.starts_with("org.mpris.MediaPlayer2."))
        .filter_map(|name| {
            let status = property(
                &bus,
                name,
                PATH,
                "org.mpris.MediaPlayer2.Player",
                "PlaybackStatus",
            )
            .and_then(|v| String::try_from(v).ok())?;
            let player = property(&bus, name, PATH, "org.mpris.MediaPlayer2", "Identity")
                .and_then(|v| String::try_from(v).ok())
                .unwrap_or_else(|| {
                    name.trim_start_matches("org.mpris.MediaPlayer2.")
                        .to_owned()
                });
            let metadata: Option<std::collections::HashMap<String, OwnedValue>> = property(
                &bus,
                name,
                PATH,
                "org.mpris.MediaPlayer2.Player",
                "Metadata",
            )
            .and_then(|v| v.try_into().ok());
            let text = |key: &str| {
                let value = metadata.as_ref()?.get(key)?.try_clone().ok()?;
                String::try_from(value.clone())
                    .ok()
                    .or_else(|| Vec::<String>::try_from(value).ok().map(|v| v.join(", ")))
                    .filter(|s| !s.is_empty())
            };
            Some(Playing {
                player,
                status,
                title: text("xesam:title"),
                artist: text("xesam:artist"),
            })
        })
        .collect()
}

/// What is playing.
#[derive(Debug)]
pub struct Media;

impl Provider for Media {
    fn name(&self) -> &'static str {
        "media"
    }

    fn about(&self) -> &'static str {
        "media players and what they play"
    }

    fn status(&self, _world: &World<'_>) -> Option<Line> {
        let playing: Vec<String> = players()
            .iter()
            .filter(|p| p.status == "Playing")
            .map(Playing::describe)
            .collect();
        (!playing.is_empty()).then(|| Line::new(self.name(), playing.join("; ")))
    }

    fn lookup(&self, _world: &World<'_>, _query: &str) -> Vec<Line> {
        players()
            .iter()
            .map(|p| Line::new(self.name(), p.describe()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exceptions_reach_the_status_line() {
        let fine = Power {
            battery: Some(80.0),
            charging: false,
            network: Some(70),
        };
        assert!(fine.worth_saying().is_empty());
        let low = Power {
            battery: Some(12.4),
            charging: false,
            network: Some(20),
        };
        assert_eq!(
            low.worth_saying(),
            ["battery low (12%, not charging)", "no network connection"]
        );
        let plugged = Power {
            battery: Some(12.0),
            charging: true,
            network: None,
        };
        assert!(plugged.worth_saying().is_empty());
        assert_eq!(
            plugged.describe(),
            ["battery 12%, charging or full", "network state unknown"]
        );
    }

    #[test]
    fn a_player_in_words() {
        let playing = Playing {
            player: "Spotify".into(),
            status: "Playing".into(),
            title: Some("Teardrop".into()),
            artist: Some("Massive Attack".into()),
        };
        assert_eq!(
            playing.describe(),
            "Playing in Spotify: Massive Attack – Teardrop"
        );
    }
}
