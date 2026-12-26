//! The watcher that programs tell of their icons (`org.kde.StatusNotifierWatcher`), and each icon's
//! follower.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use async_executor::LocalExecutor;
use async_io::Timer;
use futures_lite::{FutureExt, StreamExt};
use zbus::connection::Builder;
use zbus::fdo::{DBusProxy, RequestNameReply};
use zbus::message::{Header, Type};
use zbus::names::BusName;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath};
use zbus::{Connection, MatchRule, MessageStream, interface};

use crate::item::{At, ITEM, Item, Key, SOON, Silent, read, within};
use crate::menu::{self, Level, MENU, NoMenu};
use crate::pace::{Pace, Read};
use crate::program;

const NAME: &str = "org.kde.StatusNotifierWatcher";
const PATH: &str = "/StatusNotifierWatcher";
/// Where an icon is if its program gives only a name.
const ITEM_PATH: &str = "/StatusNotifierItem";
/// How many icons there may be, and how many of one process.
const MOST: usize = 32;
const EACH: usize = 4;
/// How many calls to one program may be waiting for it: what a person does beyond that is dropped.
const WAITING: u32 = 8;
/// When to look again at an icon that couldn't be read, and how often without a word from it.
const RETRY: Duration = Duration::from_secs(10);
const RETRIES: u32 = 6;
/// The least time between two readings of an open menu.
const MENU_PACE: Duration = Duration::from_millis(500);

/// The background apps' icons, and what a person does to them. The icons go when this is dropped.
#[derive(Debug, Clone)]
pub struct Tray {
    jobs: Sender<Job>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    Vertical,
    Horizontal,
}

/// What came of a click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clicked {
    Done,
    /// The app does nothing on a click, or has no menu of its own to open: its menu is what there is.
    Nothing,
    /// The app doesn't answer.
    Silent,
}

#[derive(Debug)]
enum Job {
    Click(Key, Option<String>, Sender<Clicked>),
    Second(Key),
    OwnMenu(Key, Sender<Clicked>),
    Scroll(Key, i32, Axis),
    Menu(Key, i32, Sender<Level>),
    Choose(Key, i32, Option<String>),
    Tell(Key, i32, &'static str),
    Watch(Key, Sender<()>),
}

impl Tray {
    /// Starts on the session bus. `to` gets all icons after each change; give it room for one, the last
    /// ones replace those not yet taken.
    pub fn start(to: Sender<Vec<Item>>) -> Tray {
        Tray::on(None, to)
    }

    /// The same on the bus at `address`.
    pub fn on(address: Option<String>, to: Sender<Vec<Item>>) -> Tray {
        let (jobs, asked) = async_channel::bounded(64);
        let thread = std::thread::Builder::new().name("tray".into());
        let started = thread.spawn(move || {
            let executor = Rc::new(LocalExecutor::new());
            let work = serve(&executor, address, to, asked);
            if let Err(e) = async_io::block_on(executor.run(work)) {
                eprintln!("skyarch-tray: no icons of background apps: {e}");
            }
        });
        if let Err(e) = started {
            eprintln!("skyarch-tray: no icons of background apps: {e}");
        }
        Tray { jobs }
    }

    /// A click on the icon. `token` lets the app put its window in front.
    pub async fn click(&self, key: Key, token: Option<String>) -> Clicked {
        self.ask(|to| Job::Click(key, token, to), Clicked::Silent)
            .await
    }

    /// A click with the middle button.
    pub fn second(&self, key: Key) {
        self.send(Job::Second(key));
    }

    /// Has the app open a menu of its own, for one that gives none to draw.
    pub async fn own_menu(&self, key: Key) -> Clicked {
        self.ask(|to| Job::OwnMenu(key, to), Clicked::Silent).await
    }

    /// The wheel over the icon: 120 for each step.
    pub fn scroll(&self, key: Key, by: i32, axis: Axis) {
        self.send(Job::Scroll(key, by, axis));
    }

