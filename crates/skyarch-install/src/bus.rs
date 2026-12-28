//! `ai.skyarch.Install1`, on the system bus (or the session bus with `--pretend`).

use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::time::Duration;

use zbus::blocking::{Connection, connection};
use zbus::interface;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{self, Value};

use crate::answers::{Answers, Error};
use crate::disks::{self, Disk, Sources};
use crate::job::{self, Progress, Reporter, Stage};
use crate::keys::Pretended;
use crate::{Backend, password, pretend, space};

const NAME: &str = "ai.skyarch.Install1";
const PATH: &str = "/ai/skyarch/Install1";
/// The polkit action for installing.
const ACTION: &str = "ai.skyarch.install";

pub struct Install1 {
    backend: Backend,
    progress: Progress,
}

/// Serves the interface until the service is stopped.
pub fn serve(backend: Backend) -> zbus::Result<()> {
    let builder = match backend {
        Backend::Real => connection::Builder::system()?,
        Backend::Pretend { .. } => connection::Builder::session()?,
    };
    let real = backend.is_real();
    let _connection = offer(builder, backend)?.name(NAME)?.build()?;
    if !real {
        eprintln!("skyarch-installd: pretending, as {NAME} on the session bus");
    }
    loop {
        std::thread::park();
    }
}

/// Adds the interface, and to a pretended install the one that presses its keys.
fn offer(builder: connection::Builder, backend: Backend) -> zbus::Result<connection::Builder> {
    let builder = match &backend {
        Backend::Real => builder,
        Backend::Pretend { hands, .. } => builder.serve_at(PATH, Pretend(hands.clone()))?,
    };
    let install = Install1 {
        backend,
        progress: Progress::default(),
    };
    builder.serve_at(PATH, install)
}

/// Only with `--pretend`: stands in for the keyboard.
struct Pretend(Pretended);

#[interface(name = "ai.skyarch.Install1.Pretend")]
impl Pretend {
    /// Presses Super+Y, or lets go of it.
    fn hold(&self, down: bool) {
        self.0.hold(down);
    }
}

impl Install1 {
    fn list(&self) -> Result<Vec<Disk>, Error> {
        match self.backend {
            Backend::Real => {
                // Said with the disks, the first thing the window asks for.
                installs_on(std::env::consts::ARCH)?;
                let mut disks = disks::list(&Sources::system())
                    .map_err(|e| Error::Disk(format!("The disks can't be read: {e}")))?;
                space::look(&mut disks);
                Ok(disks)
            }
            Backend::Pretend { .. } => Ok(pretend::disks()),
        }
    }
}

/// Whether there is an installer for this processor: archinstall and the packages are Arch's own,
/// which are for x86_64 only.
fn installs_on(arch: &str) -> Result<(), Error> {
    if arch == "x86_64" {
        return Ok(());
    }
    Err(Error::Disk(format!(
        "skyarch can't be installed this way on this computer, only on one with an Intel or AMD \
         processor (x86_64; this is {arch}). On a Mac it's installed from macOS, with Asahi's installer"
    )))
}

#[interface(name = "ai.skyarch.Install1")]
impl Install1 {
    /// The computer's disks, largest first, as JSON (docs/onboarding.md).
    fn disks(&self) -> Result<String, Error> {
        serde_json::to_string(&self.list()?).map_err(|e| Error::Disk(e.to_string()))
    }

