//! The system's own parts of the bar's end: what each service says, as an [`Entry`]. Each part is on its
//! own; which comes where is in [`order`](super::order). Without GTK.

use skyarch_settings::panel::About;
use skyarch_system::bluetooth::Bluetooth;
use skyarch_system::network::{By, Glance, Internet};
use skyarch_system::power::{Battery, Power, State as Charge};
use skyarch_system::sound::Sound;

use super::entry::{Entry, Icon, Id, Opens, Place, State};
use crate::notes::Bell;

/// The parts' names: stable, for the style and for whoever arranges them.
pub const MICROPHONE: &str = "microphone";
pub const NETWORK: &str = "network";
pub const BLUETOOTH: &str = "bluetooth";
pub const SOUND: &str = "sound";
pub const BATTERY: &str = "battery";
pub const NOTIFICATIONS: &str = "notifications";

/// From this charge on the bar says how much is left, and from the next that it's urgent.
const LOW: u8 = 20;
const URGENT: u8 = 10;

fn part(name: &'static str, icon: &'static str, spoken: String, about: About, rank: u8) -> Entry {
    Entry {
        id: Id::Own(name),
        icon: Icon::Own(icon),
        overlay: Icon::None,
        text: String::new(),
        spoken,
        hint: String::new(),
        state: State::Plain,
        opens: Opens::Panel(about),
        place: Place::Bar(rank),
    }
}

/// None where another program shows the notifications. It says how many, never of what or whom.
pub fn notifications(now: Bell) -> Option<Entry> {
    if !now.serves {
        return None;
    }
    let missed = match now.missed {
        0 => "nothing new".to_owned(),
        count => format!("{count} new"),
    };
    let (icon, quiet) = match now.quiet {
        true => ("lucide-bell-off-symbolic", ", do not disturb"),
        false => ("lucide-bell-symbolic", ""),
    };
    Some(Entry {
        id: Id::Own(NOTIFICATIONS),
        icon: Icon::Own(icon),
        overlay: Icon::None,
        text: String::new(),
        spoken: format!("Notifications: {missed}{quiet}"),
        hint: String::new(),
        state: match (now.missed, now.urgent) {
            (0, _) => State::Quiet,
            (_, true) => State::Warning,
            (_, false) => State::Attention,
        },
        opens: Opens::Notes,
        place: Place::Bar(50),
    })
}

/// None on a computer that NetworkManager has nothing to do for.
pub fn network(now: Glance) -> Option<Entry> {
    let (icon, words) = match now.by {
        By::Nothing => return None,
        By::Off => ("lucide-wifi-off-symbolic", "Wi-Fi is off".to_owned()),
        By::Offline => ("lucide-wifi-off-symbolic", "not connected".to_owned()),
        By::Joining => ("lucide-wifi-zero-symbolic", "connecting".to_owned()),
        By::Cable => ("lucide-ethernet-port-symbolic", "cable".to_owned()),
        By::Wifi(bars) => {
            let (icon, strength) = match bars {
                0 | 1 => ("lucide-wifi-zero-symbolic", "very weak"),
                2 => ("lucide-wifi-low-symbolic", "weak"),
                3 => ("lucide-wifi-high-symbolic", "good"),
                _ => ("lucide-wifi-symbolic", "strong"),
            };
            (icon, format!("Wi-Fi, {strength} signal"))
        }
    };
    let on = matches!(now.by, By::Cable | By::Wifi(_));
    let (state, but) = match now.internet {
        _ if !on => (State::Quiet, ""),
        Internet::None | Internet::Limited => (State::Warning, ", the internet doesn't answer"),
        Internet::Portal => (State::Warning, ", a page has to be filled in first"),
        Internet::Full | Internet::Unknown => (State::Plain, ""),
    };
    let spoken = format!("Network: {words}{but}");
    Some(Entry {
        state,
        ..part(NETWORK, icon, spoken, About::Network, 60)
    })
}

/// None on a computer without an adapter.
pub fn bluetooth(now: &Bluetooth) -> Option<Entry> {
    let adapter = now.adapter.as_ref()?;
    let connected = now.paired.iter().filter(|device| device.connected).count();
    let (icon, state, words) = match (adapter.on, connected) {
        (false, _) => ("lucide-bluetooth-off-symbolic", State::Quiet, "off".into()),
        (_, 0) => (
            "lucide-bluetooth-symbolic",
            State::Quiet,
            "nothing connected".into(),
        ),
        (_, 1) => (
            "lucide-bluetooth-symbolic",
            State::Plain,
            "1 device connected".into(),
        ),
        (_, count) => (
            "lucide-bluetooth-symbolic",
            State::Plain,
            format!("{count} devices connected"),
        ),
    };
    Some(Entry {
        state,
        ..part(
            BLUETOOTH,
            icon,
            format!("Bluetooth: {words}"),
            About::Bluetooth,
            40,
        )
    })
}

/// None where there is nothing to hear with.
pub fn sound(now: &Sound) -> Option<Entry> {
    let output = now.outputs.iter().find(|one| one.default);
    let output = output.or(now.outputs.first())?;
    let (icon, state, words) = match (output.muted, output.percent) {
        (true, _) => ("lucide-volume-x-symbolic", State::Quiet, "muted".into()),
        (_, percent) => {
            let icon = if percent < 50 {
                "lucide-volume-1-symbolic"
            } else {
                "lucide-volume-2-symbolic"
            };
            (icon, State::Plain, format!("{percent} %"))
        }
    };
    Some(Entry {
        state,
        ..part(SOUND, icon, format!("Sound: {words}"), About::Sound, 50)
    })
}