    /// What the app's menu has under the item `parent`; the menu itself is 0.
    pub async fn menu(&self, key: Key, parent: i32) -> Level {
        self.ask(|to| Job::Menu(key, parent, to), Err(NoMenu::Silent))
            .await
    }

    /// Tells of changes of the app's menu, until the other end is dropped.
    pub fn watch_menu(&self, key: Key) -> Receiver<()> {
        let (to, changes) = async_channel::bounded(1);
        self.send(Job::Watch(key, to));
        changes
    }

    /// The person chose the item `id` of the menu. `token` lets the app put a window in front.
    pub fn chosen(&self, key: Key, id: i32, token: Option<String>) {
        self.send(Job::Choose(key, id, token));
    }

    /// The level under `id` is shown.
    pub fn opened(&self, key: Key, id: i32) {
        self.send(Job::Tell(key, id, "opened"));
    }

    /// The level under `id` isn't shown any more.
    pub fn closed(&self, key: Key, id: i32) {
        self.send(Job::Tell(key, id, "closed"));
    }

    /// Never waits: what there is no room for is dropped.
    fn send(&self, job: Job) {
        let _ = self.jobs.try_send(job);
    }

    async fn ask<T>(&self, job: impl FnOnce(Sender<T>) -> Job, silent: T) -> T {
        let (to, answer) = async_channel::bounded(1);
        self.send(job(to));
        answer.recv().await.unwrap_or(silent)
    }
}

/// What programs see.
struct Watcher {
    /// A name or path, and who said it.
    told: Sender<(String, String)>,
    listed: Arc<Mutex<Vec<String>>>,
}

#[interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    fn register_status_notifier_item(&self, service: String, #[zbus(header)] header: Header<'_>) {
        if let Some(sender) = header.sender()
            && service.len() <= 512
        {
            let _ = self.told.try_send((service, sender.to_string()));
        }
    }

    /// The bar is the only one that shows them.
    fn register_status_notifier_host(&self, _service: &str) {}

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        lock(&self.listed).clone()
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }

    #[zbus(signal)]
    async fn status_notifier_item_registered(
        to: &SignalEmitter<'_>,
        service: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_item_unregistered(
        to: &SignalEmitter<'_>,
        service: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_host_registered(to: &SignalEmitter<'_>) -> zbus::Result<()>;
}

fn lock<T>(shared: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the tray's thread has.
struct Here {
    /// It has the tasks, and they have this: it may end.
    executor: Weak<LocalExecutor<'static>>,
    bus: Connection,
    dbus: DBusProxy<'static>,
    signals: SignalEmitter<'static>,
    to: Sender<Vec<Item>>,
    entries: RefCell<BTreeMap<Key, Entry>>,
    listed: Arc<Mutex<Vec<String>>>,
    last: Cell<u64>,
}

struct Entry {
    at: At,
    pid: u32,
    program: String,
    shown: Option<Item>,
    menu: Option<At>,
    /// To have it read again.
    again: Sender<Instant>,
    waiting: Rc<Cell<u32>>,
    files: Arc<AtomicBool>,
}

async fn serve(
    executor: &Rc<LocalExecutor<'static>>,
    address: Option<String>,
    to: Sender<Vec<Item>>,
    jobs: Receiver<Job>,
) -> zbus::Result<()> {
    let (told, tellings) = async_channel::bounded(64);
    let listed = Arc::<Mutex<Vec<String>>>::default();
    let watcher = Watcher {
        told,
        listed: listed.clone(),
    };
    let builder = match &address {
        Some(address) => Builder::address(address.as_str())?,
        None => Builder::session()?,
    };
    let bus = builder.serve_at(PATH, watcher)?.build().await?;
    let here = Rc::new(Here {
        executor: Rc::downgrade(executor),
        dbus: DBusProxy::new(&bus).await?,
        signals: SignalEmitter::new(&bus, PATH)?.into_owned(),
        bus,
        to,
        entries: RefCell::default(),
        listed,
        last: Cell::new(0),
    });
    // Nobody is replaced, and nobody may replace this one. Programs tell a new owner of the name by
    // themselves, so whoever has it now is waited for, and until then there is nothing here.
    // zbus's own way has flags that do replace, unless it's told others.
    let (dbus, path) = ("org.freedesktop.DBus", "/org/freedesktop/DBus");
    let (flags, first) = (0u32, RequestNameReply::PrimaryOwner);
    let asked = (NAME, flags);
    let name = here
        .bus
        .call_method(Some(dbus), path, Some(dbus), "RequestName", &asked);
    if name.await?.body().deserialize::<RequestNameReply>()? == first {
        let _ = Watcher::status_notifier_host_registered(&here.signals).await;
    } else {
        eprintln!("skyarch-tray: another program shows the icons of background apps");
    }
    let registering = async {
        while let Ok((service, sender)) = tellings.recv().await {
            here.register(&service, &sender).await;
        }
    };
    let working = async {
        while let Ok(job) = jobs.recv().await {
            here.start(job);
        }
    };
    registering.or(working).await;
    Ok(())
}

impl Here {
    fn spawn(&self, task: impl Future<Output = ()> + 'static) {
        if let Some(executor) = self.executor.upgrade() {
            executor.spawn(task).detach();
        }
    }

    /// Follows the icon that `sender` tells of, unless it isn't the sender's, or there are too many.
    async fn register(self: &Rc<Self>, service: &str, sender: &str) {
        let Some((at, pid)) = self.find(service, sender).await else {
            return;
        };
        let known = |entry: &&Entry| entry.at == at;
        if let Some(entry) = self.entries.borrow().values().find(known) {
            let _ = entry.again.force_send(Instant::now());
            return;
        }
        let of_it = |entry: &&Entry| entry.pid == pid;
        let count = self.entries.borrow().values().filter(of_it).count();
        if count >= EACH || self.entries.borrow().len() >= MOST {
            eprintln!("skyarch-tray: too many icons, one of process {pid} isn't shown");
            return;
        }
        let key = Key(self.last.get());
        self.last.set(key.0 + 1);
        let (again, asked) = async_channel::bounded(1);
        let entry = Entry {
            at: at.clone(),
            pid,
            program: program::of(pid),
            shown: None,
            menu: None,
            again,
            waiting: Rc::default(),
            files: Arc::default(),
        };
        self.entries.borrow_mut().insert(key, entry);
        self.list();
        let _ = Watcher::status_notifier_item_registered(&self.signals, &listed(&at)).await;
        let here = self.clone();
        let follow = async move {
            let gone = here.gone(&at);
            here.follow(key, &at, &asked).or(gone).await;
            here.entries.borrow_mut().remove(&key);
            here.list();
            here.publish();
            let _ = Watcher::status_notifier_item_unregistered(&here.signals, &listed(&at)).await;
        };
        self.spawn(follow);
    }

    /// Where the icon is, and of which process. A program tells either the name it has on the bus or the
    /// path of the icon.
    async fn find(&self, service: &str, sender: &str) -> Option<(At, u32)> {
        let (name, path) = match service.find('/') {
            Some(0) => (sender, service),
            Some(at) => service.split_at(at),
            None => (service, ITEM_PATH),
        };
        let path: OwnedObjectPath = ObjectPath::try_from(path).ok()?.into();
        let name = BusName::try_from(name).ok()?;
        let owner = within(SOON, self.dbus.get_name_owner(name))
            .await
            .ok()?
            .ok()?;
        let process = async |name: &str| {
            let name = BusName::try_from(name).ok()?;
            let asked = self.dbus.get_connection_unix_process_id(name);
            within(SOON, asked).await.ok()?.ok()
        };
        let pid = process(&owner).await?;
        // Nobody puts up an icon in another's name.
        if owner.as_str() != sender && process(sender).await != Some(pid) {
            return None;
        }
        Some((At { bus: owner, path }, pid))
    }

    /// Ends when the program leaves the bus.
    async fn gone(&self, at: &At) {
        let name = at.bus.as_str();
        let args = [(0, name)];
        let changes = self.dbus.receive_name_owner_changed_with_args(&args);
        let Ok(mut changes) = changes.await else {
            return;
        };
        let name = BusName::from(&at.bus);
        if !matches!(self.dbus.name_has_owner(name).await, Ok(true)) {
            return;
        }
        // Its own name is never anyone else's.
        changes.next().await;
    }

    /// Reads the icon now and after each change.
    async fn follow(&self, key: Key, at: &At, asked: &Receiver<Instant>) {
        let pace = RefCell::new(Pace::new(Instant::now()));
        let failures = Cell::new(0);
        loop {
            let Some(mut signals) = self.signals_of(at, ITEM).await else {
                return;
            };
            let (say, said) = async_channel::bounded(1);
            // What it says is taken from the bus at once, also while it's being read: the bus would wait
            // else, and the answers with it.
            let hearing = async {
                while signals.next().await.is_some() {
                    match pace.borrow_mut().heard(Instant::now()) {
                        Read::At(when) => {
                            let _ = say.force_send(when);
                        }
                        Read::Later(when) => return Some(when),
                    }
                }
                None
            };
            let reading = async {
                loop {
                    pace.borrow_mut().read(Instant::now());
                    failures.set(match self.read(key, at).await {
                        true => 0,
                        false => failures.get() + 1,
                    });
                    let retry = async {
                        match failures.get() {
                            1..=RETRIES => Timer::after(RETRY).await,
                            _ => std::future::pending().await,
                        }
                    };
                    let when = async { said.recv().await.ok() }
                        .or(async { asked.recv().await.ok() })
                        .or(async { Some(retry.await) });
                    let when = when.await?;
                    Timer::at(when).await;
                    // What it said in between is read now as well.
                    let _ = said.try_recv();
                }
            };
            let Some(when) = hearing.or(reading).await else {
                return;
            };
            // It says so all the time. The bus doesn't even bring it for a while.
            drop(signals);
            Timer::at(when).await;
            self.read(key, at).await;
        }
    }

    async fn signals_of(&self, at: &At, interface: &str) -> Option<MessageStream> {
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(&at.bus)
            .and_then(|rule| rule.path(&at.path))
            .and_then(|rule| rule.interface(interface))
            .ok()?
            .build();
        MessageStream::for_match_rule(rule, &self.bus, Some(16))
            .await
            .ok()
    }

    /// Whether there was something to read.
    async fn read(&self, key: Key, at: &At) -> bool {
        let Some((program, files)) = self
            .entries
            .borrow()
            .get(&key)
            .map(|entry| (entry.program.clone(), entry.files.clone()))
        else {
            return false;
        };
        let (item, menu) = match read(&self.bus, at, key, &program, &files).await {
            Ok(Some((item, menu))) => (Some(item), menu),
            Ok(None) => (None, None),
            // It stays as it was: a program may be busy.
            Err(Silent) => return false,
        };
        let there = item.is_some();
        let changed = {
            let mut entries = self.entries.borrow_mut();
            let Some(entry) = entries.get_mut(&key) else {
                return false;
            };
            entry.menu = menu.map(|path| At {
                bus: at.bus.clone(),
                path,
            });
            let changed = entry.shown != item;
            entry.shown = item;
            changed
        };
        if changed {
            self.publish();
        }
        there
    }

    fn publish(&self) {
        let entries = self.entries.borrow();
        let items = entries.values().filter_map(|entry| entry.shown.clone());
        let _ = self.to.force_send(items.collect());
    }

    fn list(&self) {
        let entries = self.entries.borrow();
        *lock(&self.listed) = entries.values().map(|entry| listed(&entry.at)).collect();
    }

    /// Does `job` beside all others.
    fn start(self: &Rc<Self>, job: Job) {
        let key = match &job {
            Job::Click(key, ..)
            | Job::Second(key)
            | Job::OwnMenu(key, _)
            | Job::Scroll(key, ..)
            | Job::Menu(key, ..)
            | Job::Choose(key, ..)
            | Job::Tell(key, ..)
            | Job::Watch(key, _) => *key,
        };
        let entries = self.entries.borrow();
        let Some(entry) = entries.get(&key) else {
            return;
        };
        let (at, menu) = (entry.at.clone(), entry.menu.clone());
        // One that is watched is no call that waits.
        let turn = match job {
            Job::Watch(..) => None,
            _ if entry.waiting.get() >= WAITING => return,
            _ => Some(Turn::new(&entry.waiting)),
        };
        let here = self.clone();
        let work = async move {
            here.work(job, at, menu).await;
            drop(turn);
        };
        self.spawn(work);
    }

    async fn work(&self, job: Job, at: At, menu: Option<At>) {
        match job {
            Job::Click(_, token, to) => {
                self.hand_on(&at, token).await;
                let _ = to
                    .send(self.call(&at, "Activate", &(0i32, 0i32)).await)
                    .await;
            }
            Job::Second(_) => {
                self.call(&at, "SecondaryActivate", &(0i32, 0i32)).await;
            }
            Job::OwnMenu(_, to) => {
                let _ = to
                    .send(self.call(&at, "ContextMenu", &(0i32, 0i32)).await)
                    .await;
            }
            Job::Scroll(_, by, axis) => {
                let axis = match axis {
                    Axis::Vertical => "vertical",
                    Axis::Horizontal => "horizontal",
                };
                self.call(&at, "Scroll", &(by, axis)).await;
            }
            Job::Menu(_, parent, to) => {
                let level = match menu {
                    Some(menu) => menu::read(&self.bus, &menu, parent).await,
                    None => Err(NoMenu::Broken),
                };
                let _ = to.send(level).await;
            }
            Job::Choose(_, id, token) => {
                self.hand_on(&at, token).await;
                if let Some(menu) = menu {
                    menu::tell(&self.bus, &menu, id, "clicked").await;
                }
            }
            Job::Tell(_, id, what) => {
                if let Some(menu) = menu {
                    menu::tell(&self.bus, &menu, id, what).await;
                }
            }
            Job::Watch(_, to) => {
                if let Some(menu) = menu {
                    self.watch(&menu, &to).or(to.closed()).await;
                }
            }
        }
    }

    async fn watch(&self, menu: &At, to: &Sender<()>) {
        let Some(mut signals) = self.signals_of(menu, MENU).await else {
            return;
        };
        let changed = Cell::new(false);
        let (say, said) = async_channel::bounded(1);
        let hearing = async {
            let mut pace = Pace::new(Instant::now());
            while let Some(Ok(signal)) = signals.next().await {
                let header = signal.header();
                let member = header.member().map(|member| member.as_str());
                if matches!(member, Some("LayoutUpdated" | "ItemsPropertiesUpdated")) {
                    changed.set(true);
                    let _ = say.try_send(());
                }
                // An open menu that never holds still stays as it is.
                if let Read::Later(_) = pace.heard(Instant::now()) {
                    return;
                }
            }
        };
        let telling = async {
            while said.recv().await.is_ok() {
                Timer::after(MENU_PACE).await;
                if changed.take() {
                    let _ = to.force_send(());
                }
            }
        };
        hearing.or(telling).await;
    }

    async fn hand_on(&self, at: &At, token: Option<String>) {
        if let Some(token) = token {
            self.call(at, "ProvideXdgActivationToken", &(token,)).await;
        }
    }

    async fn call<B>(&self, at: &At, method: &str, body: &B) -> Clicked
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        let call = self
            .bus
            .call_method(Some(&at.bus), &at.path, Some(ITEM), method, body);
        match within(SOON, call).await {
            Ok(Ok(_)) => Clicked::Done,
            Ok(Err(_)) => Clicked::Nothing,
            Err(Silent) => Clicked::Silent,
        }
    }
}

/// As other programs know an icon: the name and the path in one.
fn listed(at: &At) -> String {
    format!("{}{}", at.bus, at.path)
}

/// One of the calls that wait for a program.
struct Turn(Rc<Cell<u32>>);

impl Turn {
    fn new(waiting: &Rc<Cell<u32>>) -> Turn {
        waiting.set(waiting.get() + 1);
        Turn(waiting.clone())
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}
