//! What every service here needs: its objects in one reading, calls that polkit may ask about,
//! errors in words, and a thread that reads again after a change.

use std::collections::HashMap;
use std::fmt;
use std::io::ErrorKind;
use std::time::Duration;

use async_channel::{Receiver, Sender};
use async_io::Timer;
use futures_lite::{FutureExt, StreamExt, stream};
use zbus::blocking::Connection;
use zbus::blocking::proxy::{Builder, Proxy};
use zbus::proxy::{CacheProperties, MethodFlags};
use zbus::zvariant::{DynamicDeserialize, DynamicType, OwnedObjectPath, OwnedValue, Value};
use zbus::{MatchRule, Message, MessageStream};

/// How long a service may take to answer what it knows.
const SOON: Duration = Duration::from_secs(10);
/// The same, where it waits for a device or a person.
const LATE: Duration = Duration::from_secs(120);
/// How long changes may gather before a new reading: a scan changes every access point at once.
const GATHER: Duration = Duration::from_millis(200);
/// How many signals may wait while a reading is made. A full queue would hold up the connection,
/// and with it the reading's own answers.
const QUEUE: Option<usize> = Some(1024);

/// Why something couldn't be read or done, for the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The service isn't installed or doesn't run.
    Missing(String),
    /// It runs, but doesn't answer.
    Silent(String),
    /// polkit, or the service itself, said no.
    Refused,
    /// Anything else, as a sentence.
    Failed(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Missing(service) => write!(f, "{service} isn't running."),
            Error::Silent(service) => write!(f, "{service} doesn't answer."),
            Error::Refused => write!(f, "The system didn't allow this change."),
            Error::Failed(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<zbus::Error> for Error {
    fn from(error: zbus::Error) -> Error {
        let (name, words) = match &error {
            zbus::Error::MethodError(name, words, _) => {
                (name.to_string(), words.clone().unwrap_or_default())
            }
            zbus::Error::FDO(error) => {
                use zbus::DBusError;
                (
                    error.name().to_string(),
                    error.description().unwrap_or_default().to_owned(),
                )
            }
            error if is_silence(error) => return Error::Silent("The service for this".into()),
            other => return Error::Failed(sentence(&other.to_string())),
        };
        let last = name.rsplit('.').next().unwrap_or_default();
        match last {
            "ServiceUnknown" | "NameHasNoOwner" | "SpawnServiceNotFound" => {
                Error::Missing("The service for this".into())
            }
            "AccessDenied"
            | "AuthFailed"
            | "NotAuthorized"
            | "PermissionDenied"
            | "InteractiveAuthorizationRequired" => Error::Refused,
            _ if words.is_empty() => Error::Failed(sentence(last)),
            _ => Error::Failed(sentence(&words)),
        }
    }
}

impl From<zbus::zvariant::Error> for Error {
    fn from(error: zbus::zvariant::Error) -> Error {
        zbus::Error::from(error).into()
    }
}

impl From<zbus::fdo::Error> for Error {
    fn from(error: zbus::fdo::Error) -> Error {
        zbus::Error::from(error).into()
    }
}

impl Error {
    /// The same, with the service's name where it is missing.
    pub(crate) fn of(error: impl Into<Error>, service: &str) -> Error {
        match error.into() {
            Error::Missing(_) => Error::Missing(service.to_owned()),
            Error::Silent(_) => Error::Silent(service.to_owned()),
            other => other,
        }
    }
}

/// Whether a call ended because no answer came in time.
pub(crate) fn is_silence(error: &zbus::Error) -> bool {
    matches!(error, zbus::Error::InputOutput(error) if error.kind() == ErrorKind::TimedOut)
}

/// `words` with a capital and a full stop.
pub(crate) fn sentence(words: &str) -> String {
    let words = words.trim();
    let mut letters = words.chars();
    let Some(first) = letters.next() else {
        return "It didn't work.".into();
    };
    let end = if words.ends_with(['.', '!', '?']) {
        ""
    } else {
        "."
    };
    first.to_uppercase().collect::<String>() + letters.as_str() + end
}

/// A password on its way from its field to the service that keeps it. It can't be printed: neither
/// a log nor an error ever has it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(secret: impl Into<String>) -> Secret {
        Secret(secret.into())
    }

    pub(crate) fn reveal(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(…)")
    }
}

