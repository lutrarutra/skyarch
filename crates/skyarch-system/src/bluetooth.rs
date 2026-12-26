//! Bluetooth, through BlueZ: the devices that are paired and those nearby, pairing, connecting. It
//! keeps the pairings.

use std::sync::{Mutex, MutexGuard};

use async_channel::{Receiver, Sender};
use zbus::blocking::Connection;
use zbus::interface;
use zbus::zvariant::{ObjectPath, OwnedObjectPath};

use crate::Error;
use crate::bus::{self, Objects, Of, proxy};

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const BATTERY: &str = "org.bluez.Battery1";
const AGENTS: &str = "org.bluez.AgentManager1";
/// Where BlueZ asks us about a pairing.
const AGENT: &str = "/ai/skyarch/Settings/Pairing";
/// BlueZ as an [`Error`] names it.
const NAME: &str = "Bluetooth";

/// Everything about Bluetooth, at one moment.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Bluetooth {
    /// None without an adapter.
    pub adapter: Option<Adapter>,
    /// Paired, by name; the connected first.
    pub paired: Vec<Device>,
    /// Others that have a name, by name.
    pub nearby: Vec<Device>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adapter {
    /// What others see this computer as.
    pub name: String,
    pub on: bool,
    /// Turned off by a key or a switch of the computer: it can't be turned on here.
    pub blocked: bool,
    path: String,
    /// Every one that is on: turned off with it.
    all_on: Vec<String>,
}

impl Adapter {
    /// The same for the same adapter from one reading to the next.
    pub fn id(&self) -> &str {
        &self.path
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub name: String,
    pub kind: Kind,
    pub paired: bool,
    pub connected: bool,
    /// In percent, where the device says.
    pub battery: Option<u8>,
    /// `AA:BB:CC:DD:EE:FF`.
    pub address: String,
    path: String,
    adapter: String,
}

impl Device {
    /// The same for the same device from one reading to the next.
    pub fn id(&self) -> &str {
        &self.path
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Headphones,
    Speaker,
    Keyboard,
    Mouse,
    Gamepad,
    Tablet,
    Phone,
    Computer,
    Printer,
    Other,
}

impl Kind {
    /// From the icon name BlueZ gives a device by its class or appearance.
    fn of(icon: &str) -> Kind {
        match icon {
            "audio-headset" | "audio-headphones" => Kind::Headphones,
            "audio-card" => Kind::Speaker,
            "input-keyboard" => Kind::Keyboard,
            "input-mouse" => Kind::Mouse,
            "input-gaming" => Kind::Gamepad,
            "input-tablet" => Kind::Tablet,
            "phone" => Kind::Phone,
            "computer" => Kind::Computer,
            "printer" => Kind::Printer,
            _ => Kind::Other,
        }
    }
}

/// What BlueZ asks or tells while devices pair. An answer that is dropped is a no.
#[derive(Debug)]
pub enum Question {
    /// Whether the device shows the same code.
    SameCode {
        /// The device's [`id`](Device::id).
        id: String,
        device: String,
        code: String,
        answer: Sender<bool>,
    },
    /// Whether the device, which wants to pair or to connect, may.
    Allow {
        id: String,
        device: String,
        answer: Sender<bool>,
    },
    /// The code that the device shows, or that its papers say: digits where `digits` is set.
    Code {
        id: String,
        device: String,
        digits: bool,
        answer: Sender<String>,
    },
    /// The person types this code on the device; BlueZ says when it was, with `Over`.
    Type {
        id: String,
        device: String,
        code: String,
    },
    /// What was asked or told about this device is over.
    Over { id: String },
}

impl Question {
    /// The device it's about, by its ID.
    pub fn id(&self) -> &str {
        match self {
            Question::SameCode { id, .. }
            | Question::Allow { id, .. }
            | Question::Code { id, .. }
            | Question::Type { id, .. }
            | Question::Over { id } => id,
        }
    }
}

/// BlueZ.
#[derive(Debug, Clone)]
pub struct Manager {
    bus: Connection,
}

impl Manager {
    pub fn new(bus: Connection) -> Manager {
        Manager { bus }
    }

