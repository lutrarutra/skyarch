//! Calls and signals, for the services the windows speak to. The calls wait for their answer: make
//! them away from the main loop.

use std::thread;
use std::time::Duration;

use async_channel::{Receiver, Sender};
use zbus::blocking::fdo::DBusProxy;
use zbus::blocking::proxy::{Builder, Proxy};
use zbus::blocking::{Connection, MessageIterator};
use zbus::message::Type;
use zbus::proxy::CacheProperties;
use zbus::{MatchRule, Message};

/// How long to wait before following a service again when the bus is gone.
const RETRY: Duration = Duration::from_secs(2);

/// Which bus a service is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bus {
    System,
    Session,
}

impl Bus {
    pub fn connect(self) -> zbus::Result<Connection> {
        match self {
            Bus::System => Connection::system(),
            Bus::Session => Connection::session(),
        }
    }
}

/// An object of a service. Its properties are read each time.
pub(crate) fn object<'a>(
    connection: &Connection,
    name: &'a str,
    path: &'a str,
    interface: &'a str,
) -> zbus::Result<Proxy<'a>> {
    Builder::new(connection)
        .destination(name)?
        .path(path)?
        .interface(interface)?
        .cache_properties(CacheProperties::No)
        .build()
}

/// Why a call to `who` (`The installer`) failed, in its own words where it has some. The bus's, and
/// those under the bus's names for errors, go to the log: they are nothing to most people.
pub(crate) fn words(who: &str, error: zbus::Error) -> String {
    let plain = match &error {
        zbus::Error::MethodError(name, words, _) => match name.as_str() {
            "org.freedesktop.DBus.Error.ServiceUnknown"
            | "org.freedesktop.DBus.Error.NameHasNoOwner" => "isn't running.",
            "org.freedesktop.DBus.Error.NoReply" | "org.freedesktop.DBus.Error.Disconnected" => {
                "stopped before it answered."
            }
            "org.freedesktop.DBus.Error.AccessDenied"
            | "org.freedesktop.DBus.Error.AuthFailed"
            | "org.freedesktop.DBus.Error.InteractiveAuthorizationRequired" => "doesn't allow it.",
            name if name.starts_with("org.freedesktop.DBus.Error.") => "couldn't do it.",
            _ => match words {
                Some(words) => return words.clone(),
                None => "refused it without saying why.",
            },
        },
        _ => "can't be reached.",
    };
    eprintln!("skyarch-shell: {who} {plain} {error}");
    format!("{who} {plain}")
}

/// What the service `name` tells through its object at `path`. `read` makes it: called without a
/// message at first and whenever the service comes or goes, and with each signal of the object. It
/// runs on a thread that listens again after the bus was gone, until the receiver is dropped.
pub(crate) fn follow<T: Send + 'static>(
    bus: Bus,
    name: &'static str,
    path: String,
    mut read: impl FnMut(&Connection, Option<&Message>) -> Vec<T> + Send + 'static,
) -> Receiver<T> {
    let (sender, told) = async_channel::unbounded();
    let run = move || {
        loop {
            // Asked on a connection of its own: the answers would wait behind the signals.
            let heard = bus.connect().and_then(|asking| {
                listen(&bus.connect()?, name, &path, |m| read(&asking, m), &sender)
            });
            if let Err(e) = heard {
                eprintln!("skyarch-shell: following {name}: {e}");
            }
            if sender.is_closed() {
                return;
            }
            thread::sleep(RETRY);
        }
    };
    if let Err(e) = thread::Builder::new().name("setup".into()).spawn(run) {
        eprintln!("skyarch-shell: following {name}: {e}");
    }
    told
}

/// The signals of the service's object: from whoever has its name, and nobody else.
fn signals_of<'a>(name: &'a str, path: &'a str) -> zbus::Result<MatchRule<'a>> {
    Ok(MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(name)?
        .path(path)?
        .build())
}

/// What a message is to somebody who follows a service.
#[derive(Debug, PartialEq, Eq)]
enum Heard {
    /// The service came, went or changed: its connection now.
    Owner(Option<String>),
    /// A signal of its object.
    Signal,
}

/// Tells what `message` is; None when it says nothing of the service. The bus's rule doesn't
/// suffice: a program can send a signal to this connection alone, which passes every rule. The bus
/// itself writes who sent it, so that can't be made up.
fn heard(message: &Message, name: &str, path: &str, owner: Option<&str>) -> Option<Heard> {
    let header = message.header();
    if header.message_type() != Type::Signal {
        return None;
    }
    let sender = header.sender()?.as_str();
    if sender == "org.freedesktop.DBus" {
        let is = header.member().is_some_and(|m| m == "NameOwnerChanged");
        let (changed, _, now): (String, String, String) =
            message.body().deserialize().ok().filter(|_| is)?;
        return (changed == name).then_some(Heard::Owner(Some(now).filter(|now| !now.is_empty())));
    }
    let its = Some(sender) == owner && header.path().is_some_and(|p| p.as_str() == path);
    its.then_some(Heard::Signal)
}

