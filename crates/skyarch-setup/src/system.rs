//! What the windows ask of systemd and of the agent's daemon. The calls wait for their answer.

use std::fs;
use std::path::Path;

use async_channel::Receiver;

use crate::bus::{Bus, follow, object, words};
use crate::lesson::{Answer, Service};

const SYSTEMD: &str = "org.freedesktop.systemd1";
const MANAGER: &str = "org.freedesktop.systemd1.Manager";
const DAEMON: &str = "skyarchd.service";
/// systemd's object for it: a dot is `_2e` in a path.
const DAEMON_PATH: &str = "/org/freedesktop/systemd1/unit/skyarchd_2eservice";
const AGENT: &str = "ai.skyarch.Agent1";
const AGENT_PATH: &str = "/ai/skyarch/Agent1";

/// How it is with the daemon's unit, now and after each change. The kill switch stops it.
pub fn follow_daemon() -> Receiver<Service> {
    follow(Bus::Session, SYSTEMD, DAEMON_PATH.into(), |bus, message| {
        let state = || -> zbus::Result<String> {
            if message.is_none() {
                let manager = object(bus, SYSTEMD, "/org/freedesktop/systemd1", MANAGER)?;
                // Without a subscriber systemd tells no changes, and none of a unit not loaded.
                manager.call_method("Subscribe", &())?;
                manager.call_method("LoadUnit", &(DAEMON,))?;
            }
            object(bus, SYSTEMD, DAEMON_PATH, "org.freedesktop.systemd1.Unit")?
                .get_property("ActiveState")
        };
        match state() {
            Ok(state) => vec![service(&state)],
            Err(e) => {
                eprintln!("skyarch-shell: asking for {DAEMON}: {e}");
                Vec::new()
            }
        }
    })
}

/// While it is stopping it still runs: only once it has stopped has the switch done its work.
fn service(state: &str) -> Service {
    match state {
        "inactive" => Service::Stopped,
        "failed" => Service::Failed,
        _ => Service::Running,
    }
}

/// Starts the daemon, after the kill switch.
pub fn start_daemon() -> Result<(), String> {
    Bus::Session
        .connect()
        .and_then(|bus| {
            object(&bus, SYSTEMD, "/org/freedesktop/systemd1", MANAGER)?
                .call_method("StartUnit", &(DAEMON, "replace"))
        })
        .map(|_| ())
        .map_err(|e| words("systemd", e))
}

/// Puts up a card to practise on.
pub fn practise() -> Result<u32, String> {
    Bus::Session
        .connect()
        .and_then(|bus| object(&bus, AGENT, AGENT_PATH, AGENT)?.call("Practice", &()))
        .map_err(|e| words("The agent", e))
}

/// Takes the card to practise on away: the lesson was left.
pub fn end_practice(id: u32) -> Result<(), String> {
    Bus::Session
        .connect()
        .and_then(|bus| object(&bus, AGENT, AGENT_PATH, AGENT)?.call_method("EndPractice", &(id,)))
        .map(|_| ())
        .map_err(|e| words("The agent", e))
}

/// How each practice card ends, with its number.
pub fn follow_practice() -> Receiver<(u32, Answer)> {
    follow(Bus::Session, AGENT, AGENT_PATH.into(), |_, message| {
        let practised = message.filter(|message| {
            let header = message.header();
            header.member().is_some_and(|m| m == "Practised")
        });
        practised
            .and_then(|m| m.body().deserialize::<(u32, String)>().ok())
            .map(|(id, answer)| (id, Answer::parse(&answer)))
            .into_iter()
            .collect()
    })
}

/// Starts the computer again.
pub fn restart() -> Result<(), String> {
    const LOGIND: &str = "org.freedesktop.login1";
    let ask_anybody = true;
    Bus::System
        .connect()
        .and_then(|bus| {
            object(
                &bus,
                LOGIND,
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
            )?
            .call_method("Reboot", &(ask_anybody,))
        })
        .map(|_| ())
        .map_err(|e| words("The system", e))
}

/// Whether this computer has a battery of its own: one that is carried about gets its disk
/// encrypted unless the person says no.
pub fn is_portable() -> bool {
    is_portable_in(Path::new("/sys/class/power_supply"))
}

fn is_portable_in(supplies: &Path) -> bool {
    let says = |supply: &Path, file: &str, what: &str| {
        fs::read_to_string(supply.join(file)).is_ok_and(|text| text.trim() == what)
    };
    fs::read_dir(supplies)
        .into_iter()
        .flatten()
        .flatten()
        .any(|supply| {
            // A mouse's battery has the scope Device.
            let path = supply.path();
            says(&path, "type", "Battery") && !says(&path, "scope", "Device")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_daemon_has_stopped_only_once_it_has() {
        for state in ["active", "activating", "deactivating", "reloading"] {
            assert_eq!(service(state), Service::Running, "{state}");
        }
        assert_eq!(service("inactive"), Service::Stopped);
        assert_eq!(service("failed"), Service::Failed);
    }

    #[test]
    fn a_mouse_with_a_battery_makes_no_laptop() {
        let folder = std::env::temp_dir().join(format!("skyarch-supplies-{}", std::process::id()));
        let supply = |name: &str, kind: &str, scope: Option<&str>| {
            let supply = folder.join(name);
            fs::create_dir_all(&supply).unwrap();
            fs::write(supply.join("type"), format!("{kind}\n")).unwrap();
            if let Some(scope) = scope {
                fs::write(supply.join("scope"), format!("{scope}\n")).unwrap();
            }
        };
        assert!(!is_portable_in(&folder), "none at all");
        supply("AC", "Mains", None);
        supply("hidpp_battery_0", "Battery", Some("Device"));
        assert!(!is_portable_in(&folder));
        supply("BAT0", "Battery", None);
        assert!(is_portable_in(&folder));
        fs::remove_dir_all(&folder).unwrap();
    }
}