    /// Over the system bus.
    pub fn system() -> Result<Manager, Error> {
        Ok(Manager::new(Connection::system()?))
    }

    pub fn read(&self) -> Result<Bluetooth, Error> {
        match Objects::read(&self.bus, BLUEZ, "/") {
            Ok(objects) => Ok(bluetooth(&objects)),
            Err(error) => Err(Error::of(error, NAME)),
        }
    }

    /// [`read`](Self::read), now and after every change, until what it gave is dropped.
    pub fn watch(&self) -> Receiver<Result<Bluetooth, Error>> {
        let manager = self.clone();
        bus::watch(&self.bus, &[Of::Service(BLUEZ)], move || manager.read())
    }

    /// Turns the adapter on, or all of them off. BlueZ keeps that over a restart (its `AutoEnable` aside).
    pub fn set_on(&self, adapter: &Adapter, on: bool) -> Result<(), Error> {
        if on {
            return self.set(&adapter.path, ADAPTER, "Powered", true);
        }
        let mut all = adapter.all_on.iter();
        all.try_for_each(|path| self.set(path, ADAPTER, "Powered", false))
    }

    /// Looks for devices nearby, or stops: each device found is in the next reading. It also ends
    /// with this manager's connection.
    pub fn look(&self, adapter: &Adapter, on: bool) -> Result<(), Error> {
        let method = if on {
            "StartDiscovery"
        } else {
            "StopDiscovery"
        };
        match self.call(&adapter.path, ADAPTER, method) {
            // It's looking already, or wasn't.
            Err(zbus::Error::MethodError(name, ..))
                if name.ends_with(".InProgress") || name.ends_with(".Failed") =>
            {
                Ok(())
            }
            done => done.map_err(said),
        }
    }

    /// Pairs with a device and connects to it. What BlueZ asks in the meantime comes from
    /// [`questions`](Self::questions), which has to be called before.
    pub fn pair(&self, device: &Device) -> Result<(), Error> {
        match self.call(&device.path, DEVICE, "Pair") {
            Err(zbus::Error::MethodError(name, ..)) if name.ends_with(".AlreadyExists") => {}
            done => done.map_err(said)?,
        }
        // Trusted: it may connect by itself from now on, as a keyboard has to.
        self.set(&device.path, DEVICE, "Trusted", true)?;
        self.connect(device)
    }

    /// Gives up a pairing under way.
    pub fn cancel(&self, device: &Device) -> Result<(), Error> {
        self.call(&device.path, DEVICE, "CancelPairing")
            .map_err(said)
    }

    pub fn connect(&self, device: &Device) -> Result<(), Error> {
        self.call(&device.path, DEVICE, "Connect").map_err(said)
    }

    pub fn disconnect(&self, device: &Device) -> Result<(), Error> {
        self.call(&device.path, DEVICE, "Disconnect").map_err(said)
    }

    /// Ends the pairing: the device has to be paired again to be used.
    pub fn forget(&self, device: &Device) -> Result<(), Error> {
        ObjectPath::try_from(device.path.as_str())
            .map_err(zbus::Error::from)
            .and_then(|path| {
                bus::get(
                    &proxy(&self.bus, BLUEZ, &device.adapter, ADAPTER)?,
                    "RemoveDevice",
                    &(path,),
                )
            })
            .map_err(said)
    }

    /// Answers for BlueZ's questions about pairing, for as long as what this gives is kept: the
    /// devices this computer pairs with, and those that ask to.
    pub fn questions(&self) -> Result<Receiver<Question>, Error> {
        let (sender, questions) = async_channel::unbounded();
        let agent = Agent {
            asking: sender,
            bus: self.bus.clone(),
            open: Mutex::default(),
            turn: async_channel::bounded(1),
        };
        let register = || -> zbus::Result<()> {
            let server = self.bus.object_server();
            // Of a BlueZ that went; an error when there was none.
            let _ = server.remove::<Agent, _>(AGENT);
            server.at(AGENT, agent)?;
            let path = ObjectPath::try_from(AGENT)?;
            let agents = proxy(&self.bus, BLUEZ, "/org/bluez", AGENTS)?;
            match bus::get::<()>(&agents, "RegisterAgent", &(&path, "KeyboardDisplay")) {
                Err(zbus::Error::MethodError(name, ..)) if name.ends_with(".AlreadyExists") => {}
                registered => registered?,
            }
            bus::get(&agents, "RequestDefaultAgent", &(&path,))
        };
        register().map_err(said)?;
        Ok(questions)
    }