fn listen<T>(
    connection: &Connection,
    name: &str,
    path: &str,
    mut read: impl FnMut(Option<&Message>) -> Vec<T>,
    told: &Sender<T>,
) -> zbus::Result<()> {
    let bus = DBusProxy::new(connection)?;
    let signals = signals_of(name, path)?;
    let owners = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.freedesktop.DBus")?
        .member("NameOwnerChanged")?
        .arg(0, name)?
        .build();
    // Listening before the first reading, so that no change falls between the two.
    let messages = MessageIterator::from(connection);
    bus.add_match_rule(signals)?;
    bus.add_match_rule(owners)?;
    let mut owner = bus
        .get_name_owner(name.try_into()?)
        .ok()
        .map(|owner| owner.to_string());
    let tell = |heard: Vec<T>| heard.into_iter().all(|one| told.send_blocking(one).is_ok());
    if !tell(read(None)) {
        return Ok(());
    }
    for message in messages {
        let message = message?;
        let heard = match heard(&message, name, path, owner.as_deref()) {
            Some(Heard::Owner(now)) => {
                owner = now;
                read(None)
            }
            Some(Heard::Signal) => read(Some(&message)),
            None => continue,
        };
        if !tell(heard) {
            return Ok(());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAME: &str = "ai.skyarch.Agent1";
    const PATH: &str = "/ai/skyarch/Agent1";

    #[test]
    fn what_the_bus_says_is_told_in_plain_words() {
        let failed = |name: &str, said: Option<&str>| {
            let call = Message::method_call(PATH, "Disks").unwrap();
            let name = zbus::names::OwnedErrorName::try_from(name.to_owned()).unwrap();
            let said = said.map(str::to_owned);
            let error = zbus::Error::MethodError(name, said, call.build(&()).unwrap());
            words("The installer", error)
        };
        let bus = |name: &str, said| failed(&format!("org.freedesktop.DBus.Error.{name}"), said);
        assert_eq!(
            bus("NoReply", Some("Remote peer disconnected")),
            "The installer stopped before it answered."
        );
        assert_eq!(
            bus("ServiceUnknown", Some("The name is not activatable")),
            "The installer isn't running."
        );
        assert_eq!(
            bus(
                "AccessDenied",
                Some("Sender is not authorized to send message")
            ),
            "The installer doesn't allow it."
        );
        for other in ["Failed", "LimitsExceeded", "UnknownMethod"] {
            assert_eq!(bus(other, Some("raw")), "The installer couldn't do it.");
        }
        // The service's own are for the person.
        let own = "ai.skyarch.Install1.Error.disk";
        assert_eq!(failed(own, Some("sda is in use")), "sda is in use");
        assert!(!failed(own, None).contains("skyarch"));
        let practice = "ai.skyarch.Agent1.Error.Practice";
        let waits = "another approval waits: answer it first";
        assert_eq!(failed(practice, Some(waits)), waits);
        let lost = words("The installer", zbus::Error::InterfaceNotFound);
        assert_eq!(lost, "The installer can't be reached.");
    }

    fn signal<B: serde::Serialize + zbus::zvariant::DynamicType>(
        sender: &str,
        path: &str,
        member: &str,
        body: &B,
    ) -> Message {
        Message::signal(path, "ai.skyarch.Agent1", member)
            .and_then(|m| m.sender(sender))
            .and_then(|m| m.build(body))
            .unwrap()
    }

    #[test]
    fn only_the_service_itself_is_heard() {
        let practised = |sender, path| signal(sender, path, "Practised", &(7u32, "approved"));
        let hear = |message: &Message| heard(message, NAME, PATH, Some(":1.5"));
        assert_eq!(hear(&practised(":1.5", PATH)), Some(Heard::Signal));
        assert_eq!(hear(&practised(":1.6", PATH)), None, "another program");
        assert_eq!(hear(&practised(":1.5", "/elsewhere")), None);
        // Nobody has the name: then nobody speaks for it.
        assert_eq!(heard(&practised(":1.5", PATH), NAME, PATH, None), None);
        let unsigned = Message::signal(PATH, NAME, "Practised")
            .and_then(|m| m.build(&()))
            .unwrap();
        assert_eq!(hear(&unsigned), None);
        let rule = signals_of(NAME, PATH).unwrap().to_string();
        assert!(rule.contains("sender='ai.skyarch.Agent1'"), "{rule}");
    }

    #[test]
    fn the_name_changes_hands_only_by_the_buss_word() {
        let change = |sender, name: &str, now: &str| {
            let body = (name, ":1.5", now);
            signal(sender, "/org/freedesktop/DBus", "NameOwnerChanged", &body)
        };
        let hear = |message: &Message| heard(message, NAME, PATH, Some(":1.5"));
        let bus = "org.freedesktop.DBus";
        let owner = |now: Option<&str>| Some(Heard::Owner(now.map(str::to_owned)));
        assert_eq!(hear(&change(bus, NAME, ":1.9")), owner(Some(":1.9")));
        assert_eq!(hear(&change(bus, NAME, "")), owner(None));
        assert_eq!(hear(&change(bus, "ai.skyarch.Other", ":1.9")), None);
        assert_eq!(hear(&change(":1.6", NAME, ":1.6")), None);
        // One that can't be read is passed over.
        let broken = signal(bus, "/org/freedesktop/DBus", "NameOwnerChanged", &7u32);
        assert_eq!(hear(&broken), None);
    }
}