    /// Asks for Super+Y to be held (`State` is `confirm`), then installs: on the disk, erased, or beside what is on it.
    /// `secrets` is the reading end of a pipe with the passwords.
    async fn start(
        &self,
        answers: &str,
        secrets: zvariant::OwnedFd,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<(), Error> {
        let real = self.backend.is_real();
        if real {
            allowed(connection, &header).await?;
        }
        let answers = Answers::parse(answers)?;
        let disk = answers.check(&self.list()?)?;
        let warning = if real {
            if !job::uefi().unwrap_or(false) {
                return Err(Error::Disk(
                    "This computer started the old way (BIOS). skyarch needs UEFI: look for it in \
                     the computer's firmware settings"
                        .into(),
                ));
            }
            online(connection).await?
        } else {
            ""
        };
        let secrets = password::read(OwnedFd::from(secrets), Duration::from_secs(5))
            .map_err(|e| Error::Invalid(format!("The passwords: {e}")))?;
        answers.check_secrets(&secrets)?;
        self.progress
            .begin()
            .map_err(|why| Error::Progress(why.into()))?;
        let reporter = Reporter {
            progress: self.progress.clone(),
            connection: connection.clone().into(),
        };
        let by = header
            .sender()
            .map_or_else(String::new, ToString::to_string);
        job::start(
            self.backend.clone(),
            answers,
            disk,
            secrets,
            warning,
            by,
            reporter,
        );
        Ok(())
    }

    /// Stops the install, until the disk is first written to. `State` is `ready` again then.
    async fn cancel(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<(), Error> {
        if self.backend.is_real() {
            allowed(connection, &header).await?;
        }
        self.progress
            .cancel()
            .map_err(|why| Error::Progress(why.into()))
    }

    /// `ready`, `confirm`, `installing`, `done` or `failed`.
    #[zbus(property)]
    fn state(&self) -> &str {
        self.progress.get().state.name()
    }

    /// `checking`, `disk`, `base`, `desktop`, `settings` or `finishing`.
    #[zbus(property)]
    fn stage(&self) -> &str {
        self.progress.get().stage.name()
    }

    /// While `State` is `confirm`: what the keys have to be held for, as JSON
    /// (docs/onboarding.md). Empty otherwise.
    #[zbus(property)]
    fn confirm(&self) -> String {
        let status = self.progress.get();
        let json = status.confirm.as_ref().map(serde_json::to_string);
        json.and_then(Result::ok).unwrap_or_default()
    }

    /// While `State` is `confirm`: whether the keys are down.
    #[zbus(property)]
    fn holding(&self) -> bool {
        self.progress.get().holding
    }

    /// Why it failed, or wasn't begun, in words.
    #[zbus(property)]
    fn message(&self) -> String {
        self.progress.get().message.clone()
    }

    /// The other systems in skyarch's start menu, for the state `done`. None on a whole disk.
    #[zbus(property)]
    fn menu(&self) -> Vec<String> {
        self.progress.get().menu.clone()
    }

    /// A line of what is going on.
    #[zbus(signal)]
    async fn progress(emitter: &SignalEmitter<'_>, stage: &str, line: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn finished(emitter: &SignalEmitter<'_>, ok: bool, message: &str) -> zbus::Result<()>;
}

/// Asks polkit whether the caller may install.
async fn allowed(connection: &zbus::Connection, header: &Header<'_>) -> Result<(), Error> {
    let caller = header
        .sender()
        .ok_or_else(|| Error::Denied("The caller has no name".into()))?;
    let subject = (
        "system-bus-name",
        HashMap::from([("name", Value::from(caller.as_str()))]),
    );
    const MAY_ASK_THE_USER: u32 = 1;
    let reply = connection
        .call_method(
            Some("org.freedesktop.PolicyKit1"),
            "/org/freedesktop/PolicyKit1/Authority",
            Some("org.freedesktop.PolicyKit1.Authority"),
            "CheckAuthorization",
            &(
                subject,
                ACTION,
                HashMap::<&str, &str>::new(),
                MAY_ASK_THE_USER,
                "",
            ),
        )
        .await?;
    let (yes, _, _): (bool, bool, HashMap<String, String>) =
        reply.body().deserialize().map_err(Error::ZBus)?;
    if yes {
        Ok(())
    } else {
        Err(Error::Denied("You may not install on this computer".into()))
    }
}

/// Packages come from the network, so without one nothing is begun. Gives a warning, or nothing.
async fn online(connection: &zbus::Connection) -> Result<&'static str, Error> {
    let nm = zbus::Proxy::new(
        connection,
        "org.freedesktop.NetworkManager",
        "/org/freedesktop/NetworkManager",
        "org.freedesktop.NetworkManager",
    )
    .await?;
    network(nm.get_property("State").await.unwrap_or(0))
}

/// What NetworkManager's state (NMState) means here.
fn network(state: u32) -> Result<&'static str, Error> {
    const ASLEEP: u32 = 10;
    const CONNECTING: u32 = 40;
    const CONNECTED_GLOBAL: u32 = 70;
    match state {
        // Not connected to anything: after erasing the disk this could only fail.
        ASLEEP..=CONNECTING => Err(Error::Network(
            "The computer isn't connected to a network".into(),
        )),
        CONNECTED_GLOBAL => Ok(""),
        // Connected, but NetworkManager couldn't reach its test page, or it doesn't say. Some networks
        // block that page and nothing else.
        _ => Ok(
            "The internet may not be reachable from this network. Without it the install fails after \
             the disk was written to",
        ),
    }
}