    fn call(&self, path: &str, interface: &str, method: &str) -> zbus::Result<()> {
        bus::wait(&proxy(&self.bus, BLUEZ, path, interface)?, method, &())
    }

    fn set(&self, path: &str, interface: &str, name: &str, value: bool) -> Result<(), Error> {
        proxy(&self.bus, BLUEZ, path, interface)
            .and_then(|object| bus::set(&object, name, value))
            .map_err(said)
    }
}

/// BlueZ's errors, whose words are for programmers, as sentences.
fn said(error: impl Into<zbus::Error>) -> Error {
    let error = error.into();
    let name = match &error {
        zbus::Error::MethodError(name, ..) => name.to_string(),
        zbus::Error::FDO(error) => zbus::DBusError::name(&**error).to_string(),
        _ => String::new(),
    };
    let words = match name.rsplit('.').next().unwrap_or_default() {
        "AuthenticationFailed" => "The device didn't accept the code.",
        "AuthenticationRejected" => "The device refused to pair.",
        "AuthenticationCanceled" => "Pairing was stopped.",
        "AuthenticationTimeout" => "The device didn't answer in time.",
        "ConnectionAttemptFailed" => "The device can't be reached. Is it on, and ready to pair?",
        "NotReady" => "Bluetooth is off.",
        "InProgress" => "The device is busy. Try again in a moment.",
        "DoesNotExist" | "UnknownObject" => "The device isn't there anymore.",
        "Blocked" => "Bluetooth is turned off by a key or a switch of this computer.",
        _ if name.starts_with("org.bluez.") => "It couldn't be connected. Is it on, and near?",
        _ => return Error::of(error, NAME),
    };
    Error::Failed(words.into())
}

fn bluetooth(objects: &Objects) -> Bluetooth {
    let adapters = objects.with(ADAPTER);
    let on = |path: &str| objects.get(path, ADAPTER, "Powered").unwrap_or(false);
    let blocked = |path: &str| {
        let state: Option<String> = objects.get(path, ADAPTER, "PowerState");
        state.as_deref() == Some("off-blocked")
    };
    let adapters = adapters.iter().map(|path| path.as_str());
    let all_on: Vec<String> = adapters
        .clone()
        .filter(|path| on(path))
        .map(str::to_owned)
        .collect();
    // One is shown: that is on, or can be turned on, the first of equals.
    let adapter = adapters
        .min_by_key(|path| (!on(path), blocked(path)))
        .map(|path| Adapter {
            name: objects.get(path, ADAPTER, "Alias").unwrap_or_default(),
            on: on(path),
            blocked: blocked(path),
            path: path.into(),
            all_on,
        });
    let mut paired = Vec::new();
    let mut nearby = Vec::new();
    for path in objects.with(DEVICE) {
        let path = path.as_str();
        let text = |name| {
            objects
                .get::<String>(path, DEVICE, name)
                .unwrap_or_default()
        };
        let is = |name| objects.get(path, DEVICE, name).unwrap_or(false);
        let from: Option<OwnedObjectPath> = objects.get(path, DEVICE, "Adapter");
        let from = from.map(|path| path.as_str().to_owned());
        if from != adapter.as_ref().map(|adapter| adapter.path.clone()) {
            continue;
        }
        let device = Device {
            name: text("Alias"),
            kind: Kind::of(&text("Icon")),
            paired: is("Paired"),
            connected: is("Connected"),
            battery: objects.get(path, BATTERY, "Percentage"),
            address: text("Address"),
            path: path.into(),
            adapter: from.unwrap_or_default(),
        };
        if device.paired {
            paired.push(device);
        } else if !text("Name").is_empty() {
            // Without a name it's a number, of a device that isn't meant to be found.
            nearby.push(device);
        }
    }
    paired.sort_by_key(|device| (!device.connected, device.name.to_lowercase()));
    nearby.sort_by_key(|device| device.name.to_lowercase());
    Bluetooth {
        adapter,
        paired,
        nearby,
    }
}

/// The errors BlueZ takes for an answer.
#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
enum No {
    #[zbus(error)]
    ZBus(zbus::Error),
    Rejected(String),
}

fn no() -> No {
    No::Rejected("the person said no".into())
}

/// What BlueZ calls while devices pair.
struct Agent {
    asking: Sender<Question>,
    bus: Connection,
    /// What is asked and told now, by the device's ID, the newest last. A question's sender goes
    /// when BlueZ gives it up, so that whoever waits for its answer stops.
    open: Mutex<Vec<(String, Option<Sender<()>>)>>,
    /// Holds something while a question is open: the next one, about another device, waits.
    turn: (Sender<()>, Receiver<()>),
}

/// Gives the turn to the next question, however this one ends.
struct Turn<'a>(&'a Receiver<()>);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let _ = self.0.try_recv();
    }
}

