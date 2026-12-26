//! The daemon's runs, and the requests of each. The shell goes on when the daemon is started again,
//! and its chats with it, so a request's number alone doesn't say which request it is: an older
//! daemon counts from 1 each time. Beside the number goes the run's address on the bus, which the
//! bus itself writes on every message and never gives twice. It is also where what is meant for
//! that run goes ([`Run::call`]), so an answer to one can't reach the next.

use std::sync::{Mutex, MutexGuard};

use serde::Serialize;
use zbus::Message;
use zbus::blocking::Connection;
use zbus::blocking::fdo::DBusProxy;
use zbus::message::Type;
use zbus::zvariant::DynamicType;

use crate::watch::{AGENT_NAME, AGENT_PATH, MESSAGES_INTERFACE, MESSAGES_PATH};

/// One run of the daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Run(usize);

/// A request or an approval of a run, by the number the run gave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Id {
    pub run: Run,
    pub number: u32,
}

/// The runs seen, each by its bus (the ID a bus has for as long as it runs) and its address there.
/// A [`Run`] is a place in this list.
static SEEN: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

fn seen() -> MutexGuard<'static, Vec<(String, String)>> {
    SEEN.lock().unwrap_or_else(|e| e.into_inner())
}

impl Run {
    /// The run at `address` (`:1.42`) of `bus`.
    pub fn at(bus: &str, address: &str) -> Run {
        let mut seen = seen();
        let known = seen.iter().position(|(b, a)| b == bus && a == address);
        Run(known.unwrap_or_else(|| {
            seen.push((bus.to_owned(), address.to_owned()));
            seen.len() - 1
        }))
    }

    /// The run that sent `message`, which came over `connection`.
    pub fn of(message: &Message, connection: &Connection) -> Option<Run> {
        let header = message.header();
        Some(Run::at(connection.server_guid(), header.sender()?.as_str()))
    }

    /// The run there is now, if any, and its address.
    pub fn now(connection: &Connection) -> Option<(Run, String)> {
        let bus = DBusProxy::new(connection).ok()?;
        let address = bus.get_name_owner(AGENT_NAME.try_into().ok()?).ok()?;
        let address = address.to_string();
        Some((Run::at(connection.server_guid(), &address), address))
    }

    pub fn id(self, number: u32) -> Id {
        Id { run: self, number }
    }

    /// Calls `method` of this run's object: an error once it is gone, whoever has its name by then.
    pub fn call<B: Serialize + DynamicType>(
        self,
        connection: &Connection,
        method: &str,
        body: &B,
    ) -> zbus::Result<Message> {
        self.call_at(connection, (AGENT_PATH, AGENT_NAME), method, body)
    }

    /// The same of another object of this run, at a path, by one of its interfaces.
    pub fn call_at<B: Serialize + DynamicType>(
        self,
        connection: &Connection,
        (path, interface): (&str, &str),
        method: &str,
        body: &B,
    ) -> zbus::Result<Message> {
        let (bus, address) = seen()[self.0].clone();
        if connection.server_guid() != bus {
            return Err(zbus::Error::Failure("its bus is gone".into()));
        }
        connection.call_method(Some(address.as_str()), path, Some(interface), method, body)
    }
}

/// What a message is to somebody who follows the daemon's requests.
#[derive(Debug, PartialEq, Eq)]
pub enum Heard {
    /// A signal of this run's object.
    Signal(Run),
    /// This run is gone: nothing more comes of it.
    Gone(Run),
}

/// The daemon's coming and going, as the bus tells it, and its signals in between: in the order they
/// happened, as they come over one connection.
#[derive(Debug)]
pub struct Follower {
    bus: String,
    /// The address of the run there is.
    owner: Option<String>,
}

impl Follower {
    pub fn new(bus: &str, owner: Option<String>) -> Follower {
        Follower {
            bus: bus.to_owned(),
            owner,
        }
    }

    /// The run there is.
    pub fn run(&self) -> Option<Run> {
        self.owner.as_ref().map(|at| Run::at(&self.bus, at))
    }

