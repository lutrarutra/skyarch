//! `ai.skyarch.Install1`, the service that installs, as the window speaks to it.
//!
//! The passwords go through a pipe of which the call has the reading end: they are in no D-Bus
//! message, no log and no file.

use std::io::{self, Write};
use std::os::fd::OwnedFd;
use std::sync::{Arc, Mutex, PoisonError};

use async_channel::Receiver;
use serde::Deserialize;
use zbus::blocking::Connection;
use zbus::blocking::fdo::DBusProxy;
use zbus::fdo;
use zbus::names::BusName;
use zbus::zvariant::Fd;
use zeroize::Zeroizing;

use crate::bus::{self, Bus, follow, object};
use crate::flow::Page;
use crate::install::{Disk, InstallPage, Place, size, stage};

const NAME: &str = "ai.skyarch.Install1";
const PATH: &str = "/ai/skyarch/Install1";
const ERROR: &str = "ai.skyarch.Install1.Error.";
/// Set to `session` to speak to `skyarch-installd --pretend`. Read from the shell's own
/// environment only: nobody else says where the passwords go.
const BUS: &str = "SKYARCH_INSTALL_BUS";

/// The service, on the system bus or, pretended, on the session bus.
#[derive(Debug, Clone)]
pub struct Install1 {
    bus: Bus,
    /// The connections [`Install1::start`] was called from, as the bus names them. It never gives a
    /// name twice.
    ours: Arc<Mutex<Vec<String>>>,
}

/// How an install stands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Status {
    pub state: State,
    /// As in [`crate::install::STAGES`].
    pub stage: String,
    /// Why it failed, or wasn't begun.
    pub message: String,
    /// What the keys have to be held for. In [`State::Confirm`] only, and it may come a moment
    /// after that.
    pub confirm: Option<Confirm>,
    /// Whether they are held right now.
    pub holding: bool,
    /// The other systems in skyarch's start menu, in [`State::Done`].
    pub menu: Vec<String>,
    /// The service that says so, as the bus names it; empty when none runs. One that was started
    /// again has another name.
    pub service: String,
}

impl Status {
    /// Whether it can still be stopped: until the disk may be written to.
    pub fn can_cancel(&self) -> bool {
        match self.state {
            State::Confirm => true,
            State::Installing => self.stage == "checking",
            _ => false,
        }
    }

    /// What to say when the service ended in the middle of an install, where `before` was the last
    /// it told. None when it is still the same, or had nothing to do.
    ///
    /// `beside`: it was to go next to what is on the disk, and nothing else there was written to.
    pub fn ended(&self, before: &Status, beside: bool) -> Option<String> {
        if self.service == before.service {
            return None;
        }
        let words = match before.state {
            State::Confirm => {
                "The installer stopped unexpectedly. Nothing on the disk was changed, so you can try \
                 again."
            }
            State::Installing if beside => {
                "The installer stopped unexpectedly, and skyarch isn't complete. The other partitions of the \
                 disk are as they were. Restart the computer from the USB stick or disc to try again."
            }
            // It may have come further than it last told: a word of it can be missed.
            State::Installing if stage(&before.stage) <= stage("disk") => {
                "The installer stopped unexpectedly. It may have begun to write to the disk already: \
                 what was on it may be gone. Restart the computer from the USB stick or disc to try \
                 again."
            }
            State::Installing => {
                "The installer stopped unexpectedly, after it had begun to write to the disk: what \
                 was on it is gone, and skyarch isn't complete. Restart the computer from the USB \
                 stick or disc to try again."
            }
            _ => return None,
        };
        Some(format!(
            "{words} Its log has the details (journalctl -u skyarch-installd)."
        ))
    }
}

/// What the service asks the person for before it erases a disk: keys held on a keyboard that is
/// really there, which it reads itself. The window shows it and has no button for it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct Confirm {
    /// The disk's name, as in [`Disk`].
    pub disk: String,
    pub model: String,
    pub size: u64,
    /// Where on it: all of it when the service doesn't say.
    pub place: Option<Place>,
    /// How large that is.
    pub room: u64,
    /// The account that is made, on the computer with this name.
    pub user: String,
    pub host: String,
    pub encrypted: bool,
    /// The connection that asked for it, as the bus names it: see [`Install1::is_ours`].
    pub by: String,
    /// `Super+Y`.
    pub keys: String,
    /// For how many seconds.
    pub hold: u64,
    /// Within how many.
    pub seconds: u64,
    /// Something to know before holding them, in a sentence; empty mostly.
    pub warning: String,
}