impl Agent {
    /// The device's name.
    async fn name(&self, path: &OwnedObjectPath) -> String {
        let read = async {
            zbus::proxy::Builder::<zbus::Proxy<'_>>::new(self.bus.inner())
                .destination(BLUEZ)?
                .path(path)?
                .interface(DEVICE)?
                .cache_properties(zbus::proxy::CacheProperties::No)
                .build()
                .await?
                .get_property::<String>("Alias")
                .await
        };
        read.await.unwrap_or_else(|_| "A device".into())
    }

    /// Asks the person, until there's an answer or BlueZ gives up.
    async fn ask<T: Send>(
        &self,
        device: &OwnedObjectPath,
        question: impl FnOnce(Sender<T>) -> Question,
    ) -> Result<T, No> {
        self.turn.0.send(()).await.map_err(|_| no())?;
        let _turn = Turn(&self.turn.1);
        let (answer, answered) = async_channel::bounded(1);
        let (open, closed) = async_channel::bounded::<()>(1);
        self.open().push((device.to_string(), Some(open)));
        self.asking.send(question(answer)).await.map_err(|_| no())?;
        let given_up = async {
            let _ = closed.recv().await;
            None
        };
        let answer = futures_lite::future::or(async { answered.recv().await.ok() }, given_up).await;
        // There is one at a time.
        self.open().retain(|(_, question)| question.is_none());
        answer.ok_or_else(no)
    }

    /// Tells the person to type a code.
    async fn tell(&self, device: &OwnedObjectPath, code: String) {
        let (id, device) = (device.to_string(), self.name(device).await);
        {
            let mut open = self.open();
            open.retain(|(of, question)| *of != id || question.is_some());
            open.push((id.clone(), None));
        }
        let _ = self.asking.send(Question::Type { id, device, code }).await;
    }

    fn open(&self) -> MutexGuard<'_, Vec<(String, Option<Sender<()>>)>> {
        self.open.lock().expect("no panic while locked")
    }

    fn over(&self, (id, _): (String, Option<Sender<()>>)) {
        let _ = self.asking.try_send(Question::Over { id });
    }
}

#[interface(name = "org.bluez.Agent1")]
impl Agent {
    fn release(&self) {
        let all = std::mem::take(&mut *self.open());
        all.into_iter().for_each(|one| self.over(one));
    }

    /// BlueZ doesn't say of what: of the question it waits for, else of the code it last showed.
    fn cancel(&self) {
        let its = {
            let mut open = self.open();
            let asked = open.iter().position(|(_, question)| question.is_some());
            let its = asked.or(open.len().checked_sub(1));
            its.map(|its| open.remove(its))
        };
        if let Some(its) = its {
            self.over(its);
        }
    }

