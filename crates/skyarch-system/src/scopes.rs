//! The Flatpak apps that run, as systemd has them: each start of one gets a scope of its own among the
//! person's units, with all of its processes in it, whether it shows a window or not.

use zbus::blocking::Connection;
use zbus::zvariant::OwnedObjectPath;

use crate::Error;
use crate::logind::systemd;

/// A unit as systemd lists it: its name, seven things more, and its job.
type Listed = (
    String,
    String,
    String,
    String,
    String,
    String,
    OwnedObjectPath,
    u32,
    String,
    OwnedObjectPath,
);

/// The scopes that the app `id` runs in.
pub fn of_app(session: &Connection, id: &str) -> Result<Vec<String>, Error> {
    let (states, patterns) = (["active", "deactivating"], ["app-flatpak-*.scope"]);
    let all: Vec<Listed> = systemd(
        session,
        "ListUnitsByPatterns",
        &(&states[..], &patterns[..]),
    )?;
    let names = all.into_iter().map(|unit| unit.0);
    Ok(names.filter(|name| is_of(name, id)).collect())
}

/// Whether the scope `name` is one of the app `id`: `app-flatpak-org.gnome.clocks-2639153907.scope`.
fn is_of(name: &str, id: &str) -> bool {
    let number = name
        .strip_prefix("app-flatpak-")
        .and_then(|name| name.strip_suffix(".scope"))
        .and_then(|name| name.rsplit_once('-'))
        // systemd writes a dash in a name so.
        .filter(|(app, _)| app.replace("\\x2d", "-") == id)
        .map(|(_, number)| number);
    number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Has all of the scope's processes end; those that don't listen are killed after systemd's usual time.
pub fn end(session: &Connection, scope: &str) -> Result<(), Error> {
    let _job: OwnedObjectPath = systemd(session, "StopUnit", &(scope, "replace"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};

    use zbus::blocking::connection::Builder;
    use zbus::interface;
    use zbus::zvariant::ObjectPath;

    use super::*;

    struct Systemd(Arc<Mutex<Vec<String>>>);
    #[interface(name = "org.freedesktop.systemd1.Manager")]
    impl Systemd {
        fn list_units_by_patterns(&self, states: Vec<String>, like: Vec<String>) -> Vec<Listed> {
            assert_eq!(states, ["active", "deactivating"]);
            assert_eq!(like, ["app-flatpak-*.scope"]);
            let root = || OwnedObjectPath::from(ObjectPath::try_from("/").unwrap());
            let none = String::new;
            ["org.gnome.clocks-12", "org.gnome.Calculator-3"]
                .map(|app| {
                    let name = format!("app-flatpak-{app}.scope");
                    let (a, b, c, d, e) = (none(), none(), none(), none(), none());
                    (name, a, b, c, d, e, root(), 0, none(), root())
                })
                .to_vec()
        }
        fn stop_unit(&self, unit: &str, mode: &str) -> OwnedObjectPath {
            self.0.lock().unwrap().push(format!("{unit} {mode}"));
            ObjectPath::try_from("/job/1").unwrap().into()
        }
    }

    #[test]
    fn an_apps_scopes_are_found_and_ended() {
        let (theirs, ours) = UnixStream::pair().unwrap();
        let done = Arc::<Mutex<Vec<String>>>::default();
        let kept = done.clone();
        let serving = std::thread::spawn(move || {
            Builder::async_io_unix_stream(theirs)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .serve_at("/org/freedesktop/systemd1", Systemd(kept))
                .unwrap()
                .build()
                .unwrap()
        });
        let bus = Builder::async_io_unix_stream(ours).p2p().build().unwrap();
        let _service = serving.join().unwrap();
        let scope = "app-flatpak-org.gnome.clocks-12.scope";
        assert_eq!(of_app(&bus, "org.gnome.clocks"), Ok(vec![scope.to_owned()]));
        assert_eq!(of_app(&bus, "org.gnome.Maps"), Ok(vec![]));
        end(&bus, scope).unwrap();
        assert_eq!(*done.lock().unwrap(), [format!("{scope} replace")]);
    }

    #[test]
    fn a_scope_belongs_to_one_app_only() {
        let clocks = "org.gnome.clocks";
        assert!(is_of(
            "app-flatpak-org.gnome.clocks-2639153907.scope",
            clocks
        ));
        assert!(is_of("app-flatpak-a.b.C-d-1.scope", "a.b.C-d"));
        assert!(is_of("app-flatpak-a.b.C\\x2dd-1.scope", "a.b.C-d"));
        for other in [
            "app-flatpak-org.gnome.clocks.Devel-1.scope",
            "app-flatpak-org.gnome.clocks-extra-1.scope",
            "app-flatpak-org.gnome.clocks-.scope",
            "app-flatpak-org.gnome.clocks.scope",
            "app-flatpak-org.gnome.clocks-1.service",
            "org.gnome.clocks-1.scope",
        ] {
            assert!(!is_of(other, clocks), "{other}");
        }
    }
}
