//! A made-up background app with an icon and a menu, good or bad. The tests use it, and
//! `examples/tray-item.rs` runs it to be looked at.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zbus::blocking::Connection;
use zbus::blocking::connection::Builder;
use zbus::fdo;
use zbus::interface;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Structure, Value};

pub const ITEM: &str = "/StatusNotifierItem";
const MENU: &str = "/Menu";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";

pub type Pixmap = (i32, i32, Vec<u8>);

/// What the app says of its icon.
#[derive(Debug, Clone)]
pub struct Says {
    pub id: String,
    pub title: String,
    pub status: String,
    pub icon_name: String,
    pub pixmaps: Vec<Pixmap>,
    pub attention: Vec<Pixmap>,
    pub tooltip: (String, String),
    pub label: String,
    /// Whether it has a menu, and whether that is all it has.
    pub menu: bool,
    pub only_menu: bool,
    /// Whether it does something on a click.
    pub activates: bool,
    /// Whether it never answers.
    pub hangs: bool,
    /// How long it takes to give its picture.
    pub takes: Duration,
    /// How many items its menu has besides the usual ones.
    pub more: i32,
}

impl Default for Says {
    fn default() -> Says {
        Says {
            id: "made-up".into(),
            title: "Made-up app".into(),
            status: "Active".into(),
            icon_name: String::new(),
            pixmaps: vec![
                square(22, [255, 40, 120, 220]),
                square(64, [255, 40, 120, 220]),
            ],
            attention: vec![square(64, [255, 220, 60, 40])],
            tooltip: ("Made-up app".into(), "<b>2</b> messages".into()),
            label: String::new(),
            menu: true,
            only_menu: false,
            activates: true,
            hangs: false,
            takes: Duration::ZERO,
            more: 0,
        }
    }
}

/// A square of one colour (A, R, G, B) with a clear edge.
pub fn square(side: i32, argb: [u8; 4]) -> Pixmap {
    let edge = side / 8;
    let inside = |at: i32| (edge..side - edge).contains(&at);
    let pixel = |at: i32| match inside(at % side) && inside(at / side) {
        true => argb,
        false => [0; 4],
    };
    (side, side, (0..side * side).flat_map(pixel).collect())
}

type Shared = Arc<Mutex<(Says, bool)>>;

struct Item {
    says: Shared,
    done: Sender<String>,
}

async fn hang(says: &Shared) -> Says {
    let says = says.lock().unwrap().0.clone();
    if says.hangs {
        std::future::pending::<()>().await;
    }
    says
}

fn unknown() -> fdo::Error {
    fdo::Error::UnknownMethod("not here".into())
}