    /// Tells what `message` is; None when it says nothing of the daemon, or somebody else sent it.
    pub fn hear(&mut self, message: &Message) -> Option<Heard> {
        let followed = [
            (AGENT_PATH, AGENT_NAME),
            (MESSAGES_PATH, MESSAGES_INTERFACE),
        ];
        self.hear_from(message, |path, of| followed.contains(&(path, of)))
    }

    /// The same for the run's object at `path`, and any of its interfaces: also that its properties
    /// changed.
    pub fn hear_at(&mut self, message: &Message, path: &str) -> Option<Heard> {
        self.hear_from(message, |from, _| from == path)
    }

    /// The same for the objects and interfaces that `from` says so of.
    fn hear_from(&mut self, message: &Message, from: impl Fn(&str, &str) -> bool) -> Option<Heard> {
        let header = message.header();
        if header.message_type() != Type::Signal {
            return None;
        }
        let sender = header.sender()?.as_str();
        if sender == "org.freedesktop.DBus" {
            let is = header.member().is_some_and(|m| m == "NameOwnerChanged");
            let (name, old, new): (String, String, String) =
                message.body().deserialize().ok().filter(|_| is)?;
            if name != AGENT_NAME {
                return None;
            }
            self.owner = Some(new).filter(|new| !new.is_empty());
            return (!old.is_empty()).then(|| Heard::Gone(Run::at(&self.bus, &old)));
        }
        let its = self.owner.as_deref() == Some(sender)
            && header
                .path()
                .zip(header.interface())
                .is_some_and(|(path, of)| from(path, of));
        its.then(|| Heard::Signal(Run::at(&self.bus, sender)))
    }
}

/// Numbers for tests, of one run or of a later one.
#[cfg(test)]
pub fn nth(number: u32) -> Id {
    Run::at("test", ":1.1").id(number)
}
#[cfg(test)]
pub fn later(number: u32) -> Id {
    Run::at("test", ":1.2").id(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signal<B: Serialize + DynamicType>(
        sender: &str,
        path: &str,
        name: &str,
        body: &B,
    ) -> Message {
        let interface = if path == AGENT_PATH {
            AGENT_NAME
        } else {
            "org.freedesktop.DBus"
        };
        Message::signal(path, interface, name)
            .and_then(|m| m.sender(sender))
            .and_then(|m| m.build(body))
            .unwrap()
    }

    fn owner(name: &str, old: &str, new: &str) -> Message {
        let bus = ("org.freedesktop.DBus", "/org/freedesktop/DBus");
        signal(bus.0, bus.1, "NameOwnerChanged", &(name, old, new))
    }

    #[test]
    fn each_run_is_known_by_its_address() {
        let started = |sender| signal(sender, AGENT_PATH, "Started", &(1u32, "hi", "bus"));
        let mut follower = Follower::new("bus", Some(":1.5".into()));
        let first = Run::at("bus", ":1.5");
        assert_eq!(follower.hear(&started(":1.5")), Some(Heard::Signal(first)));
        assert_eq!(follower.hear(&started(":1.6")), None, "another program");
        assert_eq!(follower.hear(&owner("ai.skyarch.Other", ":1.5", "")), None);
        let gone = follower.hear(&owner(AGENT_NAME, ":1.5", ""));
        assert_eq!(gone, Some(Heard::Gone(first)));
        assert_eq!(follower.hear(&started(":1.5")), None, "gone");
        assert_eq!(follower.hear(&owner(AGENT_NAME, "", ":1.9")), None);
        let second = Run::at("bus", ":1.9");
        assert_eq!(follower.hear(&started(":1.9")), Some(Heard::Signal(second)));
        // The same number of either is two requests, and so is that of the same address on another bus.
        assert_ne!(first.id(1), second.id(1));
        assert_ne!(first.id(1), Run::at("another", ":1.5").id(1));
        assert_eq!(first.id(1), Run::at("bus", ":1.5").id(1));
        // Only the bus says who has the name.
        let made_up = (AGENT_NAME, ":1.9", ":1.6");
        let made_up = signal(
            ":1.6",
            "/org/freedesktop/DBus",
            "NameOwnerChanged",
            &made_up,
        );
        assert_eq!(follower.hear(&made_up), None);
    }
}