fn say(result: zbus::Result<()>) {
    if let Err(e) = result {
        eprintln!("skyarch-installd: telling the bus: {e}");
    }
}

/// Announces the properties as they are now.
pub fn announce(connection: &Connection) {
    say((|| {
        let install = connection.object_server().interface::<_, Install1>(PATH)?;
        let emitter = install.signal_emitter();
        zbus::block_on(async {
            let i = install.get();
            i.stage_changed(emitter).await?;
            i.message_changed(emitter).await?;
            i.menu_changed(emitter).await?;
            i.confirm_changed(emitter).await?;
            i.holding_changed(emitter).await?;
            i.state_changed(emitter).await
        })
    })());
}

pub fn tell_line(connection: &Connection, stage: Stage, line: &str) {
    say((|| {
        let emitter = SignalEmitter::new(connection.inner(), PATH)?;
        zbus::block_on(Install1::progress(&emitter, stage.name(), line))
    })());
}

pub fn tell_finished(connection: &Connection, ok: bool, message: &str) {
    say((|| {
        let emitter = SignalEmitter::new(connection.inner(), PATH)?;
        zbus::block_on(Install1::finished(&emitter, ok, message))
    })());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use zbus::blocking::Proxy;

    /// The interface with a pretended install, and a window's connection to it.
    fn pretending(fail: bool) -> (Connection, Connection) {
        serving(Backend::pretend(fail))
    }

    fn serving(backend: Backend) -> (Connection, Connection) {
        let (service, window) = UnixStream::pair().unwrap();
        let guid = zbus::Guid::generate();
        let service = std::thread::spawn(move || {
            let builder = connection::Builder::async_io_unix_stream(service)
                .server(guid)
                .unwrap()
                .p2p();
            let builder = offer(builder, backend).unwrap();
            builder.build().unwrap()
        });
        let window = connection::Builder::async_io_unix_stream(window)
            .p2p()
            .build()
            .unwrap();
        (service.join().unwrap(), window)
    }

    fn proxy(window: &Connection) -> Proxy<'static> {
        zbus::blocking::proxy::Builder::new(window)
            .destination(NAME)
            .unwrap()
            .path(PATH)
            .unwrap()
            .interface(NAME)
            .unwrap()
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()
            .unwrap()
    }

    /// As the window does it: the first disk, its name typed as `erase`.
    fn start(window: &Proxy, erase: &str) -> zbus::Result<()> {
        start_at(window, erase, "disk")
    }

    fn start_at(window: &Proxy, erase: &str, place: &str) -> zbus::Result<()> {
        let disks: String = window.call("Disks", &())?;
        let disks: serde_json::Value = serde_json::from_str(&disks).unwrap();
        let answers = serde_json::json!({
            "disk": disks[0]["name"], "disk_id": disks[0]["id"], "erase": erase,
            "place": place, "layout": disks[0]["layout"],
            "encrypt": false, "user": "ada", "host": "skyarch", "locale": "en_US.UTF-8",
            "keyboard": {"layout": "de", "variant": ""}, "timezone": "UTC",
        });
        let (reader, mut writer) = std::io::pipe().unwrap();
        writer.write_all(br#"{"password": "hunter2"}"#).unwrap();
        drop(writer);
        let secrets = zvariant::Fd::from(OwnedFd::from(reader));
        window.call("Start", &(answers.to_string(), secrets))
    }

    /// Presses the keys, or lets go of them.
    fn hold(window: &Connection, down: bool) {
        let keys = Proxy::new(window, NAME, PATH, "ai.skyarch.Install1.Pretend").unwrap();
        keys.call::<_, _, ()>("Hold", &down).unwrap();
    }

    /// Holds the keys until they counted: not before the wait has begun.
    fn confirm(connection: &Connection, window: &Proxy) {
        for _ in 0..100 {
            hold(connection, false);
            hold(connection, true);
            for _ in 0..50 {
                if window.get_property::<String>("State").unwrap() != "confirm" {
                    return;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        panic!("the keys never counted");
    }

    fn wait_for(window: &Proxy, state: &str) {
        for _ in 0..500 {
            if window.get_property::<String>("State").unwrap() == state {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("still {}", window.get_property::<String>("State").unwrap());
    }

    fn error_name(result: zbus::Result<()>) -> String {
        match result {
            Err(zbus::Error::MethodError(name, _, _)) => name.to_string(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn another_processor_is_refused_with_the_disks() {
        assert!(installs_on("x86_64").is_ok());
        let error = installs_on("aarch64").unwrap_err();
        assert!(matches!(&error, Error::Disk(why) if why.contains("aarch64")));
    }

    #[test]
    fn a_window_can_go_through_an_install() {
        let (_service, connection) = pretending(false);
        let window = proxy(&connection);
        assert_eq!(
            error_name(start(&window, "nvme0n")),
            "ai.skyarch.Install1.Error.review"
        );
        assert_eq!(window.get_property::<String>("State").unwrap(), "ready");

        let mut finished = window.receive_signal("Finished").unwrap();
        let mut lines = window.receive_signal("Progress").unwrap();
        start(&window, "nvme0n1").unwrap();
        wait_for(&window, "confirm");
        assert_eq!(
            error_name(start(&window, "nvme0n1")),
            "ai.skyarch.Install1.Error.progress"
        );
        let asked = (0..100).find_map(|_| {
            std::thread::sleep(Duration::from_millis(5));
            serde_json::from_str(&window.get_property::<String>("Confirm").unwrap()).ok()
        });
        let asked: serde_json::Value = asked.unwrap();
        let expected = serde_json::json!({
            "disk": "nvme0n1", "model": "Made-up SSD 990", "size": 2_000_398_934_016_u64,
            "place": "disk", "room": 2_000_398_934_016_u64,
            "user": "ada", "host": "skyarch", "encrypted": false,
            // No bus between the two here to say who called.
            "by": "",
            "keys": "Super+Y", "hold": 2, "seconds": 30, "warning": "",
        });
        assert_eq!(asked, expected);

        confirm(&connection, &window);
        let (stage, _): (String, String) = lines.next().unwrap().body().deserialize().unwrap();
        assert_eq!(stage, "checking");
        assert_eq!(
            window.get_property::<String>("State").unwrap(),
            "installing"
        );
        assert_eq!(window.get_property::<String>("Confirm").unwrap(), "");
        assert!(!window.get_property::<bool>("Holding").unwrap());
        let (ok, message): (bool, String) = finished.next().unwrap().body().deserialize().unwrap();
        assert!(ok, "{message}");
        assert_eq!(window.get_property::<String>("State").unwrap(), "done");
        assert_eq!(window.get_property::<String>("Stage").unwrap(), "finishing");
        let menu: Vec<String> = window.get_property("Menu").unwrap();
        assert!(menu.is_empty(), "nothing else is left on the disk");
    }

    #[test]
    fn the_start_menus_other_systems_are_told() {
        let (_service, connection) = pretending(false);
        let window = proxy(&connection);
        start_at(&window, "", "free").unwrap();
        confirm(&connection, &window);
        wait_for(&window, "done");
        let menu: Vec<String> = window.get_property("Menu").unwrap();
        assert_eq!(menu, ["Windows"]);
    }

    #[test]
    fn a_failed_install_says_why_and_can_be_tried_again() {
        let (_service, connection) = pretending(true);
        let window = proxy(&connection);
        let mut finished = window.receive_signal("Finished").unwrap();
        let mut lines = window.receive_signal("Progress").unwrap();
        for _ in 0..2 {
            start(&window, "nvme0n1").unwrap();
            confirm(&connection, &window);
            let (ok, message): (bool, String) =
                finished.next().unwrap().body().deserialize().unwrap();
            assert!(!ok);
            assert_eq!(window.get_property::<String>("State").unwrap(), "failed");
            assert_eq!(window.get_property::<String>("Message").unwrap(), message);
            // Under Details too.
            let last = message.lines().last().unwrap();
            assert!(lines.any(|line| {
                let (_, line): (String, String) = line.body().deserialize().unwrap();
                line == last
            }));
        }
    }

    #[test]
    fn a_doubtful_network_is_a_warning_and_none_a_refusal() {
        for state in [10, 20, 30, 40] {
            assert!(matches!(network(state), Err(Error::Network(_))), "{state}");
        }
        for state in [0, 50, 60] {
            assert!(network(state).unwrap().contains("reachable"), "{state}");
        }
        assert_eq!(network(70).unwrap(), "");
    }

    #[test]
    fn nothing_begins_without_the_keys() {
        let (_service, connection) = pretending(false);
        let window = proxy(&connection);
        start(&window, "nvme0n1").unwrap();
        wait_for(&window, "confirm");
        wait_for(&window, "ready");
        let message = window.get_property::<String>("Message").unwrap();
        assert!(message.contains("nothing was touched"), "{message}");
        assert_eq!(window.get_property::<String>("Stage").unwrap(), "checking");

        start(&window, "nvme0n1").unwrap();
        assert_eq!(window.get_property::<String>("Message").unwrap(), "");
        window.call::<_, _, ()>("Cancel", &()).unwrap();
        wait_for(&window, "ready");
        assert_eq!(window.get_property::<String>("Message").unwrap(), "");
    }

    #[test]
    fn the_real_service_has_no_keys_over_the_bus() {
        let (_service, connection) = serving(Backend::Real);
        let keys = Proxy::new(&connection, NAME, PATH, "ai.skyarch.Install1.Pretend").unwrap();
        assert!(keys.call::<_, _, ()>("Hold", &true).is_err());
        assert!(
            !keys
                .introspect()
                .unwrap()
                .contains("ai.skyarch.Install1.Pretend")
        );
    }

    #[test]
    fn an_install_is_cancelled_before_the_disk() {
        let (_service, connection) = pretending(false);
        let window = proxy(&connection);
        start(&window, "nvme0n1").unwrap();
        confirm(&connection, &window);
        wait_for(&window, "installing");
        window.call::<_, _, ()>("Cancel", &()).unwrap();
        wait_for(&window, "ready");
    }

    /// As the window offers Cancel: by the stage.
    #[test]
    fn the_stage_tells_when_it_is_too_late_to_cancel() {
        let (_service, connection) = pretending(false);
        let window = proxy(&connection);
        start(&window, "nvme0n1").unwrap();
        confirm(&connection, &window);
        let stage = || window.get_property::<String>("Stage").unwrap();
        let late = (0..5000).any(|_| {
            std::thread::sleep(Duration::from_millis(1));
            stage() != "checking"
        });
        assert!(late);
        assert_eq!(
            error_name(window.call("Cancel", &())),
            "ai.skyarch.Install1.Error.progress"
        );
    }
}
