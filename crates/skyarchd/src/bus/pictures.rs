//! Pictures of the screen for other applications (`pictures.rs`), on the bus.
//!
//! To the desktop portal the daemon is a Screenshot backend, `org.freedesktop.impl.portal.Screenshot`
//! under a name of its own ([`NAME`]), which `skyarch.portal` and `hyprland-portals.conf` route to.
//! Only whoever has the portal's name may ask. That keeps other programs from asking past the portal, but a
//! program that isn't sandboxed can take that name, or give the portal another application's ID: which
//! application it is, is what it says of itself, and the shell's card says so.
//!
//! The shell asks the person, over `ai.skyarch.Pictures1` at `/ai/skyarch/Pictures1`:
//!
//! - `Asked` (property): the questions that wait, oldest first, as a JSON list of `id`, `kind`
//!   (`picture` or `colour`) and `app` (its name; empty when the portal doesn't know it). An
//!   answered one stays until its picture is taken. On a locked screen there are none: they wait, and
//!   come back once it is unlocked.
//! - `Answer(id, given, x, y, width, height)`: `everything`, `area` (in the layout), `point` (for a
//!   colour, at `x`, `y`) or `nothing`. The shell's question has to be off the screen by then, or
//!   on its way. Only the shell that systemd runs may answer, by itself and not a program it
//!   started: the compositor has other programs ask before they capture, and an answer of theirs
//!   would go around that.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::json;
use skyarch_apps::Apps;
use zbus::blocking::Connection;
use zbus::fdo::{self, DBusProxy, RequestNameFlags};
use zbus::interface;
use zbus::message::Header;
use zbus::object_server::ObjectServer;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

use super::{POINTER_GUARD, agent_pointed_within, peer};
use crate::audit::{Peer, aside};
use crate::own::Area;
use crate::pictures::{self, Asker, Camera, Handle, Kind, Pictures, Refused};

/// The backend's name; its portal file has the same.
const NAME: &str = "org.freedesktop.impl.portal.desktop.skyarch";
/// Where every portal backend has its object.
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
/// The portal itself, which applications talk to.
const PORTAL: &str = "org.freedesktop.portal.Desktop";
pub const PATH: &str = "/ai/skyarch/Pictures1";
/// The shell on the bus, and its unit.
const SHELL: &str = "ai.skyarch.Shell";
const SHELL_UNIT: &str = "skyarch-shell.service";

type Results = HashMap<String, OwnedValue>;

/// Serves both objects on the daemon's `connection`, and takes the backend's name.
pub fn start(connection: &Connection, camera: Camera) -> zbus::Result<()> {
    if let Some(folder) = pictures::folder() {
        pictures::clear(&folder);
    }
    let pictures = Pictures::new(camera.locked.clone());
    let server = connection.object_server();
    server.at(
        PATH,
        Pictures1 {
            asked: Mutex::new("[]".into()),
            pictures: pictures.clone(),
        },
    )?;
    let told = connection.clone();
    pictures.tell(Box::new(move |list| {
        if let Err(e) = publish(&told, list) {
            eprintln!("skyarchd: could not tell the shell who wants a picture: {e}");
        }
    }));
    pictures.follow_lock()?;
    server.at(PORTAL_PATH, Screenshot { pictures, camera })?;
    connection.request_name_with_flags(NAME, RequestNameFlags::DoNotQueue.into())?;
    Ok(())
}

/// The questions, for the shell.
#[derive(Debug)]
struct Pictures1 {
    asked: Mutex<String>,
    pictures: Pictures,
}

fn publish(connection: &Connection, list: String) -> zbus::Result<()> {
    let object = connection.object_server().interface::<_, Pictures1>(PATH)?;
    let pictures = object.get();
    *pictures.shown() = list;
    zbus::block_on(pictures.asked_changed(object.signal_emitter()))
}