    async fn request_pin_code(&self, device: OwnedObjectPath) -> Result<String, No> {
        let (id, name) = (device.to_string(), self.name(&device).await);
        self.ask(&device, |answer| Question::Code {
            id,
            device: name,
            digits: false,
            answer,
        })
        .await
    }

    async fn request_passkey(&self, device: OwnedObjectPath) -> Result<u32, No> {
        let (id, name) = (device.to_string(), self.name(&device).await);
        let code = self
            .ask(&device, |answer| Question::Code {
                id,
                device: name,
                digits: true,
                answer,
            })
            .await?;
        code.trim().parse().map_err(|_| no())
    }

    async fn display_pin_code(&self, device: OwnedObjectPath, code: String) {
        self.tell(&device, code).await;
    }

    /// Called again for every digit that is typed on the device.
    async fn display_passkey(&self, device: OwnedObjectPath, code: u32, entered: u16) {
        if entered == 0 {
            self.tell(&device, format!("{code:06}")).await;
        }
    }

    async fn request_confirmation(&self, device: OwnedObjectPath, code: u32) -> Result<(), No> {
        let (id, name) = (device.to_string(), self.name(&device).await);
        let same = self
            .ask(&device, |answer| Question::SameCode {
                id,
                device: name,
                code: format!("{code:06}"),
                answer,
            })
            .await?;
        same.then_some(()).ok_or_else(no)
    }

    async fn request_authorization(&self, device: OwnedObjectPath) -> Result<(), No> {
        let (id, name) = (device.to_string(), self.name(&device).await);
        let may = self
            .ask(&device, |answer| Question::Allow {
                id,
                device: name,
                answer,
            })
            .await?;
        may.then_some(()).ok_or_else(no)
    }