impl Confirm {
    /// The disk that is erased: `Samsung SSD 990 PRO, 2.0 TB (nvme0n1)`.
    pub fn disk(&self) -> String {
        let model = match self.model.trim() {
            "" => "Disk",
            model => model,
        };
        format!("{model}, {} ({})", size(self.size), self.disk)
    }

    /// Where skyarch goes, and what becomes of what is there.
    pub fn target(&self) -> (String, &'static str) {
        match &self.place {
            None | Some(Place::Disk) => (
                self.disk(),
                "Everything on it will be erased, and skyarch installed. This can't be undone.",
            ),
            Some(Place::Free) => (
                format!("{} of free space on {}", size(self.room), self.disk()),
                "skyarch is installed there. Nothing else on the disk is changed.",
            ),
            Some(Place::Partition(name)) => (
                format!("Partition {name}, {}, on {}", size(self.room), self.disk()),
                "Everything on this partition will be erased, and skyarch installed. Nothing else on the disk is \
                 changed. This can't be undone.",
            ),
        }
    }

    /// Whether something is erased.
    pub fn erases(&self) -> bool {
        self.place != Some(Place::Free)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum State {
    #[default]
    Ready,
    /// Waits for the keys; nothing is touched yet.
    Confirm,
    Installing,
    Done,
    Failed,
}

impl State {
    fn parse(state: &str) -> State {
        match state {
            "confirm" => State::Confirm,
            "installing" => State::Installing,
            "done" => State::Done,
            "failed" => State::Failed,
            _ => State::Ready,
        }
    }
}

/// What the service tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    /// None when it can't be asked.
    Status(Option<Box<Status>>),
    /// What is going on, for the details.
    Line(String),
}

/// Why a call to the installer failed.
fn words(error: zbus::Error) -> String {
    bus::words("The installer", error)
}

/// Why it didn't start, for the page it belongs to; None when it is for none of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub page: Option<InstallPage>,
    pub words: String,
}

impl Refused {
    fn from(error: zbus::Error) -> Refused {
        let page = match &error {
            zbus::Error::MethodError(name, _, _) => {
                name.strip_prefix(ERROR).and_then(InstallPage::parse)
            }
            _ => None,
        };
        Refused {
            page,
            words: words(error),
        }
    }
}

impl Install1 {
    /// The one to speak to, as the shell's environment says.
    pub fn new() -> Install1 {
        let pretended = std::env::var(BUS).is_ok_and(|bus| bus == "session");
        Install1::on(if pretended { Bus::Session } else { Bus::System })
    }

    fn on(bus: Bus) -> Install1 {
        Install1 {
            bus,
            ours: Arc::default(),
        }
    }

    /// Whether what the service asks the keys for was asked by this shell, through this object or a
    /// clone of it. Any program of the person's can ask for the same disk and user name, with a
    /// password of its own.
    pub fn is_ours(&self, confirm: &Confirm) -> bool {
        let ours = self.ours.lock().unwrap_or_else(PoisonError::into_inner);
        ours.contains(&confirm.by)
    }

    /// Counts what is asked from the connection `name` as ours.
    pub fn count_ours(&self, name: &str) {
        let mut ours = self.ours.lock().unwrap_or_else(PoisonError::into_inner);
        ours.push(name.to_owned());
    }

    /// Nothing is installed: neither may anything of this computer be changed then.
    pub fn is_pretended(&self) -> bool {
        self.bus == Bus::Session
    }

    /// Whether it is there to install with, which it is on the live medium only.
    pub fn is_here(&self) -> bool {
        let here = || -> zbus::Result<bool> {
            let bus = DBusProxy::new(&self.bus.connect()?)?;
            let named =
                |names: Vec<zbus::names::OwnedBusName>| names.iter().any(|n| n.as_str() == NAME);
            Ok(named(bus.list_names()?) || named(bus.list_activatable_names()?))
        };
        here().unwrap_or(false)
    }