impl Pictures1 {
    /// What the property says, for a moment: not to be held while anything is told or waited for.
    fn shown(&self) -> MutexGuard<'_, String> {
        self.asked.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[interface(name = "ai.skyarch.Pictures1")]
impl Pictures1 {
    /// The questions that wait, as JSON.
    #[zbus(property)]
    fn asked(&self) -> String {
        self.shown().clone()
    }

    /// The person's answer to the question `id`.
    #[allow(clippy::too_many_arguments)]
    async fn answer(
        &self,
        id: u32,
        given: String,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<()> {
        let agents = given != "nothing" && agent_pointed_within(POINTER_GUARD);
        let peer = peer(&header, connection).await?;
        let refused = if !is_shell(peer.pid, connection).await.unwrap_or(false) {
            "only the running shell answers".to_owned()
        } else if agents {
            "the agent has just used the pointer itself: click again".to_owned()
        } else {
            match self.pictures.answer(id, &given, [x, y, width, height]) {
                Ok(()) => return Ok(()),
                Err(why) => why,
            }
        };
        let given: String = given.chars().take(16).collect();
        aside(
            "picture_answer_refused",
            Some(&peer),
            json!({ "picture": id, "given": given, "error": refused }),
        );
        Err(fdo::Error::Failed(refused))
    }
}

/// Whether the process `pid` is the shell that the user's systemd runs.
pub(super) async fn is_shell(pid: u32, connection: &zbus::Connection) -> zbus::Result<bool> {
    const SYSTEMD: &str = "org.freedesktop.systemd1";
    let unit: OwnedObjectPath = connection
        .call_method(
            Some(SYSTEMD),
            "/org/freedesktop/systemd1",
            Some("org.freedesktop.systemd1.Manager"),
            "GetUnitByPID",
            &(pid,),
        )
        .await?
        .body()
        .deserialize()?;
    let property = async |interface: &str, name: &str| -> zbus::Result<OwnedValue> {
        connection
            .call_method(
                Some(SYSTEMD),
                &unit,
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(interface, name),
            )
            .await?
            .body()
            .deserialize()
    };
    let id = property("org.freedesktop.systemd1.Unit", "Id").await?;
    let main = property("org.freedesktop.systemd1.Service", "MainPID").await?;
    Ok(<&str>::try_from(&id)? == SHELL_UNIT && u32::try_from(&main)? == pid)
}

/// The backend.
struct Screenshot {
    pictures: Pictures,
    camera: Camera,
}

/// One request of the portal's, which it closes when the application gives up.
struct Request {
    pictures: Pictures,
    handle: Handle,
}

#[interface(name = "org.freedesktop.impl.portal.Request")]
impl Request {
    async fn close(&self) {
        let (pictures, handle) = (self.pictures.clone(), self.handle.clone());
        // It tells the bus, which this thread serves.
        blocking::unblock(move || pictures.withdraw(&handle)).await;
    }
}

#[interface(name = "org.freedesktop.impl.portal.Screenshot")]
impl Screenshot {
    /// A picture of the screen, as the person gives it. What the portal says of the application's
    /// permission doesn't matter: they are asked each time.
    #[allow(clippy::too_many_arguments)]
    async fn screenshot(
        &self,
        handle: ObjectPath<'_>,
        app_id: String,
        _parent_window: String,
        _options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<(u32, Results)> {
        let peer = portal(&header, connection).await?;
        let camera = self.camera.clone();
        let taken = self
            .ask(
                Kind::Picture,
                &handle,
                app_id,
                peer,
                connection,
                server,
                move |part| {
                    let picture = camera.take(part)?;
                    let folder = pictures::folder().ok_or("XDG_RUNTIME_DIR is not set")?;
                    let path = picture.write(&folder)?;
                    let uri = pictures::uri(&path);
                    pictures::forget_later(path);
                    Ok(uri)
                },
            )
            .await?;
        answer(taken, |uri| ("uri", Value::from(uri)))
    }

    /// The colour of a place the person clicks.
    #[allow(clippy::too_many_arguments)]
    async fn pick_color(
        &self,
        handle: ObjectPath<'_>,
        app_id: String,
        _parent_window: String,
        _options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<(u32, Results)> {
        let peer = portal(&header, connection).await?;
        let camera = self.camera.clone();
        let taken = self
            .ask(
                Kind::Colour,
                &handle,
                app_id,
                peer,
                connection,
                server,
                move |part| Ok(camera.take(part)?.colour()),
            )
            .await?;
        answer(taken, |colour| ("color", Value::from(colour)))
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }
}

impl Screenshot {
    #[allow(clippy::too_many_arguments)]
    async fn ask<T: Send + 'static>(
        &self,
        kind: Kind,
        handle: &ObjectPath<'_>,
        app_id: String,
        peer: Peer,
        connection: &zbus::Connection,
        server: &ObjectServer,
        take: impl FnOnce(Option<Area>) -> Result<T, crate::desktop::Error> + Send + 'static,
    ) -> fdo::Result<Result<T, Refused>> {
        // Without the shell nobody would ever be asked.
        let shell = DBusProxy::new(connection)
            .await?
            .name_has_owner(SHELL.try_into().expect("a name"))
            .await?;
        let called = Handle::new(handle);
        if shell {
            let request = Request {
                pictures: self.pictures.clone(),
                handle: called.clone(),
            };
            server.at(handle, request).await?;
        }
        let pictures = self.pictures.clone();
        let taken = blocking::unblock(move || {
            let apps = Apps::load();
            let name = apps.by_id(&app_id).map_or(&app_id, |a| &a.name).clone();
            let asker = Asker { id: app_id, name };
            let (given, taken) = if shell {
                pictures.ask(&called, kind, &asker, take)
            } else {
                let why = "the shell isn't running, so nobody can be asked";
                ("nothing", Err(Refused::Failed(why.into())))
            };
            let mut record = json!({ "kind": kind.name(), "app": asker.id, "given": given });
            match taken.as_ref().err() {
                None => {}
                Some(Refused::Failed(why)) => {
                    eprintln!("skyarchd: no {} for {:?}: {why}", kind.name(), asker.id);
                    record["error"] = json!(why);
                }
                Some(refused) => record["refused"] = json!(format!("{refused:?}")),
            }
            aside("picture", Some(&peer), record);
            taken
        })
        .await;
        if shell {
            server.remove::<Request, _>(handle).await?;
        }
        Ok(taken)
    }
}

/// The reply to the portal: its response code, and what was `taken`.
fn answer<T>(
    taken: Result<T, Refused>,
    result: impl FnOnce(T) -> (&'static str, Value<'static>),
) -> fdo::Result<(u32, Results)> {
    match taken {
        Ok(taken) => {
            let (key, value) = result(taken);
            let value =
                OwnedValue::try_from(value).map_err(|e| fdo::Error::Failed(e.to_string()))?;
            Ok((0, HashMap::from([(key.to_owned(), value)])))
        }
        Err(refused) => Ok((refused.response(), HashMap::new())),
    }
}

/// The portal that sent a call; an error for any other program.
async fn portal(header: &Header<'_>, connection: &zbus::Connection) -> fdo::Result<Peer> {
    let peer = peer(header, connection).await?;
    let owner = DBusProxy::new(connection)
        .await?
        .get_name_owner(PORTAL.try_into().expect("a name"))
        .await;
    if owner.is_ok_and(|owner| {
        header
            .sender()
            .is_some_and(|sender| *sender == *owner.inner())
    }) {
        return Ok(peer);
    }
    let error = "only the desktop portal asks for pictures";
    aside("picture_refused", Some(&peer), json!({ "error": error }));
    Err(fdo::Error::AccessDenied(error.into()))
}
