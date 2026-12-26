//! What the service asks of the rest of the system: polkit, who a caller is, and logind.

use std::collections::HashMap;
use std::fmt::Debug;
use std::os::fd::OwnedFd;

use zbus::blocking::{Connection, Proxy, fdo::DBusProxy};
use zbus::names::BusName;
use zbus::zvariant::{self, Value};

/// The actions that polkit's policy file for this service has.
pub mod action {
    /// To find out what a job comes to: anybody who sits at the computer.
    pub const PLAN: &str = "ai.skyarch.packages.plan";
    /// To install packages: an administrator, by password.
    pub const INSTALL: &str = "ai.skyarch.packages.install";
    /// To upgrade the system: the same.
    pub const UPGRADE: &str = "ai.skyarch.packages.upgrade";
    /// To remove packages: the same.
    pub const REMOVE: &str = "ai.skyarch.packages.remove";
}

/// Tells who may do what.
pub trait System: Debug + Send + Sync {
    /// Whether the program `caller` may do `action`. With a message, the person is asked for a
    /// password where one is wanted, and shown the message; `id` names that for
    /// [`System::withdraw`].
    fn allows(
        &self,
        caller: &str,
        action: &str,
        asking: Option<Asking<'_>>,
    ) -> Result<bool, String>;

    /// Takes a question to the person back.
    fn withdraw(&self, id: &str);

    /// The user a program runs as.
    fn user(&self, caller: &str) -> Result<u32, String>;

    /// Keeps the computer from being turned off or put to sleep while what this returns is kept.
    fn stay_awake(&self, why: &str) -> Option<OwnedFd>;
}

/// A question to the person.
#[derive(Debug, Clone, Copy)]
pub struct Asking<'a> {
    pub id: &'a str,
    pub message: &'a str,
}

/// The system itself, over its bus.
#[derive(Debug, Clone)]
pub struct Bus(pub Connection);

/// polkit's subject: its kind and what is known of it.
type Subject<'a> = (&'a str, HashMap<&'a str, Value<'a>>);

/// Lets polkit ask the person.
const ALLOW_INTERACTION: u32 = 1;

impl Bus {
    fn authority(&self) -> zbus::Result<Proxy<'_>> {
        Proxy::new(
            &self.0,
            "org.freedesktop.PolicyKit1",
            "/org/freedesktop/PolicyKit1/Authority",
            "org.freedesktop.PolicyKit1.Authority",
        )
    }
}

impl System for Bus {
    fn allows(
        &self,
        caller: &str,
        action: &str,
        asking: Option<Asking<'_>>,
    ) -> Result<bool, String> {
        let subject: Subject<'_> = (
            "system-bus-name",
            HashMap::from([("name", Value::from(caller))]),
        );
        let mut details = HashMap::new();
        let message;
        if let Some(asking) = asking {
            // polkit fills in what stands behind a dollar sign.
            message = asking.message.replace('$', "");
            details.insert("polkit.message", message.as_str());
        }
        let flags = if asking.is_some() {
            ALLOW_INTERACTION
        } else {
            0
        };
        let id = asking.map_or("", |asking| asking.id);
        let answer: zbus::Result<(bool, bool, HashMap<String, String>)> =
            self.authority().and_then(|polkit| {
                polkit.call("CheckAuthorization", &(subject, action, details, flags, id))
            });
        match answer {
            Ok((allowed, _, _)) => Ok(allowed),
            Err(zbus::Error::MethodError(name, _, _))
                if name.as_str() == "org.freedesktop.PolicyKit1.Error.Cancelled" =>
            {
                Ok(false)
            }
            Err(e) => Err(format!("polkit doesn't answer: {e}")),
        }
    }

    fn withdraw(&self, id: &str) {
        let withdrawn: zbus::Result<()> = self
            .authority()
            .and_then(|polkit| polkit.call("CancelCheckAuthorization", &(id,)));
        // It may have been answered just now.
        if let Err(e) = withdrawn {
            eprintln!("skyarch-pkgd: a question can't be taken back: {e}");
        }
    }

    fn user(&self, caller: &str) -> Result<u32, String> {
        let name = BusName::try_from(caller).map_err(|e| e.to_string())?;
        DBusProxy::new(&self.0)
            .and_then(|bus| Ok(bus.get_connection_unix_user(name)?))
            .map_err(|e| format!("whose program asks can't be found out: {e}"))
    }

    fn stay_awake(&self, why: &str) -> Option<OwnedFd> {
        let held: zbus::Result<zvariant::OwnedFd> = Proxy::new(
            &self.0,
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
        )
        .and_then(|logind| logind.call("Inhibit", &("shutdown:sleep", "skyarch", why, "block")));
        match held {
            Ok(fd) => Some(fd.into()),
            Err(e) => {
                eprintln!("skyarch-pkgd: the computer may be turned off meanwhile: {e}");
                None
            }
        }
    }
}
