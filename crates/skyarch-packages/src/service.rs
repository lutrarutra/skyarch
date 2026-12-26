//! The service on the system bus: `ai.skyarch.Packages1` at `/ai/skyarch/Packages1`.
//!
//! - `PlanInstall(names)`, `PlanUpgrade()` and `PlanRemove(names)` find out what that comes to. Nothing of the system is
//!   changed. They give an [`Answer`] as JSON, with the plan and its ID.
//! - `Apply(id)` carries that plan out, once the person has agreed to it with an administrator's
//!   password, which polkit asks for. It gives an [`Answer`] too, when all is done.
//! - `Cancel()` gives up the caller's own job, unless the system is being changed already. It
//!   returns whether there was one.
//! - `Progress(event)`, a signal to the caller alone, tells how far its job is: an
//!   [`Event`](crate::job::Event) as JSON.
//!
//! That is all it takes: names of packages, and the ID of a plan of its own.
//!
//! It is started when somebody calls it, and ends when it isn't needed any more.

use std::fmt::Debug;
use std::sync::Arc;
use std::time::Duration;

use async_io::Timer;
use async_signal::{Signal, Signals};
use futures_lite::{StreamExt, future};
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::{Connection, fdo, interface};

use crate::desk::{Answer, Desk, Refusal, Wants};
use crate::job::Event;
use crate::system::Bus;
use crate::worker::Worker;

pub const NAME: &str = "ai.skyarch.Packages1";
pub const PATH: &str = "/ai/skyarch/Packages1";
pub const INTERFACE: &str = "ai.skyarch.Packages1";

/// How long it stays when nobody wants anything.
const IDLE: Duration = Duration::from_secs(60);
/// How often it is looked whether it is still needed, while a job is done.
const LOOK: Duration = Duration::from_secs(1);
/// How long a call that came just as the name was given up is waited for.
const LAST_CALLS: Duration = Duration::from_millis(500);

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "ai.skyarch.Packages1.Error")]
enum Error {
    #[zbus(error)]
    ZBus(zbus::Error),
    NotAllowed(String),
    Busy(String),
    Invalid(String),
    Failed(String),
}

impl From<Refusal> for Error {
    fn from(refusal: Refusal) -> Error {
        match refusal {
            Refusal::NotAllowed(why) => Error::NotAllowed(why),
            Refusal::Busy => Error::Busy("another job with packages is being done".into()),
            Refusal::Invalid(why) => Error::Invalid(why),
            Refusal::Trouble(why) => Error::Failed(why),
        }
    }
}

struct Packages1 {
    desk: Arc<Desk>,
}

impl Packages1 {
    /// Does something for the caller on a thread of its own, and tells it how far that is.
    async fn work(
        &self,
        header: &Header<'_>,
        bus: &Connection,
        job: impl FnOnce(&Desk, &str, &mut dyn FnMut(&Event)) -> Result<Answer, Refusal>
        + Send
        + 'static,
    ) -> Result<String, Error> {
        let desk = self.desk.clone();
        let caller = sender(header)?;
        let bus = bus.clone();
        blocking::unblock(move || {
            let mut news = |event: &Event| {
                if let Err(e) = tell(&bus, &caller, event) {
                    eprintln!("skyarch-pkgd: {caller} can't be told: {e}");
                }
            };
            let answer = job(&desk, &caller, &mut news)?;
            serde_json::to_string(&answer).map_err(|e| Error::Failed(e.to_string()))
        })
        .await
    }
}

/// The unique name of the program that calls: the bus says it, not the program.
fn sender(header: &Header<'_>) -> Result<String, Error> {
    let sender = header.sender().map(ToString::to_string);
    sender.ok_or_else(|| Error::NotAllowed("who calls isn't known".into()))
}

fn tell(bus: &Connection, caller: &str, event: &Event) -> zbus::Result<()> {
    let event = serde_json::to_string(event).map_err(|e| zbus::Error::Failure(e.to_string()))?;
    let to = SignalEmitter::new(bus, PATH)?.set_destination(caller.try_into()?);
    future::block_on(to.progress(&event))
}

#[interface(name = "ai.skyarch.Packages1")]
impl Packages1 {
    async fn plan_install(
        &self,
        names: Vec<String>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &Connection,
    ) -> Result<String, Error> {
        self.work(&header, bus, move |desk, caller, news| {
            desk.plan(caller, Wants::Install(&names), news)
        })
        .await
    }

    async fn plan_upgrade(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &Connection,
    ) -> Result<String, Error> {
        self.work(&header, bus, |desk, caller, news| {
            desk.plan(caller, Wants::Upgrade, news)
        })
        .await
    }

