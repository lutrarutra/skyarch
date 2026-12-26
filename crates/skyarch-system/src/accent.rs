//! The accent, for other apps. libadwaita asks the desktop portal for it, and of the portal's backends only
//! GNOME's own knows it: so the shell is one too (`org.freedesktop.impl.portal.Settings`), for this alone.
//! `skyarch-shell.portal` and `hyprland-portals.conf` route to it, before GTK's backend, which has the rest.
//! Any program may ask: it is what every window shows.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use zbus::blocking::connection::Builder;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedValue, Value};
use zbus::{fdo, interface};

use crate::Connection;

/// The backend's name; its portal file has the same.
pub const NAME: &str = "org.freedesktop.impl.portal.desktop.skyarch_shell";
/// Where every portal backend has its object.
const PATH: &str = "/org/freedesktop/portal/desktop";
const NAMESPACE: &str = "org.freedesktop.appearance";
const KEY: &str = "accent-color";

/// GNOME's accents by the names in the desktop's setting, as libadwaita has them: it takes the nearest of
/// them to the colour it is told, so it is told just these. The first where the setting says something else.
pub const GNOME: [(&str, u32); 9] = [
    ("blue", 0x35_84_E4),
    ("teal", 0x21_90_A4),
    ("green", 0x3A_94_4A),
    ("yellow", 0xC8_88_00),
    ("orange", 0xED_5B_00),
    ("red", 0xE6_2D_42),
    ("pink", 0xD5_61_99),
    ("purple", 0x91_41_AC),
    ("slate", 0x6F_83_96),
];

type Colour = (f64, f64, f64);

/// The colour of an accent, as the portal has it: from 0 to 1.
fn colour(id: &str) -> Colour {
    let (_, hex) = GNOME
        .into_iter()
        .find(|(name, _)| *name == id)
        .unwrap_or(GNOME[0]);
    let [_, r, g, b] = hex.to_be_bytes().map(|c| f64::from(c) / 255.0);
    (r, g, b)
}

/// The accent on the bus, for as long as this is kept.
#[derive(Debug)]
pub struct Told {
    bus: Connection,
    now: Arc<Mutex<Colour>>,
}

#[derive(Debug)]
struct Settings(Arc<Mutex<Colour>>);

impl Told {
    /// Tells the session's portal the accent of this name.
    pub fn start(id: &str) -> zbus::Result<Told> {
        Self::serve(Builder::session()?.name(NAME)?, id)
    }

    fn serve(bus: Builder<'_>, id: &str) -> zbus::Result<Told> {
        let now = Arc::new(Mutex::new(colour(id)));
        let bus = bus.serve_at(PATH, Settings(now.clone()))?.build()?;
        Ok(Told { bus, now })
    }

    /// Another one was chosen: apps that are open follow.
    pub fn change(&self, id: &str) -> zbus::Result<()> {
        let settings = self.bus.object_server().interface::<_, Settings>(PATH)?;
        let colour = colour(id);
        *self.now.lock().unwrap_or_else(PoisonError::into_inner) = colour;
        zbus::block_on(Settings::setting_changed(
            settings.signal_emitter(),
            NAMESPACE,
            KEY,
            Value::from(colour),
        ))
    }
}

/// Whether the portal, asking for `wanted`, asks for ours: a name, one that ends in `*` or none at all.
fn asks(wanted: &[String]) -> bool {
    wanted.is_empty()
        || wanted.iter().any(|wanted| match wanted.strip_suffix('*') {
            Some(start) => NAMESPACE.starts_with(start),
            None => wanted.is_empty() || wanted == NAMESPACE,
        })
}

#[interface(name = "org.freedesktop.impl.portal.Settings")]
impl Settings {
    fn read_all(
        &self,
        namespaces: Vec<String>,
    ) -> fdo::Result<HashMap<String, HashMap<String, OwnedValue>>> {
        let mut all = HashMap::new();
        if asks(&namespaces) {
            let ours = HashMap::from([(KEY.to_owned(), self.read(NAMESPACE, KEY)?)]);
            all.insert(NAMESPACE.to_owned(), ours);
        }
        Ok(all)
    }

    /// The portal goes on to the next backend when this one doesn't have it.
    fn read(&self, namespace: &str, key: &str) -> fdo::Result<OwnedValue> {
        if (namespace, key) != (NAMESPACE, KEY) {
            return Err(fdo::Error::Failed("only the accent is here".into()));
        }
        let now = *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        OwnedValue::try_from(Value::from(now)).map_err(|e| fdo::Error::Failed(e.to_string()))
    }

    #[zbus(signal)]
    async fn setting_changed(
        emitter: &SignalEmitter<'_>,
        namespace: &str,
        key: &str,
        value: Value<'_>,
    ) -> zbus::Result<()>;

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;

    use zbus::blocking::Proxy;

    use super::*;

    #[test]
    fn the_portal_is_told_the_accent_and_each_change() {
        let (theirs, ours) = UnixStream::pair().unwrap();
        let serving = std::thread::spawn(move || {
            let bus = Builder::async_io_unix_stream(theirs)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p();
            Told::serve(bus, "green").unwrap()
        });
        let bus = Builder::async_io_unix_stream(ours).p2p().build().unwrap();
        let told = serving.join().unwrap();
        let portal = Proxy::new(&bus, NAME, PATH, "org.freedesktop.impl.portal.Settings").unwrap();
        let read = |namespace: &str, key: &str| -> zbus::Result<Colour> {
            let value: OwnedValue = portal.call("Read", &(namespace, key))?;
            Ok(Colour::try_from(value).unwrap())
        };
        assert_eq!(read(NAMESPACE, KEY).unwrap(), colour("green"));
        // The rest is GTK's backend's.
        assert!(read(NAMESPACE, "color-scheme").is_err());
        assert!(read("org.gnome.desktop.interface", KEY).is_err());
        let all = |wanted: &[&str]| -> usize {
            let all: HashMap<String, HashMap<String, OwnedValue>> =
                portal.call("ReadAll", &(wanted,)).unwrap();
            all.values().map(HashMap::len).sum()
        };
        for wanted in [
            &[][..],
            &[""],
            &[NAMESPACE],
            &["org.gnome.*", "org.freedesktop.*"],
        ] {
            assert_eq!(all(wanted), 1, "{wanted:?}");
        }
        assert_eq!(all(&["org.gnome.desktop.interface"]), 0);

        let mut changes = portal.receive_signal("SettingChanged").unwrap();
        told.change("purple").unwrap();
        let change = changes.next().unwrap();
        let body = change.body();
        let (namespace, key, value): (&str, &str, Value<'_>) = body.deserialize().unwrap();
        assert_eq!((namespace, key), (NAMESPACE, KEY));
        assert_eq!(Colour::try_from(value).unwrap(), colour("purple"));
        assert_eq!(read(NAMESPACE, KEY).unwrap(), colour("purple"));
    }

    #[test]
    fn an_accent_nobody_knows_is_the_first() {
        assert_eq!(colour("mauve"), colour("blue"));
        assert_ne!(colour("teal"), colour("blue"));
    }
}