/// The properties of an interface.
pub(crate) type Properties = HashMap<String, OwnedValue>;

/// Everything a service has, from its ObjectManager: one call, so it's all of one moment.
#[derive(Debug, Default)]
pub(crate) struct Objects(pub HashMap<OwnedObjectPath, HashMap<String, Properties>>);

impl Objects {
    pub fn read(bus: &Connection, service: &str, root: &str) -> zbus::Result<Objects> {
        let tree = proxy(bus, service, root, "org.freedesktop.DBus.ObjectManager")?;
        let objects = get(&tree, "GetManagedObjects", &())?;
        Ok(Objects(objects))
    }

    /// A property, if the object has the interface, and that the property, of that type.
    pub fn get<T: TryFrom<OwnedValue>>(
        &self,
        path: &str,
        interface: &str,
        name: &str,
    ) -> Option<T> {
        // By comparing, since a path's hash isn't its string's; there are few enough.
        let (_, interfaces) = self.0.iter().find(|(at, _)| at.as_str() == path)?;
        value(interfaces.get(interface)?, name)
    }

    /// The paths of the objects with `interface`, in order.
    pub fn with<'a>(&'a self, interface: &str) -> Vec<&'a OwnedObjectPath> {
        let mut paths: Vec<_> = self
            .0
            .iter()
            .filter(|(_, interfaces)| interfaces.contains_key(interface))
            .map(|(path, _)| path)
            .collect();
        paths.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        paths
    }
}

pub(crate) fn value<T: TryFrom<OwnedValue>>(properties: &Properties, name: &str) -> Option<T> {
    T::try_from(properties.get(name)?.try_clone().ok()?).ok()
}

/// A proxy that asks every time.
pub(crate) fn proxy<'a>(
    bus: &Connection,
    service: &'a str,
    path: &'a str,
    interface: &'a str,
) -> zbus::Result<Proxy<'a>> {
    Builder::new(bus)
        .destination(service)?
        .path(path)?
        .interface(interface)?
        .cache_properties(CacheProperties::No)
        .build()
}

/// Waits for an answer, but not for ever: a service that hangs gives none.
fn within<T>(time: Duration, answer: impl Future<Output = zbus::Result<T>>) -> zbus::Result<T> {
    async_io::block_on(answer.or(async {
        Timer::after(time).await;
        Err(std::io::Error::from(ErrorKind::TimedOut).into())
    }))
}

/// A call that the service answers by itself, and so soon.
pub(crate) fn get<R>(
    proxy: &Proxy<'_>,
    method: &str,
    body: &(impl zbus::export::serde::Serialize + DynamicType),
) -> zbus::Result<R>
where
    R: for<'d> DynamicDeserialize<'d>,
{
    within(SOON, proxy.inner().call(method, body))
}

/// A call that waits for something else: a device, or a person at it.
pub(crate) fn wait<R>(
    proxy: &Proxy<'_>,
    method: &str,
    body: &(impl zbus::export::serde::Serialize + DynamicType),
) -> zbus::Result<R>
where
    R: for<'d> DynamicDeserialize<'d>,
{
    within(LATE, proxy.inner().call(method, body))
}

/// A call that takes as long as it takes: a large file is copied, somebody types a password.
pub(crate) fn unhurried<R>(
    proxy: &Proxy<'_>,
    method: &str,
    body: &(impl zbus::export::serde::Serialize + DynamicType),
) -> zbus::Result<R>
where
    R: for<'d> DynamicDeserialize<'d>,
{
    async_io::block_on(proxy.inner().call(method, body))
}