    /// The disks, largest first.
    pub fn disks(&self) -> Result<Vec<Disk>, String> {
        disks(&self.bus.connect().map_err(words)?)
    }

    /// Asks for the keys ([`Confirm`]), then erases the disk and installs. `answers` is [`crate::install::Answers::json`].
    pub fn start(&self, answers: &str, secrets: OwnedFd) -> Result<(), Refused> {
        let bus = self.bus.connect().map_err(Refused::from)?;
        // Before the call: the service may ask for the keys before it has answered.
        if let Some(name) = bus.unique_name() {
            self.count_ours(name.as_str());
        }
        start(&bus, answers, secrets)
    }

    /// Stops it, as long as nothing has been written to the disk.
    pub fn cancel(&self) -> Result<(), String> {
        self.bus
            .connect()
            .and_then(|bus| object(&bus, NAME, PATH, NAME)?.call_method("Cancel", &()))
            .map(|_| ())
            .map_err(words)
    }

    /// Its status now and after each change, and its lines. Following it doesn't start it.
    pub fn follow(&self) -> Receiver<Told> {
        follow(self.bus, NAME, PATH.into(), |bus, message| {
            let status = || vec![Told::Status(status_if_running(bus).map(Box::new))];
            let Some(message) = message else {
                return status();
            };
            match message.header().member().map(|m| m.as_str()) {
                Some("PropertiesChanged" | "Finished") => status(),
                Some("Progress") => {
                    let line = message.body().deserialize::<(String, String)>();
                    line.map(|(_, line)| Told::Line(line)).into_iter().collect()
                }
                _ => Vec::new(),
            }
        })
    }
}

impl Default for Install1 {
    fn default() -> Install1 {
        Install1::new()
    }
}

fn disks(bus: &Connection) -> Result<Vec<Disk>, String> {
    let json: String = object(bus, NAME, PATH, NAME)
        .and_then(|install| install.call("Disks", &()))
        .map_err(words)?;
    serde_json::from_str(&json).map_err(|e| {
        eprintln!("skyarch-shell: the installer's disks: {e}");
        "The installer's list of the disks can't be read.".into()
    })
}

fn start(bus: &Connection, answers: &str, secrets: OwnedFd) -> Result<(), Refused> {
    object(bus, NAME, PATH, NAME)
        .and_then(|install| install.call_method("Start", &(answers, Fd::from(secrets))))
        .map(|_| ())
        .map_err(Refused::from)
}

/// The service's word, or that nothing is being installed while it doesn't run: asking it would
/// start it.
fn status_if_running(bus: &Connection) -> Option<Status> {
    let owner = || {
        let name = BusName::try_from(NAME).map_err(zbus::Error::from)?;
        DBusProxy::new(bus)?.get_name_owner(name)
    };
    match owner() {
        Ok(owner) => status(bus, owner.as_str()),
        Err(fdo::Error::NameHasNoOwner(_)) => Some(Status::default()),
        Err(_) => None,
    }
}

/// The word of the `service` with this name on the bus. By the well-known name, one that has died
/// since would be started anew, and say that it is ready.
fn status(bus: &Connection, service: &str) -> Option<Status> {
    let install = object(bus, service, PATH, NAME).ok()?;
    let text = |property: &str| install.get_property::<String>(property).ok();
    Some(Status {
        state: State::parse(&text("State")?),
        stage: text("Stage")?,
        message: text("Message")?,
        confirm: text("Confirm").and_then(|json| serde_json::from_str(&json).ok()),
        holding: install.get_property("Holding").unwrap_or(false),
        menu: install.get_property("Menu").unwrap_or_default(),
        service: service.to_owned(),
    })
}

/// The reading end of a pipe that holds the passwords, already written and closed: what
/// [`Install1::start`] sends. The copy made here is wiped.
pub fn secrets(password: &str, passphrase: Option<&str>) -> io::Result<OwnedFd> {
    // A pipe holds 64 KiB, so writing doesn't wait for the reader.
    let (reader, mut writer) = io::pipe()?;
    writer.write_all(&secrets_json(password, passphrase)?)?;
    Ok(reader.into())
}