    async fn plan_remove(
        &self,
        names: Vec<String>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &Connection,
    ) -> Result<String, Error> {
        self.work(&header, bus, move |desk, caller, news| {
            desk.plan(caller, Wants::Remove(&names), news)
        })
        .await
    }

    async fn apply(
        &self,
        id: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &Connection,
    ) -> Result<String, Error> {
        self.work(&header, bus, move |desk, caller, news| {
            desk.apply(caller, &id, news)
        })
        .await
    }

    async fn cancel(&self, #[zbus(header)] header: Header<'_>) -> Result<bool, Error> {
        let desk = self.desk.clone();
        let caller = sender(&header)?;
        Ok(blocking::unblock(move || desk.cancel(&caller)).await)
    }

    #[zbus(signal)]
    async fn progress(emitter: &SignalEmitter<'_>, event: &str) -> zbus::Result<()>;
}

/// Is the service until it isn't needed any more.
pub fn serve() -> Result<(), String> {
    // Its calls out are made from threads that wait for them, and so on a connection of theirs.
    let served = zbus::blocking::Connection::system().and_then(|out| {
        let desk = Desk::new(Box::new(Worker::this()), Box::new(Bus(out)));
        let bus = zbus::blocking::Connection::system()?;
        future::block_on(serve_on(bus.inner(), Arc::new(desk), IDLE))
    });
    served.map_err(|e| e.to_string())
}

async fn serve_on(bus: &Connection, desk: Arc<Desk>, idle: Duration) -> zbus::Result<()> {
    let object = Packages1 { desk: desk.clone() };
    bus.object_server().at(PATH, object).await?;
    let dbus = fdo::DBusProxy::new(bus).await?;
    let mut changes = dbus.receive_name_owner_changed().await?;
    let mut signals = Signals::new([Signal::Term, Signal::Int])?;
    bus.request_name(NAME).await?;

    let programs_end = async {
        while let Some(change) = changes.next().await {
            let args = change.args()?;
            if args.new_owner().is_none() && args.name().starts_with(':') {
                let (desk, name) = (desk.clone(), args.name().to_string());
                blocking::unblock(move || desk.gone(&name)).await;
            }
        }
        Err(zbus::Error::Failure("the system bus went away".into()))
    };
    let told_to_end = async {
        while signals.next().await.is_some() {
            // A system that is being changed is left when that is done, not before.
            let desk = desk.clone();
            blocking::unblock(move || desk.close()).await;
        }
        future::pending().await
    };
    let not_needed = async {
        loop {
            match desk.needed(idle) {
                Some(Duration::ZERO) => break,
                // Something may come meanwhile, or it may be told to end.
                Some(rest) => Timer::after(rest.min(LOOK)).await,
                None => Timer::after(LOOK).await,
            };
        }
        // Who calls from now on starts another; who has called already is still served.
        bus.release_name(NAME).await?;
        Timer::after(LAST_CALLS).await;
        while desk.needed(idle).is_none() {
            Timer::after(LOOK).await;
        }
        Timer::after(LAST_CALLS).await;
        Ok(())
    };
    future::or(not_needed, future::or(programs_end, told_to_end)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_without_a_known_caller_is_refused() {
        // As over a connection that isn't a bus: the interface itself is what is tried here.
        let (desk, fake, _) = crate::desk::tests::desk(Default::default(), Default::default());
        let guid = zbus::Guid::generate();
        let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            zbus::blocking::connection::Builder::async_io_unix_stream(a)
                .server(guid)
                .unwrap()
                .p2p()
                .serve_at(
                    PATH,
                    Packages1 {
                        desk: Arc::new(desk),
                    },
                )
                .unwrap()
                .build()
                .unwrap()
        });
        let client = zbus::blocking::connection::Builder::async_io_unix_stream(b)
            .p2p()
            .build()
            .unwrap();
        let _server = server.join().unwrap();
        for (method, body) in [("PlanInstall", Some(vec!["vlc"])), ("PlanUpgrade", None)] {
            let refused = match &body {
                Some(names) => {
                    client.call_method(None::<&str>, PATH, Some(INTERFACE), method, &(names,))
                }
                None => client.call_method(None::<&str>, PATH, Some(INTERFACE), method, &()),
            };
            let Err(zbus::Error::MethodError(name, ..)) = refused else {
                panic!("{refused:?}");
            };
            assert_eq!(name.as_str(), "ai.skyarch.Packages1.Error.NotAllowed");
        }
        assert!(fake.jobs.lock().unwrap().is_empty());
    }