/// Sets a property.
pub(crate) fn set<'v>(
    proxy: &Proxy<'_>,
    name: &str,
    value: impl Into<Value<'v>> + 'v,
) -> zbus::Result<()> {
    within(SOON, async {
        Ok(proxy.inner().set_property(name, value).await?)
    })
}

/// A call about which polkit may ask the person.
pub(crate) fn ask<R>(
    proxy: &Proxy<'_>,
    method: &str,
    body: &(impl zbus::export::serde::Serialize + DynamicType),
) -> zbus::Result<R>
where
    R: for<'d> DynamicDeserialize<'d>,
{
    let flags = MethodFlags::AllowInteractiveAuth.into();
    let answer = within(LATE, proxy.inner().call_with_flags(method, flags, body))?;
    answer.ok_or(zbus::Error::InvalidReply)
}

/// [`ask`], away from here: its answer, for one who may not want to wait for it.
pub(crate) fn asking<R>(
    bus: &Connection,
    (service, path, interface): (&'static str, &'static str, &'static str),
    method: &'static str,
    body: impl zbus::export::serde::Serialize + DynamicType + Send + 'static,
) -> Receiver<zbus::Result<R>>
where
    R: for<'d> DynamicDeserialize<'d> + Send + 'static,
{
    let (sender, answer) = async_channel::bounded(1);
    let bus = bus.clone();
    let thread = std::thread::Builder::new().name("ask".into());
    // Without a thread, the receiver finds its channel closed.
    let _ = thread.spawn(move || {
        let answer = proxy(&bus, service, path, interface).and_then(|p| ask(&p, method, &body));
        let _ = sender.send_blocking(answer);
    });
    answer
}

/// Whose signals say that something changed.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Of {
    /// All of a service.
    Service(&'static str),
    /// All of one that starts when it's asked and soon ends again: its going is no news, and
    /// reading again would start it.
    OnDemand(&'static str),
    /// One object's: the service also tells of what has nothing to do with this.
    Object(&'static str, &'static str),
}

/// Reads now, and again soon after any signal of `sources` or when one comes and goes; sends what
/// differs from the last, until nobody listens.
pub(crate) fn watch<T: Clone + PartialEq + Send + 'static>(
    bus: &Connection,
    sources: &'static [Of],
    read: impl Fn() -> T + Send + 'static,
) -> Receiver<T> {
    let (sender, receiver) = async_channel::bounded(1);
    let bus = bus.clone();
    let thread = std::thread::Builder::new().name("watch".into());
    // Without a thread, the receiver finds its channel closed.
    let _ = thread.spawn(move || {
        let _ = async_io::block_on(follow(&bus, sources, read, &sender));
    });
    receiver
}

async fn follow<T: Clone + PartialEq>(
    bus: &Connection,
    sources: &[Of],
    read: impl Fn() -> T,
    sender: &Sender<T>,
) -> zbus::Result<()> {
    let signals = || MatchRule::builder().msg_type(zbus::message::Type::Signal);
    let mut changes = stream::pending().boxed();
    for source in sources {
        let (service, own) = match source {
            Of::Service(service) | Of::OnDemand(service) => (*service, signals().sender(*service)?),
            Of::Object(service, path) => (*service, signals().sender(*service)?.path(*path)?),
        };
        let owner = signals()
            .sender("org.freedesktop.DBus")?
            .member("NameOwnerChanged")?
            .arg(0, service)?
            .build();
        let mut rules = vec![own.build()];
        if !matches!(source, Of::OnDemand(_)) {
            rules.push(owner);
        }
        for rule in rules {
            let more = MessageStream::for_match_rule(rule, bus.inner(), QUEUE).await?;
            // One ends only with the connection, and then nothing comes anymore.
            changes = changes.or(more.map(drop)).boxed();
        }
    }
    let mut last = None;
    loop {
        let now = read();
        if last.as_ref() != Some(&now) {
            if sender.send(now.clone()).await.is_err() {
                return Ok(());
            }
            last = Some(now);
        }
        let changed = async {
            changes.next().await;
            true
        };
        let gone = async {
            sender.closed().await;
            false
        };
        if !changed.or(gone).await {
            return Ok(());
        }
        // What else comes in the meantime is in the same reading.
        let mut until = Timer::after(GATHER);
        while async { changes.next().await.is_some() }
            .or(async {
                (&mut until).await;
                false
            })
            .await
        {}
    }
}

/// What `path` of `service` tells, for one whose signals say more than that something changed.
/// `read` makes it of each signal, in order; called without one at first and whenever the service
/// comes or goes. Until nobody listens.
pub(crate) fn hear<T: Send + 'static>(
    bus: &Connection,
    service: &'static str,
    path: &'static str,
    mut read: impl FnMut(Option<&Message>) -> Vec<T> + Send + 'static,
) -> Receiver<T> {
    let (sender, receiver) = async_channel::unbounded();
    let bus = bus.clone();
    let thread = std::thread::Builder::new().name("hear".into());
    // Without a thread, the receiver finds its channel closed.
    let _ = thread.spawn(move || {
        let _ = async_io::block_on(listen(&bus, service, path, &mut read, &sender));
    });
    receiver
}