/// What goes through the pipe.
pub(crate) fn secrets_json(
    password: &str,
    passphrase: Option<&str>,
) -> io::Result<Zeroizing<Vec<u8>>> {
    // The longest two escaped passwords and the words around them: it never grows, which would
    // leave a copy behind.
    const ROOM: usize = 32 * 1024;
    let mut json = Zeroizing::new(Vec::with_capacity(ROOM));
    json.extend_from_slice(br#"{"password":"#);
    serde_json::to_writer(&mut *json, password)?;
    if let Some(passphrase) = passphrase {
        json.extend_from_slice(br#","passphrase":"#);
        serde_json::to_writer(&mut *json, passphrase)?;
    }
    json.push(b'}');
    if json.len() > ROOM {
        return Err(io::Error::other("the passwords are too long"));
    }
    Ok(json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::sync::mpsc;

    use zbus::blocking::connection::Builder;
    use zbus::interface;

    #[test]
    fn the_passwords_are_read_once_from_the_pipe() {
        let read = |password: &str, passphrase: Option<&str>| {
            let mut json = String::new();
            std::fs::File::from(secrets(password, passphrase).unwrap())
                .read_to_string(&mut json)
                .unwrap();
            serde_json::from_str::<serde_json::Value>(&json).unwrap()
        };
        let both = read("hun\"ter\\2ä", Some("correct horse"));
        assert_eq!(both["password"], "hun\"ter\\2ä");
        assert_eq!(both["passphrase"], "correct horse");
        assert_eq!(read("a", None).as_object().unwrap().len(), 1);
        assert!(secrets(&"a".repeat(40_000), None).is_err());
    }

    #[test]
    fn a_service_that_dies_says_so_and_one_that_was_cancelled_doesnt() {
        let status = |state, stage: &str, service: &str| Status {
            state,
            stage: stage.into(),
            service: service.into(),
            ..Status::default()
        };
        let gone = Status::default();
        let asking = status(State::Confirm, "checking", ":1.5");
        assert!(
            gone.ended(&asking, false)
                .unwrap()
                .contains("Nothing on the disk")
        );
        // It may have been further than it last said.
        for stage in ["checking", "disk", "", "unheard of"] {
            let words = gone
                .ended(&status(State::Installing, stage, ":1.5"), false)
                .unwrap();
            assert!(
                words.contains("may be gone") && !words.contains("Nothing"),
                "{stage}"
            );
        }
        let writing = status(State::Installing, "base", ":1.5");
        let beside = gone.ended(&writing, true).unwrap();
        assert!(beside.contains("are as they were") && !beside.contains("gone"));
        let words = gone.ended(&writing, false).unwrap();
        assert!(words.contains("isn't complete") && !words.contains("Nothing"));
        // Started again before anybody looked.
        let again = status(State::Ready, "checking", ":1.9");
        assert_eq!(again.ended(&writing, false), Some(words));
        // Cancelled, or it ended with nothing to do.
        let ready = status(State::Ready, "checking", ":1.5");
        assert_eq!(
            ready.ended(&status(State::Confirm, "checking", ":1.5"), false),
            None
        );
        for before in [State::Ready, State::Done, State::Failed] {
            assert_eq!(gone.ended(&status(before, "base", ":1.5"), false), None);
        }
    }

    #[test]
    fn cancel_is_offered_until_the_disk_may_be_written_to() {
        let can = |state, stage: &str| {
            let status = Status {
                state,
                stage: stage.into(),
                ..Status::default()
            };
            status.can_cancel()
        };
        assert!(can(State::Confirm, "checking") && can(State::Installing, "checking"));
        for stage in ["disk", "base", "finishing", "", "unheard of"] {
            assert!(!can(State::Installing, stage), "{stage}");
        }
        for state in [State::Ready, State::Done, State::Failed] {
            assert!(!can(state, "checking"));
        }
    }

    /// The service as far as the window's side is concerned.
    struct Service {
        heard: mpsc::Sender<(String, String)>,
        confirming: bool,
    }

    #[interface(name = "ai.skyarch.Install1")]
    impl Service {
        fn disks(&self) -> String {
            r#"[{"name":"sda","id":"1","model":"","size":5,"removable":false,"usable":true,
                 "why":"","partitions":[]}]"#
                .into()
        }

        fn start(
            &self,
            answers: String,
            secrets: zbus::zvariant::OwnedFd,
        ) -> Result<(), zbus::fdo::Error> {
            let mut json = String::new();
            std::fs::File::from(OwnedFd::from(secrets))
                .read_to_string(&mut json)
                .map_err(|e| zbus::fdo::Error::Failed(e.to_string()))?;
            let _ = self.heard.send((answers, json));
            Ok(())
        }

        #[zbus(property)]
        fn state(&self) -> &str {
            if self.confirming { "confirm" } else { "failed" }
        }

        #[zbus(property)]
        fn confirm(&self) -> &str {
            if self.confirming {
                r#"{"disk":"sda","model":"","size":500107862016,"keys":"Super+Y","hold":2,
                    "seconds":30}"#
            } else {
                ""
            }
        }

        #[zbus(property)]
        fn holding(&self) -> bool {
            self.confirming
        }

        #[zbus(property)]
        fn stage(&self) -> &str {
            "desktop"
        }

        #[zbus(property)]
        fn message(&self) -> &str {
            "No network"
        }

        #[zbus(property)]
        fn menu(&self) -> Vec<String> {
            vec!["Windows".into()]
        }
    }

    /// The service's connection and the window's.
    fn serving(service: Service) -> (Connection, Connection) {
        let (theirs, ours) = std::os::unix::net::UnixStream::pair().unwrap();
        let serving = std::thread::spawn(move || {
            Builder::async_io_unix_stream(theirs)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .serve_at(PATH, service)
                .unwrap()
                .build()
                .unwrap()
        });
        let window = Builder::async_io_unix_stream(ours).p2p().build().unwrap();
        (serving.join().unwrap(), window)
    }

    #[test]
    fn the_keys_asked_for_are_told() {
        let (heard, _) = mpsc::channel();
        let (_service, window) = serving(Service {
            heard,
            confirming: true,
        });
        let status = status(&window, ":1.5").unwrap();
        assert_eq!(
            (status.state, status.service.as_str()),
            (State::Confirm, ":1.5")
        );
        assert!(status.holding);
        let confirm = status.confirm.unwrap();
        assert_eq!(confirm.disk(), "Disk, 500 GB (sda)");
        assert!(confirm.erases() && confirm.target().1.contains("Everything on it"));
        let at = |place: &str| {
            let json = format!(
                r#"{{"disk":"sda","size":500107862016,"place":{place},"room":90000000000}}"#
            );
            serde_json::from_str::<Confirm>(&json).unwrap()
        };
        let free = at(r#""free""#);
        assert!(
            !free.erases()
                && free
                    .target()
                    .0
                    .starts_with("90 GB of free space on Disk, 500 GB")
        );
        let one = at(r#"{"partition":"sda4"}"#);
        assert!(one.erases() && one.target().0.starts_with("Partition sda4, 90 GB, on Disk"));
        assert_eq!((confirm.hold, confirm.seconds), (2, 30));
    }

    #[test]
    fn the_window_and_the_service_understand_each_other() {
        let (heard, hears) = mpsc::channel();
        let (_service, window) = serving(Service {
            heard,
            confirming: false,
        });
        assert_eq!(disks(&window).unwrap()[0].name, "sda");
        let status = status(&window, ":1.5").unwrap();
        assert_eq!(
            (status.state, status.stage.as_str()),
            (State::Failed, "desktop")
        );
        assert_eq!((status.confirm, status.holding), (None, false));
        assert_eq!(status.menu, ["Windows"]);
        start(&window, "{}", secrets("hunter2", None).unwrap()).unwrap();
        let (answers, json) = hears.recv().unwrap();
        assert_eq!(json, r#"{"password":"hunter2"}"#);
        assert!(!answers.contains("hunter2"));
    }

    /// The whole way with the service's stand-in, as the window goes it. To run it:
    ///
    /// `dbus-run-session -- sh -c 'skyarch-installd --pretend & sleep 1; cargo test -p skyarch-setup
    /// -- --ignored a_pretended_install_goes'`
    #[test]
    #[ignore = "needs skyarch-installd --pretend on the session bus"]
    fn a_pretended_install_goes_all_the_way() {
        use crate::install::{Answers, Way};
        use skyarch_system::regions::Xkb;

        let install = Install1::on(Bus::Session);
        assert!(install.is_here());
        let hold = |down: bool| {
            let bus = Connection::session().unwrap();
            object(&bus, NAME, PATH, "ai.skyarch.Install1.Pretend")
                .and_then(|pretend| pretend.call_method("Hold", &(down,)))
                .unwrap();
        };
        let found = install.disks().unwrap();
        for disk in &found {
            println!("{} · {} · {}", disk.title(), disk.detail(), disk.holds());
        }
        let disk = found[0].clone();
        let mut answers = Answers {
            locale: "en_GB.UTF-8".into(),
            keyboard: Some(Xkb {
                layout: "us,ru".into(),
                variant: ",phonetic".into(),
                options: "grp:alt_shift_toggle",
            }),
            disk: Some(disk.clone()),
            place: Some(Place::Disk),
            encrypt: true,
            user: "ada".into(),
            timezone: "Europe/London".into(),
            ..Answers::default()
        };
        assert_eq!(answers.unanswered(), None);
        let start = |answers: &Answers, typed: &str| {
            let pipe = secrets("hunter2", answers.encrypt.then_some("correct horse")).unwrap();
            install.start(&answers.json(typed).unwrap(), pipe)
        };

        // What is refused names its page.
        assert_eq!(
            start(&answers, "sda").unwrap_err().page,
            Some(InstallPage::Review)
        );
        answers.user = "Ada".into();
        assert_eq!(
            start(&answers, &disk.name).unwrap_err().page,
            Some(InstallPage::User)
        );
        answers.user = "ada".into();

        let told = install.follow();
        let mut way = Way::new();
        let mut lines = 0;
        // Goes on until the service says `state`, and gives that status.
        let mut until = |way: &mut Way, wanted: &dyn Fn(&Status) -> bool| loop {
            match told.recv_blocking().unwrap() {
                Told::Status(Some(status)) => {
                    way.told(status.state, &answers);
                    if wanted(&status) {
                        return *status;
                    }
                }
                Told::Status(None) => {}
                Told::Line(_) => lines += 1,
            }
        };
        until(&mut way, &|s| s.state == State::Ready);
        while way.page() != InstallPage::Review {
            way.next(true);
        }

        // Cancelled while it waits for the keys: back in the review.
        start(&answers, &disk.name).unwrap();
        let asked = until(&mut way, &|s| s.confirm.is_some());
        assert_eq!(asked.state, State::Confirm);
        let confirm = asked.confirm.unwrap();
        assert_eq!(confirm.disk, disk.name);
        assert_eq!(
            (confirm.user.as_str(), confirm.host.as_str()),
            ("ada", "skyarch")
        );
        assert!(confirm.encrypted && install.is_ours(&confirm));
        assert_eq!(way.page(), InstallPage::Progress);
        install.cancel().unwrap();
        until(&mut way, &|s| s.state == State::Ready);
        assert_eq!(way.page(), InstallPage::Review);

        // Another program asks for the very same.
        let other = Install1::on(Bus::Session);
        let pipe = secrets("not the person's", Some("not the person's")).unwrap();
        other
            .start(&answers.json(&disk.name).unwrap(), pipe)
            .unwrap();
        let asked = until(&mut way, &|s| s.confirm.is_some()).confirm.unwrap();
        assert!(!install.is_ours(&asked) && other.is_ours(&asked));
        assert_eq!(
            start(&answers, &disk.name).unwrap_err().page,
            Some(InstallPage::Progress)
        );
        assert!(!install.is_ours(&asked), "a refused try changes nothing");
        install.cancel().unwrap();
        until(&mut way, &|s| s.state == State::Ready);

        // Let go too early, then held. What is pressed in the first second doesn't count.
        start(&answers, &disk.name).unwrap();
        until(&mut way, &|s| s.confirm.is_some());
        std::thread::sleep(std::time::Duration::from_millis(1200));
        hold(true);
        until(&mut way, &|s| s.holding);
        hold(false);
        until(&mut way, &|s| !s.holding && s.state == State::Confirm);
        hold(true);
        until(&mut way, &|s| s.state == State::Installing);
        hold(false);
        let end = until(&mut way, &|s| {
            matches!(s.state, State::Done | State::Failed)
        });
        assert_eq!(end.state, State::Done, "{}", end.message);
        assert_eq!(way.page(), InstallPage::Done);
        assert!(lines > 5);
    }

    /// As the one above, but it ends the service, so not in one run with it:
    /// `… -- --ignored a_pretended_service`
    #[test]
    #[ignore = "needs skyarch-installd --pretend on the session bus, and ends it"]
    fn a_pretended_service_that_dies_is_noticed() {
        use crate::install::Answers;
        use skyarch_system::regions::Xkb;

        let install = Install1::on(Bus::Session);
        let disk = install.disks().unwrap()[0].clone();
        let answers = Answers {
            locale: "en_GB.UTF-8".into(),
            keyboard: Some(Xkb {
                layout: "gb".into(),
                variant: String::new(),
                options: "",
            }),
            disk: Some(disk.clone()),
            user: "ada".into(),
            timezone: "Europe/London".into(),
            ..Answers::default()
        };
        let told = install.follow();
        let mut before = Status::default();
        // The status that is wanted, and the one before it.
        let mut until = |wanted: &dyn Fn(&Status) -> bool| loop {
            if let Told::Status(Some(status)) = told.recv_blocking().unwrap() {
                let last = std::mem::replace(&mut before, *status.clone());
                if wanted(&status) {
                    return (*status, last);
                }
            }
        };
        let json = answers.json(&disk.name).unwrap();
        install.start(&json, secrets("a", None).unwrap()).unwrap();
        until(&|s| s.confirm.is_some());
        // Cancelling is no end of the service.
        install.cancel().unwrap();
        let (cancelled, last) = until(&|s| s.state == State::Ready);
        assert_eq!(cancelled.ended(&last, false), None);

        install.start(&json, secrets("a", None).unwrap()).unwrap();
        until(&|s| s.confirm.is_some());
        std::thread::sleep(std::time::Duration::from_millis(1200));
        let bus = Connection::session().unwrap();
        object(&bus, NAME, PATH, "ai.skyarch.Install1.Pretend")
            .and_then(|pretend| pretend.call_method("Hold", &(true,)))
            .unwrap();
        until(&|s| s.stage == "base");
        let pid = DBusProxy::new(&bus)
            .and_then(|bus| Ok(bus.get_connection_unix_process_id(NAME.try_into()?)?))
            .unwrap();
        let killed = std::process::Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .status();
        assert!(killed.unwrap().success());
        let (gone, last) = until(&|s| s.state != State::Installing);
        assert!(gone.ended(&last, false).unwrap().contains("isn't complete"));

        // Another one has the name by now: it isn't asked in the place of the one that died.
        let (heard, _) = mpsc::channel();
        let next = Service {
            heard,
            confirming: true,
        };
        let _next = Builder::session()
            .and_then(|b| b.serve_at(PATH, next)?.name(NAME)?.build())
            .unwrap();
        assert_eq!(status(&bus, &last.service), None);
        let now = status_if_running(&bus).unwrap();
        assert!(now.state == State::Confirm && now.service != last.service);
    }

    #[test]
    fn an_install_is_ours_by_who_asked_not_by_what() {
        let install = Install1::on(Bus::Session);
        let asked = |by: &str| Confirm {
            user: "ada".into(),
            by: by.into(),
            ..Confirm::default()
        };
        assert!(!install.is_ours(&asked("")), "not told by whom");
        install.clone().count_ours(":1.7");
        assert!(install.is_ours(&asked(":1.7")));
        assert!(!install.is_ours(&asked(":1.8")));
    }

    #[test]
    fn a_refusal_names_its_page() {
        let refused = |name: &str| {
            let message = zbus::Message::method_call("/", "Start")
                .unwrap()
                .build(&())
                .unwrap();
            let name = zbus::names::OwnedErrorName::try_from(name.to_owned()).unwrap();
            Refused::from(zbus::Error::MethodError(name, Some("Why".into()), message))
        };
        let user = refused("ai.skyarch.Install1.Error.user");
        assert_eq!(user.page, Some(InstallPage::User));
        assert_eq!(user.words, "Why");
        assert_eq!(refused("ai.skyarch.Install1.Error.denied").page, None);
        assert_eq!(refused("org.freedesktop.DBus.Error.NoReply").page, None);
    }
}
