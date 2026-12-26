//! What a Flatpak app may reach outside its sandbox, in words, from its signed metadata.
//!
//! The metadata is the app's own file, but not its word: Flatpak gives the app exactly what stands
//! there, and the commit it comes with is signed. What isn't known here is told as it stands, so
//! nothing is left out.

use crate::folders::folder;
use crate::metadata::Metadata;
use crate::quoted::{named, quoted};

/// Something an app may reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Permission {
    /// What it is: `the network`.
    pub what: String,
    /// Whether it goes far: to the person's files, passwords or other programs.
    pub broad: bool,
}

impl Permission {
    pub(crate) fn some(what: impl Into<String>) -> Permission {
        Permission {
            what: what.into(),
            broad: false,
        }
    }

    pub(crate) fn broad(what: impl Into<String>) -> Permission {
        Permission {
            what: what.into(),
            broad: true,
        }
    }
}

/// Services on the session's bus that reach beyond their own business, by their names or the
/// beginning of them.
const SERVICES: [(&str, &str); 9] = [
    (
        "org.freedesktop.Flatpak",
        "any program outside its sandbox: it can run what it likes",
    ),
    (
        "org.freedesktop.systemd1",
        "the programs of your session: it can start any",
    ),
    (
        "org.freedesktop.secrets",
        "your keyring, with the passwords in it",
    ),
    (
        "org.gnome.keyring",
        "your keyring, with the passwords in it",
    ),
    ("org.kde.kwalletd", "your keyring, with the passwords in it"),
    ("org.a11y", "what other apps show, and their controls"),
    ("ai.skyarch", "skyarch's agent"),
    ("org.gnome.Shell", "the desktop itself"),
    ("org.freedesktop.impl.portal", "the desktop's own questions"),
];

/// Groups that say nothing of what the app may reach outside its sandbox: what it is, what it is made
/// of and runs on, and the variables set inside. What comes from elsewhere is told on its own.
const QUIET: [&str; 7] = [
    "Application",
    "Runtime",
    "Environment",
    "Extra Data",
    "ExtensionOf",
    "Build",
    "Instance",
];
/// The same of the beginnings of groups' names.
const QUIET_BEGINNINGS: [&str; 1] = ["Extension "];
/// The buses with their groups, and whose services are there.
const BUSES: [(&str, &str); 2] = [
    ("Session Bus Policy", "your session"),
    ("System Bus Policy", "the system"),
];
/// How many kinds of USB devices are named.
const NAMED_DEVICES: usize = 3;

/// What the app `id` with this `metadata` may reach, the broad first. Empty when it is nothing but its
/// own files, a window and the graphics card. `id` is what it is installed as: the name in its metadata
/// is only what it says.
pub fn permissions(id: &str, metadata: &Metadata) -> Vec<Permission> {
    let mut all: Vec<Permission> = Vec::new();
    for (group, keys) in metadata.groups() {
        if let Some((_, whose)) = BUSES.iter().find(|(bus, _)| *bus == group) {
            all.extend(services(id, metadata, group, whose));
        } else if group == "Accessibility Bus Policy" {
            if !services(id, metadata, group, "").is_empty() {
                all.push(Permission::broad(
                    "what other apps show, and their controls",
                ));
            }
        } else if group == "USB Devices" {
            all.extend(usb(metadata));
        } else if group == "X-DConf" {
            all.push(Permission::some("settings of the desktop"));
        } else if group == "Context" {
            all.extend(context(id, metadata));
        } else if group == "Policy Tracker3" {
            all.push(Permission::broad("the index of your files"));
        } else if !QUIET.contains(&group) && !QUIET_BEGINNINGS.iter().any(|b| group.starts_with(b))
        {
            let keys: Vec<&str> = keys.collect();
            all.push(unknown(
                "permission",
                &format!("{group}: {}", keys.join(", ")),
            ));
        }
    }
    // The broad first; otherwise as they came, each once.
    all.sort_by_key(|p| !p.broad);
    let mut seen = Vec::new();
    all.retain(|p| {
        let new = !seen.contains(&p.what);
        seen.push(p.what.clone());
        new
    });
    all
}