async fn listen<T>(
    bus: &Connection,
    service: &'static str,
    path: &'static str,
    read: &mut impl FnMut(Option<&Message>) -> Vec<T>,
    sender: &Sender<T>,
) -> zbus::Result<()> {
    let signals = || MatchRule::builder().msg_type(zbus::message::Type::Signal);
    let own = signals().sender(service)?.path(path)?.build();
    let owners = signals()
        .sender("org.freedesktop.DBus")?
        .member("NameOwnerChanged")?
        .arg(0, service)?
        .build();
    // Before the first reading, so that no change falls between the two.
    let mut own = MessageStream::for_match_rule(own, bus.inner(), QUEUE).await?;
    let mut owners = MessageStream::for_match_rule(owners, bus.inner(), QUEUE).await?;
    // Without a bus between them, there is nobody else to hear from.
    let direct = !bus.inner().is_bus();
    let mut owner = match direct {
        true => None,
        false => zbus::fdo::DBusProxy::new(bus.inner())
            .await?
            .get_name_owner(service.try_into()?)
            .await
            .ok()
            .map(|owner| owner.to_string()),
    };
    let mut told = read(None);
    loop {
        for one in told {
            if sender.send(one).await.is_err() {
                return Ok(());
            }
        }
        let gone = async {
            sender.closed().await;
            None
        };
        let Some(message) = owners.next().or(own.next()).or(gone).await else {
            return Ok(());
        };
        let message = message?;
        let from = message.header().sender().map(ToString::to_string);
        told = if from.as_deref() == Some("org.freedesktop.DBus") {
            let (_, _, now): (String, String, String) = message.body().deserialize()?;
            owner = Some(now).filter(|now| !now.is_empty());
            read(None)
        } else if direct || (from.is_some() && from == owner) {
            read(Some(&message))
        } else {
            // Any program can send a signal to this connection alone, which passes the rules; who
            // it's from, the bus says.
            Vec::new()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_sentences_and_secrets_never_words() {
        assert_eq!(sentence("no route to host"), "No route to host.");
        assert_eq!(sentence("Is it on?"), "Is it on?");
        assert_eq!(sentence(" "), "It didn't work.");
        let gone = zbus::fdo::Error::ServiceUnknown("org.bluez was not provided".into());
        assert_eq!(
            Error::of(gone, "Bluetooth").to_string(),
            "Bluetooth isn't running."
        );
        let denied = zbus::fdo::Error::AccessDenied("no".into());
        assert_eq!(Error::from(denied), Error::Refused);
        assert_eq!(
            Error::from(zbus::fdo::Error::Failed("busy".into())),
            Error::Failed("Busy.".into())
        );
        let late = within::<()>(Duration::ZERO, std::future::pending()).unwrap_err();
        let late = Error::of(late, "NetworkManager");
        assert_eq!(late, Error::Silent("NetworkManager".into()));
        assert!(!format!("{:?}", Secret::new("hunter22")).contains("hunter"));
    }
}