    /// A paired device that isn't trusted wants to use a service.
    async fn authorize_service(&self, device: OwnedObjectPath, _uuid: String) -> Result<(), No> {
        self.request_authorization(device).await
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    use zbus::blocking::connection::Builder;
    use zbus::zvariant::{OwnedValue, Value};

    use super::*;
    use crate::bus::Properties;

    const HCI: &str = "/org/bluez/hci0";
    const KEYS: &str = "/org/bluez/hci0/dev_1";

    type Managed = HashMap<OwnedObjectPath, HashMap<String, Properties>>;

    fn path(path: &str) -> OwnedObjectPath {
        ObjectPath::try_from(path).unwrap().into()
    }

    fn own(value: impl Into<Value<'static>>) -> OwnedValue {
        value.into().try_into().unwrap()
    }

    fn device(name: &str, icon: &str, paired: bool, connected: bool) -> Properties {
        let mut device = Properties::from([
            ("Adapter".into(), own(path(HCI).into_inner())),
            ("Alias".into(), own(name.to_owned())),
            ("Icon".into(), own(icon.to_owned())),
            ("Paired".into(), own(paired)),
            ("Connected".into(), own(connected)),
        ]);
        if !name.contains('-') {
            device.insert("Name".into(), own(name.to_owned()));
        }
        device
    }

    fn objects() -> Managed {
        let mut objects = Managed::new();
        let adapter = Properties::from([
            ("Alias".into(), own("laptop")),
            ("Powered".into(), own(true)),
            ("PowerState".into(), own("on")),
        ]);
        objects.insert(path(HCI), HashMap::from([(ADAPTER.into(), adapter)]));
        let mut add = |at: &str, device: Properties| {
            objects.insert(path(at), HashMap::from([(DEVICE.into(), device)]));
        };
        add(KEYS, device("Keyboard", "input-keyboard", false, false));
        add(
            "/org/bluez/hci0/dev_2",
            device("Buds", "audio-headset", true, true),
        );
        add(
            "/org/bluez/hci0/dev_3",
            device("Anna's phone", "phone", true, false),
        );
        add(
            "/org/bluez/hci0/dev_4",
            device("AA-BB-CC", "", false, false),
        );
        let battery = Properties::from([("Percentage".into(), own(80u8))]);
        objects
            .get_mut(&path("/org/bluez/hci0/dev_2"))
            .unwrap()
            .insert(BATTERY.into(), battery);
        objects
    }

    #[test]
    fn paired_and_nearby() {
        let now = bluetooth(&Objects(objects()));
        assert!(now.adapter.unwrap().on);
        let names = |devices: &[Device]| -> Vec<String> {
            devices.iter().map(|device| device.name.clone()).collect()
        };
        assert_eq!(names(&now.paired), ["Buds", "Anna's phone"]);
        assert_eq!(now.paired[0].battery, Some(80));
        assert_eq!(now.paired[0].kind, Kind::Headphones);
        // What has no name but a number isn't meant to be found.
        assert_eq!(names(&now.nearby), ["Keyboard"]);
        assert_eq!(bluetooth(&Objects::default()), Bluetooth::default());
    }

    #[test]
    fn the_adapter_that_works_is_shown() {
        let mut objects = objects();
        let adapter = |on: bool, state: &str| {
            let adapter = Properties::from([
                ("Powered".into(), own(on)),
                ("PowerState".into(), own(state.to_owned())),
            ]);
            HashMap::from([(ADAPTER.into(), adapter)])
        };
        let shown = |objects: &Managed| {
            let copied = objects.iter().map(|(path, interfaces)| {
                let interfaces = interfaces.iter().map(|(name, all)| {
                    let copied = all
                        .iter()
                        .map(|(name, value)| (name.clone(), value.try_clone().unwrap()));
                    (name.clone(), copied.collect())
                });
                (path.clone(), interfaces.collect())
            });
            bluetooth(&Objects(copied.collect())).adapter.unwrap()
        };
        objects.insert(path(HCI), adapter(false, "off-blocked"));
        objects.insert(path("/org/bluez/hci1"), adapter(false, "off"));
        assert_eq!(shown(&objects).id(), "/org/bluez/hci1");
        objects.insert(path("/org/bluez/hci2"), adapter(true, "on"));
        assert_eq!(shown(&objects).id(), "/org/bluez/hci2");
        // The first of equals; off is off with all of them.
        objects.insert(path("/org/bluez/hci1"), adapter(true, "on"));
        let shown = shown(&objects);
        assert_eq!(shown.id(), "/org/bluez/hci1");
        assert_eq!(shown.all_on, ["/org/bluez/hci1", "/org/bluez/hci2"]);
    }

    #[test]
    fn a_question_waits_for_the_one_before() {
        let (theirs, ours) = UnixStream::pair().unwrap();
        // Nobody is there to say the devices' names.
        let bus = std::thread::spawn(move || {
            Builder::async_io_unix_stream(theirs)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .build()
                .unwrap()
        });
        let ours = Builder::async_io_unix_stream(ours).p2p().build().unwrap();
        drop(bus.join().unwrap());
        let (asking, questions) = async_channel::unbounded();
        let agent = Arc::new(Agent {
            asking,
            bus: ours,
            open: Mutex::default(),
            turn: async_channel::bounded(1),
        });
        let ask = |at: &'static str| {
            let agent = agent.clone();
            std::thread::spawn(move || {
                async_io::block_on(agent.request_confirmation(path(at), 7)).is_ok()
            })
        };
        let first = ask(KEYS);
        let Ok(Question::SameCode { id, answer, .. }) = questions.recv_blocking() else {
            panic!("nothing was asked");
        };
        assert_eq!(id, KEYS);
        let second = ask("/org/bluez/hci0/dev_9");
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(questions.is_empty() && !answer.is_closed());
        answer.send_blocking(true).unwrap();
        assert!(first.join().unwrap());
        let Ok(Question::SameCode { id, answer, .. }) = questions.recv_blocking() else {
            panic!("the second was lost");
        };
        assert!(id.ends_with("dev_9"));
        // Closed without an answer: no.
        drop(answer);
        assert!(!second.join().unwrap());

        // BlueZ gives up: what it waits for is over, not the code that another device shows.
        async_io::block_on(agent.display_passkey(path(KEYS), 7, 0));
        assert!(matches!(questions.recv_blocking(), Ok(Question::Type { id, .. }) if id == KEYS));
        let third = ask("/org/bluez/hci0/dev_9");
        let Ok(Question::SameCode { answer, .. }) = questions.recv_blocking() else {
            panic!("nothing was asked");
        };
        agent.cancel();
        assert!(!third.join().unwrap() && answer.is_closed());
        let over = || match questions.try_recv() {
            Ok(Question::Over { id }) => Some(id),
            _ => None,
        };
        assert!(over().is_some_and(|id| id.ends_with("dev_9")));
        agent.cancel();
        assert_eq!(over().as_deref(), Some(KEYS));
        agent.cancel();
        assert_eq!(over(), None);
    }

