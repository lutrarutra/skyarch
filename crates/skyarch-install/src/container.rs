//! Ending the container `archinstall` starts in the new system to set the keymap.
//!
//! `systemd-nspawn` has machined put it into a scope of its own, outside this service's group. Killing
//! nspawn leaves it running, with the new system in its own mounts, and then the disk's encryption can't
//! be closed. So machined is asked to end it.

use std::time::{Duration, Instant};

use zbus::blocking::proxy::Builder;
use zbus::blocking::{Connection, Proxy, connection};

use crate::medium::Medium;

/// The name `archinstall` gives it (lib/boot.py).
const NAME: &str = "archinstall";

/// Ends it if it runs, and waits until it is gone.
pub fn end(_: Medium) -> Result<(), String> {
    // A connection of its own, with an end to the waiting for an answer: this runs when things have gone
    // wrong already.
    let connection = connection::Builder::system()
        .map(|builder| builder.method_timeout(Duration::from_secs(5)))
        .and_then(connection::Builder::build)
        .map_err(|e| format!("archinstall's container: {e}"))?;
    end_on(&connection, Duration::from_secs(10))
}

/// First as its own init system wants it, for `patience`, then at once.
fn end_on(connection: &Connection, patience: Duration) -> Result<(), String> {
    let ended = (|| {
        let machined: Proxy = Builder::new(connection)
            .destination("org.freedesktop.machine1")?
            .path("/org/freedesktop/machine1")?
            .interface("org.freedesktop.machine1.Manager")?
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()?;
        if !known(machined.call("TerminateMachine", &(NAME)))? || gone(&machined, patience)? {
            return Ok(true);
        }
        let killed = machined.call("KillMachine", &(NAME, "all", libc::SIGKILL));
        Ok(!known(killed)? || gone(&machined, patience)?)
    })();
    match ended {
        Ok(true) => Ok(()),
        Ok(false) => Err("archinstall's container doesn't end".into()),
        Err::<_, zbus::Error>(e) => Err(format!("archinstall's container: {e}")),
    }
}

/// Whether machined knew the container it was asked about.
fn known(answer: zbus::Result<()>) -> zbus::Result<bool> {
    match answer {
        Ok(()) => Ok(true),
        Err(zbus::Error::MethodError(name, _, _))
            if name.as_str() == "org.freedesktop.machine1.NoSuchMachine" =>
        {
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

fn gone(machined: &Proxy, patience: Duration) -> zbus::Result<bool> {
    let until = Instant::now() + patience;
    loop {
        let asked = machined.call_method("GetMachine", &(NAME));
        if !known(asked.map(|_| ()))? {
            return Ok(true);
        }
        if Instant::now() >= until {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(100).min(patience));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};
    use zbus::zvariant::OwnedObjectPath;

    #[derive(Debug, zbus::DBusError)]
    #[zbus(prefix = "org.freedesktop.machine1")]
    enum Error {
        #[zbus(error)]
        ZBus(zbus::Error),
        NoSuchMachine(String),
    }

    /// Stands in for machined.
    struct Machined {
        runs: bool,
        /// How often it is still there after being asked to end; None: until it is killed.
        lingers: Option<u32>,
        ending: bool,
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl Machined {
        fn find(&self, call: &str, name: &str) -> Result<(), Error> {
            assert_eq!(name, NAME);
            let mut calls = self.calls.lock().unwrap();
            if calls.last().is_none_or(|last| last != call) {
                calls.push(call.into());
            }
            if self.runs {
                Ok(())
            } else {
                Err(Error::NoSuchMachine("No machine known".into()))
            }
        }
    }

    #[zbus::interface(name = "org.freedesktop.machine1.Manager")]
    impl Machined {
        fn terminate_machine(&mut self, name: &str) -> Result<(), Error> {
            self.find("terminate", name)?;
            self.ending = true;
            Ok(())
        }

        fn kill_machine(&mut self, name: &str, whom: &str, signal: i32) -> Result<(), Error> {
            self.find("kill", name)?;
            assert_eq!((whom, signal), ("all", 9));
            self.runs = false;
            Ok(())
        }

        fn get_machine(&mut self, name: &str) -> Result<OwnedObjectPath, Error> {
            if let (true, Some(left)) = (self.ending, self.lingers) {
                self.runs = left > 0;
                self.lingers = Some(left.saturating_sub(1));
            }
            self.find("get", name)?;
            Ok(OwnedObjectPath::try_from("/org/freedesktop/machine1/machine/archinstall").unwrap())
        }
    }

    fn calls_to_end(runs: bool, lingers: Option<u32>) -> Vec<String> {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let machined = Machined {
            runs,
            lingers,
            ending: false,
            calls: calls.clone(),
        };
        let (service, client) = UnixStream::pair().unwrap();
        let guid = zbus::Guid::generate();
        let service = std::thread::spawn(move || {
            connection::Builder::async_io_unix_stream(service)
                .server(guid)
                .unwrap()
                .p2p()
                .serve_at("/org/freedesktop/machine1", machined)
                .unwrap()
                .build()
                .unwrap()
        });
        let client = connection::Builder::async_io_unix_stream(client)
            .p2p()
            .build()
            .unwrap();
        let _service = service.join().unwrap();
        end_on(&client, Duration::from_millis(400)).unwrap();
        calls.lock().unwrap().clone()
    }

    #[test]
    fn the_container_is_waited_for_and_killed_if_it_stays() {
        assert_eq!(calls_to_end(false, None), ["terminate"], "none runs");
        assert_eq!(calls_to_end(true, Some(0)), ["terminate", "get"]);
        assert_eq!(calls_to_end(true, Some(2)), ["terminate", "get"]);
        assert_eq!(
            calls_to_end(true, None),
            ["terminate", "get", "kill", "get"]
        );
    }
}