/// The group `Context`: the kinds of things Flatpak itself lets an app reach.
fn context(id: &str, metadata: &Metadata) -> Vec<Permission> {
    let list = |key: &str| metadata.list("Context", key);
    let mut all: Vec<Permission> = Vec::new();
    for share in granted(list("shared")) {
        match share {
            "network" => all.push(Permission::some("the network")),
            "ipc" => {}
            other => all.push(unknown("share", other)),
        }
    }
    let sockets = granted(list("sockets"));
    for socket in &sockets {
        match *socket {
            "wayland" | "inherit-wayland-socket" => {}
            // Instead of Wayland, where that is missing: with it, X11 isn't used.
            "fallback-x11" if sockets.contains(&"wayland") => {}
            "x11" | "fallback-x11" => all.push(Permission::some("the windows of X11 apps")),
            "pulseaudio" => all.push(Permission::some("sound and the microphone")),
            "cups" => all.push(Permission::some("printers")),
            "session-bus" => all.push(Permission::broad(
                "every service of your session: it can leave its sandbox",
            )),
            "system-bus" => all.push(Permission::broad("every service of the system")),
            "ssh-auth" => all.push(Permission::broad("your SSH keys, to sign in with")),
            "gpg-agent" => all.push(Permission::broad("your GPG keys, to sign and decrypt with")),
            "pcsc" => all.push(Permission::broad("smart cards and security keys")),
            other => all.push(unknown("socket", other)),
        }
    }
    for device in granted(list("devices")) {
        match device {
            "dri" | "shm" => {}
            "kvm" => all.push(Permission::some("virtual machines")),
            "all" => all.push(Permission::broad(
                "every device, with cameras and keyboards among them",
            )),
            "input" => all.push(Permission::broad(
                "keyboards, mice and game controllers, whatever window has the focus",
            )),
            "usb" => all.push(Permission::broad("USB devices")),
            other => all.push(unknown("device", other)),
        }
    }
    for feature in granted(list("features")) {
        match feature {
            // Programs for other processors of the kind, and memory shared among its own processes.
            "multiarch" | "per-app-dev-shm" => {}
            "bluetooth" => all.push(Permission::some("Bluetooth")),
            "canbus" => all.push(Permission::some("CAN buses, as in cars and machines")),
            "devel" => all.push(Permission::some("what debuggers need of the system")),
            other => all.push(unknown("feature", other)),
        }
    }
    for place in list("filesystems") {
        // `!x` takes it away.
        if !place.starts_with('!') {
            all.push(folder(place, id));
        }
    }
    const KNOWN: [&str; 7] = [
        "shared",
        "sockets",
        "devices",
        "features",
        "filesystems",
        // Folders of the home directory that it gets of its own, and variables.
        "persistent",
        "unset-environment",
    ];
    for (key, value) in metadata.group("Context") {
        if !KNOWN.contains(&key) {
            all.push(unknown("permission", &format!("{key}={}", value.text)));
        }
    }
    all
}

/// The names in `list` that are granted. As Flatpak reads them, the last of `x` and `!x` counts, and
/// `if:x:condition` grants x where the condition holds. Which conditions do is Flatpak's to say, by
/// its version and what it finds when the app starts, and a later `!x` doesn't take them away: so a
/// name with any condition counts as granted.
///
/// The one exception is `if:x11:!has-wayland`, which many apps have: X11 where there is no Wayland.
/// The plain `x11` that comes before it is for versions that don't know conditions.
fn granted(list: &[String]) -> Vec<&str> {
    let mut all: Vec<(&str, bool, bool)> = Vec::new();
    for item in list {
        let condition = item.strip_prefix("if:").and_then(|i| i.split_once(':'));
        let name = match condition {
            Some((name, _)) => name,
            None => item.strip_prefix('!').unwrap_or(item),
        };
        let at = all
            .iter()
            .position(|(n, ..)| *n == name)
            .unwrap_or_else(|| {
                all.push((name, false, false));
                all.len() - 1
            });
        let (_, plain, conditional) = &mut all[at];
        match condition {
            Some(("x11", "!has-wayland")) => *plain = false,
            Some(_) => *conditional = true,
            None => *plain = !item.starts_with('!'),
        }
    }
    let granted = all
        .into_iter()
        .filter(|(_, plain, conditional)| *plain || *conditional);
    granted.map(|(name, ..)| name).collect()
}

