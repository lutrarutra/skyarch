//! The other end of the service: how skyarch's daemon has packages installed.

use std::fmt;
use std::pin::pin;
use std::time::Duration;

use async_io::Timer;
use futures_lite::{StreamExt, future};
use zbus::Proxy;
use zbus::blocking::Connection;

use crate::desk::Answer;
use crate::job::Event;
use crate::service::{INTERFACE, NAME, PATH};

/// How often it is looked whether the person stopped it.
const LOOK: Duration = Duration::from_millis(100);

/// What is asked of the service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wish {
    /// What installing these comes to, and the upgrade that belongs to it.
    Install(Vec<String>),
    /// What upgrading the system comes to.
    Upgrade,
    /// What removing these comes to, with what only they needed.
    Remove(Vec<String>),
    /// To carry out the plan with this ID.
    Apply(String),
}

/// Why nothing came of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// The person didn't give the password, or polkit's rules don't allow it.
    NotAllowed(String),
    /// Another job is being done, or the service is about to start anew after one.
    Busy(String),
    /// Anything else.
    Failed(String),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refused::NotAllowed(why) | Refused::Busy(why) | Refused::Failed(why) => {
                f.write_str(why)
            }
        }
    }
}

/// Has the service do something, or stands for that in a test.
pub trait Packages: fmt::Debug + Send + Sync {
    /// Does it, telling `news` how far it is. If `stopped` says so, the job is given up as far as
    /// it can be: what came of it is in the answer either way.
    fn ask(
        &self,
        wish: &Wish,
        news: &mut dyn FnMut(&Event),
        stopped: &dyn Fn() -> bool,
    ) -> Result<Answer, Refused>;
}

/// The service, on a connection of its own: a plan is the connection's that asked for it.
#[derive(Debug, Clone)]
pub struct Service {
    pub(crate) bus: Connection,
}

impl Service {
    /// The one of this computer, where there is one. It isn't started for that.
    pub fn find() -> Option<Service> {
        let bus = Connection::system().ok()?;
        let dbus = zbus::blocking::fdo::DBusProxy::new(&bus).ok()?;
        let names = dbus.list_activatable_names().ok()?;
        names
            .iter()
            .any(|name| name.as_str() == NAME)
            .then_some(Service { bus })
    }
}

/// What happens next while the service works.
enum Next {
    News(Option<zbus::Message>),
    Answer(zbus::Result<String>),
    Look,
}

impl Packages for Service {
    fn ask(
        &self,
        wish: &Wish,
        news: &mut dyn FnMut(&Event),
        stopped: &dyn Fn() -> bool,
    ) -> Result<Answer, Refused> {
        let answer = future::block_on(async {
            let proxy = Proxy::new(self.bus.inner(), NAME, PATH, INTERFACE).await?;
            let mut progress = proxy.receive_signal("Progress").await?;
            let mut call = pin!(async {
                match wish {
                    Wish::Install(names) => proxy.call("PlanInstall", &(names,)).await,
                    Wish::Upgrade => proxy.call("PlanUpgrade", &()).await,
                    Wish::Remove(names) => proxy.call("PlanRemove", &(names,)).await,
                    Wish::Apply(id) => proxy.call("Apply", &(id,)).await,
                }
            });
            let mut tell = |signal: &zbus::Message| {
                let event = signal.body().deserialize::<String>().ok();
                let event = event.and_then(|json| serde_json::from_str(&json).ok());
                if let Some(event) = event {
                    news(&event);
                }
            };
            let mut cancelled = false;
            loop {
                if !cancelled && stopped() {
                    cancelled = true;
                    // Whether there was still something to give up, the answer says.
                    let _: zbus::Result<bool> = proxy.call("Cancel", &()).await;
                }
                // What was told before the answer is heard before it.
                let told = async { Next::News(progress.next().await) };
                let answered = async { Next::Answer(call.as_mut().await) };
                let look = async {
                    Timer::after(LOOK).await;
                    Next::Look
                };
                match future::or(told, future::or(answered, look)).await {
                    Next::News(Some(signal)) => tell(&signal),
                    Next::News(None) => {
                        return Err(zbus::Error::Failure("the system bus went away".into()));
                    }
                    Next::Answer(answer) => {
                        // Both may have come since the news was looked for.
                        while let Some(Some(signal)) = future::poll_once(progress.next()).await {
                            tell(&signal);
                        }
                        return answer;
                    }
                    Next::Look => {}
                }
            }
        });
        let answer = answer.map_err(|e| match e {
            zbus::Error::MethodError(name, Some(why), _) if name.ends_with(".NotAllowed") => {
                Refused::NotAllowed(why)
            }
            zbus::Error::MethodError(name, Some(why), _) if name.ends_with(".Busy") => {
                Refused::Busy(why)
            }
            zbus::Error::MethodError(_, Some(why), _) => Refused::Failed(why),
            e => Refused::Failed(format!("the service for packages doesn't answer: {e}")),
        })?;
        serde_json::from_str(&answer).map_err(|e| {
            Refused::Failed(format!("the service for packages answered nonsense: {e}"))
        })
    }
}