    /// What the package installs names the same bus, and lets nobody in without being asked.
    #[test]
    fn the_package_s_files_fit() {
        use crate::system::action;
        let policy = include_str!("../../../config/pkgd/ai.skyarch.packages.policy");
        let defaults = |id: &str| {
            let (_, rest) = policy.split_once(&format!("<action id=\"{id}\">")).unwrap();
            let (_, rest) = rest.split_once("<defaults>").unwrap();
            let (defaults, _) = rest.split_once("</defaults>").unwrap();
            defaults.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        let only = |active: &str| {
            format!(
                "<allow_any>no</allow_any> <allow_inactive>no</allow_inactive> \
                 <allow_active>{active}</allow_active>"
            )
        };
        assert_eq!(defaults(action::PLAN), only("yes"));
        assert_eq!(defaults(action::INSTALL), only("auth_admin"));
        assert_eq!(defaults(action::UPGRADE), only("auth_admin"));
        assert_eq!(defaults(action::REMOVE), only("auth_admin"));
        assert_eq!(policy.matches("<action id").count(), 4);

        let unit = include_str!("../../../config/pkgd/skyarch-pkgd.service");
        assert!(unit.lines().any(|l| l == format!("BusName={NAME}")));
        let start = include_str!("../../../config/pkgd/ai.skyarch.Packages1.service");
        assert!(start.lines().any(|l| l == format!("Name={NAME}")));
        let bus = include_str!("../../../config/pkgd/ai.skyarch.Packages1.conf");
        assert_eq!(bus.matches("<allow own=").count(), 1);
        assert!(bus.contains(&format!("<allow own=\"{NAME}\"/>")));
        assert!(bus.contains(&format!("send_interface=\"{INTERFACE}\"/>")));
    }

    /// Ends the bus with the test.
    struct Daemon(std::process::Child);

    impl Drop for Daemon {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    #[ignore = "needs dbus-daemon: a bus of the test's own"]
    fn over_a_bus_the_caller_alone_hears_of_its_job_and_the_service_ends() {
        use crate::client::{Packages, Service, Wish};
        use crate::desk::tests::{Around, Fake, desk};
        use crate::job::Applied;
        use std::io::{BufRead, BufReader};

        let mut daemon = std::process::Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut address = String::new();
        BufReader::new(daemon.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        let _daemon = Daemon(daemon);
        let connect = || {
            zbus::blocking::connection::Builder::address(address.trim())
                .unwrap()
                .build()
                .unwrap()
        };
        let (desk, _, around) = desk(Fake::default(), Around::default());
        let desk = Arc::new(desk);
        let server = std::thread::spawn({
            let (bus, desk) = (connect(), desk.clone());
            move || future::block_on(serve_on(bus.inner(), desk, Duration::from_secs(30)))
        });
        let me = Service { bus: connect() };
        let dbus = zbus::blocking::fdo::DBusProxy::new(&me.bus).unwrap();
        while !dbus.name_has_owner(NAME.try_into().unwrap()).unwrap() {
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut heard = Vec::new();
        let mut ask = |service: &Service, wish: Wish| {
            service.ask(&wish, &mut |event| heard.push(event.clone()), &|| false)
        };
        let other = Service { bus: connect() };
        let plan = |answer| match answer {
            Ok(Answer::Plan { id, .. }) => id,
            other => panic!("{other:?}"),
        };
        let install = Wish::Install(vec!["vlc".into()]);
        let mine = plan(ask(&me, install.clone()));
        let theirs = plan(ask(&other, install));
        let not_theirs = ask(&other, Wish::Apply(mine.clone()));
        assert!(matches!(not_theirs, Ok(Answer::Failed(failed)) if failed.changed));
        let refused = ask(&me, Wish::Install(vec!["--root=/tmp".into()]));
        assert_eq!(
            refused.unwrap_err().to_string(),
            "\"--root=/tmp\" isn't a package's name"
        );
        // One that ended has nothing here any more.
        let closed = other.bus.clone();
        drop(other);
        let their_name = closed.unique_name().unwrap().to_string();
        closed.close().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let gone = desk.apply(&their_name, &theirs, &mut |_| {});
        assert!(
            matches!(&gone, Ok(Answer::Failed(failed)) if failed.changed),
            "{gone:?}"
        );
        let answer = ask(&me, Wish::Apply(mine));
        assert_eq!(answer, Ok(Answer::Applied(Applied::default())));
        assert_eq!(heard, [Event::Changing]);
        let asked = around.asked.lock().unwrap();
        assert_eq!(asked[0].0, me.bus.unique_name().unwrap().as_str());
        server.join().unwrap().unwrap();
    }
}