/// Only while something listens to a microphone. Which programs do is in the panel: they name themselves.
pub fn microphone(now: &Sound) -> Option<Entry> {
    if now.listening.is_empty() {
        return None;
    }
    let microphone = now.microphones.iter().find(|one| one.default);
    let microphone = microphone.or(now.microphones.first());
    let (icon, state, words) = match microphone.is_some_and(|one| one.muted) {
        true => (
            "lucide-mic-off-symbolic",
            State::Quiet,
            "muted, though a program listens",
        ),
        false => ("lucide-mic-symbolic", State::Warning, "a program listens"),
    };
    Some(Entry {
        state,
        ..part(
            MICROPHONE,
            icon,
            format!("Microphone: {words}"),
            About::Microphone,
            90,
        )
    })
}

/// None on a computer without a battery of its own.
pub fn battery(now: &Power) -> Option<Entry> {
    let Battery { percent, state, .. } = now.battery.as_ref()?;
    let empties = *state == Charge::Discharging;
    let icon = match (state, percent) {
        (Charge::Charging, _) => "lucide-battery-charging-symbolic",
        (Charge::Full | Charge::Waiting, _) => "lucide-plug-symbolic",
        (_, 0..=5) => "lucide-battery-symbolic",
        (_, 6..=35) => "lucide-battery-low-symbolic",
        (_, 36..=70) => "lucide-battery-medium-symbolic",
        _ => "lucide-battery-full-symbolic",
    };
    let words = match state {
        Charge::Charging => ", charging",
        Charge::Full | Charge::Waiting => ", plugged in",
        Charge::Discharging => "",
    };
    Some(Entry {
        text: match empties && *percent <= LOW {
            true => format!("{percent} %"),
            false => String::new(),
        },
        state: match empties && *percent <= URGENT {
            true => State::Warning,
            false => State::Plain,
        },
        ..part(
            BATTERY,
            icon,
            format!("Battery: {percent} %{words}"),
            About::Power,
            if empties && *percent <= LOW { 80 } else { 70 },
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glance(by: By, internet: Internet) -> (Icon, State, String) {
        let entry = network(Glance { by, internet }).unwrap();
        (entry.icon, entry.state, entry.spoken)
    }

    #[test]
    fn the_bell_tells_how_many_and_no_more() {
        let bell = Bell {
            serves: true,
            missed: 2,
            ..Bell::default()
        };
        assert_eq!(notifications(Bell::default()), None);
        let entry = notifications(bell).unwrap();
        assert_eq!(
            (entry.spoken.as_str(), entry.state),
            ("Notifications: 2 new", State::Attention)
        );
        let quiet = notifications(Bell {
            quiet: true,
            missed: 0,
            ..bell
        })
        .unwrap();
        assert_eq!(
            (quiet.spoken.as_str(), quiet.state),
            ("Notifications: nothing new, do not disturb", State::Quiet)
        );
        assert_eq!(
            notifications(Bell {
                urgent: true,
                ..bell
            })
            .unwrap()
            .state,
            State::Warning
        );
    }

    #[test]
    fn the_network_says_how_it_stands() {
        assert_eq!(network(Glance::default()), None);
        assert_eq!(
            glance(By::Wifi(4), Internet::Full),
            (
                Icon::Own("lucide-wifi-symbolic"),
                State::Plain,
                "Network: Wi-Fi, strong signal".into()
            )
        );
        let (_, state, spoken) = glance(By::Cable, Internet::Portal);
        assert_eq!(state, State::Warning);
        assert_eq!(spoken, "Network: cable, a page has to be filled in first");
        // Off is no fault of the internet's.
        let (icon, state, spoken) = glance(By::Off, Internet::None);
        assert_eq!(icon, Icon::Own("lucide-wifi-off-symbolic"));
        assert_eq!((state, &*spoken), (State::Quiet, "Network: Wi-Fi is off"));
    }

    fn charged(percent: u8, state: Charge) -> Entry {
        let battery = Battery {
            percent,
            state,
            minutes: 100,
            health: 90,
            spared: None,
        };
        let power = Power {
            battery: Some(battery),
            ..Power::default()
        };
        super::battery(&power).unwrap()
    }

    #[test]
    fn a_battery_is_there_only_if_there_is_one() {
        assert_eq!(battery(&Power::default()), None);
        let half = charged(50, Charge::Discharging);
        assert_eq!(half.icon, Icon::Own("lucide-battery-medium-symbolic"));
        assert_eq!((&*half.text, &*half.spoken), ("", "Battery: 50 %"));
        let low = charged(18, Charge::Discharging);
        assert_eq!((&*low.text, low.state), ("18 %", State::Plain));
        assert_eq!(charged(8, Charge::Discharging).state, State::Warning);
        let charging = charged(8, Charge::Charging);
        assert_eq!((&*charging.text, charging.state), ("", State::Plain));
        assert_eq!(charging.spoken, "Battery: 8 %, charging");
    }

    #[test]
    fn a_microphone_shows_only_while_something_listens() {
        let quiet = Sound::default();
        assert_eq!((microphone(&quiet), sound(&quiet)), (None, None));
        let heard = Sound {
            listening: vec!["skyarch's own".into()],
            ..Sound::default()
        };
        let entry = microphone(&heard).unwrap();
        // The program's word for itself isn't in the bar.
        assert_eq!(entry.spoken, "Microphone: a program listens");
        assert_eq!(entry.state, State::Warning);
    }

    #[test]
    fn no_adapter_is_no_bluetooth() {
        assert_eq!(bluetooth(&Bluetooth::default()), None);
    }
}