#[interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property)]
    async fn id(&self) -> String {
        hang(&self.says).await.id
    }

    #[zbus(property)]
    async fn title(&self) -> String {
        hang(&self.says).await.title
    }

    #[zbus(property)]
    async fn status(&self) -> String {
        hang(&self.says).await.status
    }

    #[zbus(property)]
    async fn icon_name(&self) -> String {
        hang(&self.says).await.icon_name
    }

    #[zbus(property)]
    async fn icon_pixmap(&self) -> Vec<Pixmap> {
        let says = hang(&self.says).await;
        async_io::Timer::after(says.takes).await;
        says.pixmaps
    }

    #[zbus(property)]
    async fn attention_icon_pixmap(&self) -> Vec<Pixmap> {
        hang(&self.says).await.attention
    }

    #[zbus(property)]
    async fn tool_tip(&self) -> (String, Vec<Pixmap>, String, String) {
        let (about, more) = hang(&self.says).await.tooltip;
        (String::new(), Vec::new(), about, more)
    }

    #[zbus(property, name = "XAyatanaLabel")]
    async fn label(&self) -> String {
        hang(&self.says).await.label
    }

    #[zbus(property)]
    async fn menu(&self) -> fdo::Result<OwnedObjectPath> {
        match hang(&self.says).await.menu {
            true => Ok(OwnedObjectPath::try_from(MENU).unwrap()),
            false => Err(fdo::Error::UnknownProperty("no menu".into())),
        }
    }

    #[zbus(property)]
    async fn item_is_menu(&self) -> bool {
        hang(&self.says).await.only_menu
    }

    async fn activate(&self, _x: i32, _y: i32) -> fdo::Result<()> {
        if !hang(&self.says).await.activates {
            return Err(unknown());
        }
        let _ = self.done.send("activate".into());
        Ok(())
    }

    async fn secondary_activate(&self, _x: i32, _y: i32) {
        hang(&self.says).await;
        let _ = self.done.send("second".into());
    }

    async fn context_menu(&self, _x: i32, _y: i32) {
        hang(&self.says).await;
        let _ = self.done.send("own menu".into());
    }

    async fn scroll(&self, delta: i32, orientation: String) {
        hang(&self.says).await;
        let _ = self.done.send(format!("scroll {delta} {orientation}"));
    }

    async fn provide_xdg_activation_token(&self, token: String) {
        hang(&self.says).await;
        let _ = self.done.send(format!("token {token}"));
    }

    #[zbus(signal)]
    async fn new_icon(to: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_status(to: &SignalEmitter<'_>, status: &str) -> zbus::Result<()>;
}

struct Menu {
    says: Shared,
    done: Sender<String>,
}

type Node = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

fn node(id: i32, properties: &[(&str, Value<'_>)]) -> OwnedValue {
    let properties = properties
        .iter()
        .map(|(name, value)| ((*name).to_owned(), value.try_to_owned().unwrap()));
    let properties: HashMap<String, OwnedValue> = properties.collect();
    let node = Structure::from((id, properties, Vec::<OwnedValue>::new()));
    Value::from(node).try_into().unwrap()
}

#[interface(name = "com.canonical.dbusmenu")]
impl Menu {
    async fn about_to_show(&self, _id: i32) -> bool {
        hang(&self.says).await;
        false
    }

    async fn get_layout(&self, parent: i32, _depth: i32, _names: Vec<String>) -> (u32, Node) {
        let more = hang(&self.says).await.more;
        let away = i32::from(self.says.lock().unwrap().1);
        let line = || node(90, &[("type", "separator".into())]);
        let mut under = match parent {
            0 => vec![
                node(
                    1,
                    &[
                        ("label", "_Open".into()),
                        ("icon-name", "document-open".into()),
                    ],
                ),
                node(
                    2,
                    &[
                        ("label", "Away".into()),
                        ("toggle-type", "checkmark".into()),
                        ("toggle-state", away.into()),
                    ],
                ),
                node(
                    3,
                    &[
                        ("label", "Sounds".into()),
                        ("children-display", "submenu".into()),
                    ],
                ),
                node(
                    4,
                    &[("label", "Update (none)".into()), ("enabled", false.into())],
                ),
                line(),
                node(5, &[("label", "Quit".into())]),
            ],
            3 => ["All", "Mentions", "None"]
                .into_iter()
                .zip(31..)
                .map(|(label, id)| {
                    let radio = ("toggle-type", "radio".into());
                    let on = ("toggle-state", i32::from(id == 32).into());
                    node(id, &[("label", label.into()), radio, on])
                })
                .collect(),
            // Another level under each, without end.
            _ => vec![node(
                parent + 1,
                &[
                    ("label", format!("Level {parent}").as_str().into()),
                    ("children-display", "submenu".into()),
                ],
            )],
        };
        if parent == 0 {
            under.extend((0..more).map(|n| {
                let label = format!("<b>Item</b> {n} {}", "long ".repeat(50));
                node(
                    1000 + n,
                    &[
                        ("label", label.as_str().into()),
                        ("children-display", "submenu".into()),
                    ],
                )
            }));
        }
        (1, (parent, HashMap::new(), under))
    }

    async fn event(
        &self,
        id: i32,
        what: String,
        _data: OwnedValue,
        _time: u32,
        #[zbus(signal_emitter)] to: SignalEmitter<'_>,
    ) {
        hang(&self.says).await;
        if (id, what.as_str()) == (2, "clicked") {
            {
                let mut says = self.says.lock().unwrap();
                says.1 = !says.1;
            }
            let _ = Menu::layout_updated(&to, 2, 0).await;
        }
        let _ = self.done.send(format!("{what} {id}"));
    }

    #[zbus(signal)]
    async fn layout_updated(to: &SignalEmitter<'_>, revision: u32, parent: i32)
    -> zbus::Result<()>;
}

/// The app. It leaves the bus when this is dropped.
#[derive(Debug)]
pub struct Program {
    pub bus: Connection,
    says: Shared,
    /// What was done to it.
    pub done: Receiver<String>,
}

impl Program {
    /// On the session bus, or the one at `address`.
    pub fn new(address: Option<&str>, says: Says) -> zbus::Result<Program> {
        let (sender, done) = channel();
        let says: Shared = Arc::new(Mutex::new((says, false)));
        let item = Item {
            says: says.clone(),
            done: sender.clone(),
        };
        let menu = Menu {
            says: says.clone(),
            done: sender,
        };
        let bus = match address {
            Some(address) => Builder::address(address)?,
            None => Builder::session()?,
        };
        let bus = bus.serve_at(ITEM, item)?.serve_at(MENU, menu)?.build()?;
        Ok(Program { bus, says, done })
    }

    /// Tells the watcher of its icon, by a name or a path.
    pub fn register(&self, service: &str) -> zbus::Result<()> {
        let (path, method) = ("/StatusNotifierWatcher", "RegisterStatusNotifierItem");
        self.bus
            .call_method(Some(WATCHER), path, Some(WATCHER), method, &(service,))?;
        Ok(())
    }

    /// Changes what it says, and tells of it.
    pub fn change(&self, change: impl FnOnce(&mut Says)) {
        change(&mut self.says.lock().unwrap().0);
        self.tell();
    }

    pub fn tell(&self) {
        let (item, name) = ("org.kde.StatusNotifierItem", "NewIcon");
        let _ = self.bus.emit_signal(None::<&str>, ITEM, item, name, &());
    }
}