/// The USB devices the app may ask for: the desktop's portal hands them out.
fn usb(metadata: &Metadata) -> Vec<Permission> {
    const LISTS: [&str; 2] = ["enumerable-devices", "hidden-devices"];
    let mut all = Vec::new();
    let devices = metadata.list("USB Devices", LISTS[0]);
    if devices
        .iter()
        .any(|d| d.split('+').any(|rule| rule == "all"))
    {
        all.push(Permission::some("any USB device, if you allow it"));
    } else if !devices.is_empty() {
        let first = devices.iter().take(NAMED_DEVICES).map(|d| named(d));
        let mut named = first.collect::<Vec<String>>().join(", ");
        if devices.len() > NAMED_DEVICES {
            named += &format!(" and {} more kinds", devices.len() - NAMED_DEVICES);
        }
        all.push(Permission::some(format!(
            "USB devices ({named}), if you allow it"
        )));
    }
    for (key, value) in metadata.group("USB Devices") {
        if !LISTS.contains(&key) {
            all.push(unknown("permission", &format!("USB {key}={}", value.text)));
        }
    }
    all
}

fn unknown(kind: &str, name: &str) -> Permission {
    Permission::broad(format!(
        "the {kind} {}, which skyarch doesn't know",
        quoted(name)
    ))
}