    struct Tree;
    #[interface(name = "org.freedesktop.DBus.ObjectManager")]
    impl Tree {
        fn get_managed_objects(&self) -> Managed {
            objects()
        }
    }

    struct Agents;
    #[interface(name = "org.bluez.AgentManager1")]
    impl Agents {
        fn register_agent(&self, _agent: OwnedObjectPath, capability: String) {
            assert_eq!(capability, "KeyboardDisplay");
        }
        fn request_default_agent(&self, _agent: OwnedObjectPath) {}
    }

    /// A keyboard: pairing asks for a code to be compared, as the real one's would.
    #[derive(Clone, Default)]
    struct Keyboard {
        done: Arc<Mutex<Vec<&'static str>>>,
    }
    #[interface(name = "org.bluez.Device1")]
    impl Keyboard {
        async fn pair(&self, #[zbus(connection)] bus: &zbus::Connection) -> Result<(), No> {
            let same = bus
                .call_method(
                    None::<()>,
                    AGENT,
                    Some("org.bluez.Agent1"),
                    "RequestConfirmation",
                    &(path(KEYS), 1234u32),
                )
                .await;
            match same {
                Ok(_) => self.done.lock().unwrap().push("pair"),
                Err(_) => return Err(no()),
            }
            Ok(())
        }
        fn connect(&self) {
            self.done.lock().unwrap().push("connect");
        }
        #[zbus(property)]
        fn alias(&self) -> String {
            "Keyboard".into()
        }
        #[zbus(property)]
        fn trusted(&self) -> bool {
            false
        }
        #[zbus(property)]
        fn set_trusted(&self, trusted: bool) {
            assert!(trusted);
            self.done.lock().unwrap().push("trust");
        }
    }

    #[test]
    fn pairing_asks_the_person() {
        let (theirs, ours) = UnixStream::pair().unwrap();
        let keyboard = Keyboard::default();
        let served = keyboard.clone();
        let serving = std::thread::spawn(move || {
            Builder::async_io_unix_stream(theirs)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .serve_at("/", Tree)
                .unwrap()
                .serve_at("/org/bluez", Agents)
                .unwrap()
                .serve_at(KEYS, served)
                .unwrap()
                .build()
                .unwrap()
        });
        let bus = Builder::async_io_unix_stream(ours).p2p().build().unwrap();
        let _service = serving.join().unwrap();
        let manager = Manager::new(bus);
        let questions = manager.questions().unwrap();
        for yes in [false, true] {
            let questions = questions.clone();
            let person = std::thread::spawn(move || match questions.recv_blocking().unwrap() {
                Question::SameCode {
                    id,
                    device,
                    code,
                    answer,
                } => {
                    assert_eq!(id, KEYS);
                    assert_eq!((&*device, &*code), ("Keyboard", "001234"));
                    answer.send_blocking(yes).unwrap();
                }
                other => panic!("{other:?}"),
            });
            let device = manager.read().unwrap().nearby.remove(0);
            let paired = manager.pair(&device);
            person.join().unwrap();
            assert_eq!(paired.is_ok(), yes, "{paired:?}");
        }
        assert_eq!(*keyboard.done.lock().unwrap(), ["pair", "trust", "connect"]);
    }
}