/// The services of a bus the app may talk to. Its own name isn't one of them.
fn services(own: &str, metadata: &Metadata, bus: &str, whose: &str) -> Vec<Permission> {
    let mut all = Vec::new();
    let mut others = Vec::new();
    for (name, how) in metadata.group(bus) {
        match how.text.as_str() {
            "none" | "see" => continue,
            "talk" | "own" => {}
            other => {
                all.push(unknown("permission", &format!("{name}={other}")));
                continue;
            }
        }
        if name == own || name.starts_with(&format!("{own}.")) {
            continue;
        }
        // `org.*` holds everything below it, and so any of the known ones there.
        let below = name.strip_suffix('*').map(|n| n.trim_end_matches('.'));
        let known = SERVICES.iter().find(|(service, _)| {
            name.starts_with(service) || below.is_some_and(|below| service.starts_with(below))
        });
        match known {
            Some(_) if below.is_some_and(|b| b.split('.').count() < 3) => {
                all.push(Permission::broad(format!(
                    "{whose}'s services {}",
                    named(name)
                )));
            }
            Some((_, what)) => all.push(Permission::broad(*what)),
            None => others.push(named(name)),
        }
    }
    if !others.is_empty() {
        all.push(Permission::some(format!(
            "{whose}'s services {}",
            others.join(", ")
        )));
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::Value;

    fn told(metadata: &[(&str, &str, &str)]) -> Vec<(String, bool)> {
        permissions("org.example.App", &Metadata::of(metadata))
            .into_iter()
            .map(|p| (p.what, p.broad))
            .collect()
    }

    pub(crate) fn some(what: &str) -> (String, bool) {
        (what.into(), false)
    }

    fn broad(what: &str) -> (String, bool) {
        (what.into(), true)
    }

    #[test]
    fn an_ordinary_app_reaches_little() {
        let bus = "Session Bus Policy";
        assert_eq!(
            told(&[
                ("Application", "name", "org.example.App"),
                ("Application", "runtime", "org.gnome.Platform/x86_64/51"),
                ("Context", "shared", "network;ipc;"),
                ("Context", "sockets", "wayland;fallback-x11;pulseaudio;"),
                ("Context", "devices", "dri;"),
                (
                    "Context",
                    "filesystems",
                    "xdg-download;xdg-run/gvfsd;xdg-config/kdeglobals:ro;"
                ),
                (bus, "org.example.App.Helper", "own"),
                (bus, "org.gtk.vfs.*", "talk"),
                (bus, "org.mpris.MediaPlayer2.App", "own"),
                (bus, "org.freedesktop.Notifications", "none"),
            ]),
            [
                some("the network"),
                some("sound and the microphone"),
                some("your Downloads folder"),
                some("the folder xdg-run/gvfsd"),
                some("the folder ~/.config/kdeglobals, to read"),
                some("your session's services org.gtk.vfs.*, org.mpris.MediaPlayer2.App"),
            ]
        );
        let none = told(&[
            ("Application", "name", "a.b.C"),
            ("Context", "shared", "ipc;"),
            ("Context", "sockets", "wayland;"),
        ]);
        assert!(none.is_empty(), "{none:?}");
    }

    #[test]
    fn what_goes_far_is_told_first() {
        assert_eq!(
            told(&[
                ("Context", "shared", "network;"),
                ("Context", "sockets", "x11;session-bus;ssh-auth;"),
                ("Context", "devices", "all;"),
                ("Context", "filesystems", "home;host:ro;"),
            ]),
            [
                broad("every service of your session: it can leave its sandbox"),
                broad("your SSH keys, to sign in with"),
                broad("every device, with cameras and keyboards among them"),
                broad("all your files"),
                broad("all files, yours and the computer's, to read"),
                some("the network"),
                some("the windows of X11 apps"),
            ]
        );
    }

    #[test]
    fn a_service_that_starts_programs_or_knows_secrets_is_broad() {
        for (name, is_broad) in [
            ("org.freedesktop.Flatpak", true),
            ("org.freedesktop.Flatpak.Development", true),
            ("org.freedesktop.*", true),
            ("org.*", true),
            ("*", true),
            ("org.freedesktop.secrets", true),
            ("org.freedesktop.Notifications", false),
            ("com.canonical.AppMenu.Registrar", false),
        ] {
            let said = told(&[("Session Bus Policy", name, "talk")]);
            assert_eq!(said[0].1, is_broad, "{name}");
        }
    }

    #[test]
    fn what_isnt_known_is_told_as_it_stands() {
        assert_eq!(
            told(&[("Context", "sockets", "telepathy;!x11;")]),
            [broad("the socket “telepathy”, which skyarch doesn't know")]
        );
    }

    #[test]
    fn a_name_that_only_looks_empty_is_told() {
        // GLib keeps a space that isn't ASCII, and so it is a name Flatpak would take as it stands.
        let mut metadata = Metadata::default();
        let value = Value {
            text: "\u{a0}host;".into(),
            list: vec!["\u{a0}host".into(), "host".into()],
        };
        metadata.insert("Context", "filesystems", value.clone());
        // Another key and another group to GLib, which Flatpak doesn't look at.
        metadata.insert("Context", "filesystems\u{a0}", value.clone());
        metadata.insert("Context\u{a0}", "filesystems", value);
        let all: Vec<String> = permissions("org.example.App", &metadata)
            .into_iter()
            .map(|p| p.what)
            .collect();
        assert_eq!(all.len(), 4, "{all:?}");
        assert!(all.contains(&"all files, yours and the computer's".to_owned()));
    }

    #[test]
    fn a_condition_grants_what_it_does_here() {
        let x11 = [some("the windows of X11 apps")];
        for (sockets, grants) in [
            ("x11;if:x11:!has-wayland;wayland", false),
            ("if:x11:!has-wayland;wayland", false),
            ("fallback-x11;wayland", false),
            ("x11;!x11;wayland", false),
            ("fallback-x11", true),
            ("x11;wayland", true),
            // The last one counts.
            ("if:x11:!has-wayland;x11", true),
            ("x11;if:x11:!has-wayland;if:x11:has-something", true),
            ("if:x11:true", true),
            // Another may hold, whatever it says and wherever it stands.
            ("if:x11:has-something;!x11", true),
            ("if:x11:false", true),
        ] {
            let said = told(&[("Context", "sockets", sockets)]);
            assert_eq!(said == x11, grants, "{sockets}: {said:?}");
            assert!(grants || said.is_empty(), "{sockets}: {said:?}");
        }
        assert_eq!(
            told(&[("Context", "devices", "all;if:all:!has-usb-portal")]).len(),
            1
        );
    }

    #[test]
    fn a_condition_hides_nothing_that_goes_far() {
        // Flatpak grants each of these; the last one where it finds no Wayland.
        for list in [
            "if:NAME:true;!NAME",
            "if:NAME:true;NAME;if:NAME:!has-wayland",
            "NAME;if:NAME:!has-wayland",
            "if:NAME:!has-wayland",
            "NAME;if:NAME:false",
            "!NAME;if:NAME:a:b",
        ] {
            for (key, name) in [
                ("sockets", "session-bus"),
                ("devices", "all"),
                ("shared", "network"),
                ("features", "bluetooth"),
            ] {
                let list = list.replace("NAME", name);
                let said = told(&[("Context", key, &list)]);
                assert_eq!(said, told(&[("Context", key, name)]), "{key}={list}");
                assert_eq!(said.len(), 1, "{key}={list}");
            }
        }
        assert!(told(&[("Context", "sockets", "session-bus;!session-bus")]).is_empty());
    }

    #[test]
    fn whatever_the_metadata_says_is_told_or_known_to_be_harmless() {
        assert_eq!(
            told(&[
                ("Context", "features", "devel;canbus;multiarch;x-ray"),
                ("Context", "persistent", ".mozilla;"),
                ("Context", "allowance", "much"),
                ("Accessibility Bus Policy", "org.example.Other", "talk"),
                (
                    "USB Devices",
                    "enumerable-devices",
                    "vnd:0fd9;vnd:1234+dev:0001"
                ),
                ("USB Devices", "hidden-devices", "vnd:0fd9+dev:0063"),
                ("Session Bus Policy", "org.example.Other", "rule"),
                ("Policy Something", "key", "value"),
                ("Telepathy", "thoughts", "all"),
                ("Environment", "GTK_THEME", "x"),
                ("Extension org.example.App.Locale", "directory", "share"),
            ]),
            [
                broad("what other apps show, and their controls"),
                broad("the feature “x-ray”, which skyarch doesn't know"),
                broad("the permission “allowance=much”, which skyarch doesn't know"),
                broad("the permission “Policy Something: key”, which skyarch doesn't know"),
                broad("the permission “org.example.Other=rule”, which skyarch doesn't know"),
                broad("the permission “Telepathy: thoughts”, which skyarch doesn't know"),
                some("what debuggers need of the system"),
                some("CAN buses, as in cars and machines"),
                some("USB devices (vnd:0fd9, vnd:1234+dev:0001), if you allow it"),
            ]
        );
        assert_eq!(
            told(&[("USB Devices", "enumerable-devices", "all")]),
            [some("any USB device, if you allow it")]
        );
    }

    #[test]
    fn an_app_that_calls_itself_another_gets_nothing_hidden() {
        let said = told(&[
            ("Application", "name", "org.freedesktop"),
            ("Context", "filesystems", "~/.var/app/org.freedesktop/x"),
            ("Session Bus Policy", "org.freedesktop.Flatpak", "talk"),
        ]);
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said.iter().all(|(_, broad)| *broad), "{said:?}");
    }
}
