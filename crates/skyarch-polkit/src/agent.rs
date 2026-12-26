//! The object polkit calls, on the system bus.
//!
//! polkit takes one agent for each session. This one is registered while its connection lasts, and
//! again whenever polkit starts anew. Its calls are taken from the owner of polkit's name only: the
//! bus lets nobody else call it, and should that ever be otherwise, a program could show the person
//! a request that polkit doesn't have.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use async_channel::Sender;
use zbus::message::Header;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::{blocking, fdo};

use crate::Request;
use crate::request::Identities;

const PATH: &str = "/org/freedesktop/PolicyKit1/AuthenticationAgent";
const POLKIT: &str = "org.freedesktop.PolicyKit1";
/// How soon it is tried again to be the session's agent, after that failed.
const AGAIN: Duration = Duration::from_secs(30);
/// How many withdrawals are kept for requests that haven't come: each is handled on its own, so
/// one can overtake its request.
const EARLY: usize = 16;

/// What comes from polkit.
#[derive(Debug)]
pub enum News {
    Asked(Box<Ask>),
    /// polkit no longer asks the one with this ID.
    Withdrawn(u64),
    /// polkit ended: nothing it asked waits any more.
    Gone,
}

/// A request that waits for an answer. Dropped without one, polkit is told that it was dismissed.
#[derive(Debug)]
pub struct Ask {
    pub(crate) id: u64,
    pub(crate) request: Request,
    pub(crate) reply: Sender<Reply>,
}

impl Ask {
    pub(crate) fn reply(self, reply: Reply) {
        // Full or closed: polkit isn't waiting any more.
        let _ = self.reply.try_send(reply);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reply {
    /// The helper has told polkit so.
    Authenticated,
    Failed,
    Dismissed,
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.PolicyKit1.Error")]
enum Error {
    #[zbus(error)]
    ZBus(zbus::Error),
    Failed(String),
    Cancelled(String),
    NotAuthorized(String),
}

/// Has the session's requests come to `news`, on a thread of its own, for as long as somebody
/// takes them.
pub fn start(news: Sender<News>) {
    let started = thread::Builder::new()
        .name("polkit agent".into())
        .spawn(move || {
            let mut said = String::new();
            while !news.is_closed() {
                let Err(e) = serve(&news);
                // The same trouble is told once, however often it is tried.
                let e = e.to_string();
                if e != said {
                    eprintln!("skyarch: programs can't ask for the password for now: {e}");
                    said = e;
                }
                thread::sleep(AGAIN);
            }
        });
    if let Err(e) = started {
        eprintln!("skyarch: programs can't ask for the password: {e}");
    }
}

/// Is the session's agent until the connection ends.
fn serve(news: &Sender<News>) -> zbus::Result<std::convert::Infallible> {
    let agent = Agent {
        news: news.clone(),
        asked: Arc::default(),
        anyone: false,
    };
    let bus = blocking::connection::Builder::system()?
        .serve_at(PATH, agent)?
        .build()?;
    let dbus = blocking::fdo::DBusProxy::new(&bus)?;
    let mut changes = dbus.receive_name_owner_changed_with_args(&[(0, POLKIT)])?;
    let session = session(&bus)?;
    let mut with = Some(register(&bus, &session)?);
    loop {
        let change = changes
            .next()
            .ok_or_else(|| zbus::Error::Failure("the system bus went away".into()))?;
        let args = change.args()?;
        let [old, new] =
            [args.old_owner(), args.new_owner()].map(|o| o.as_ref().map(|o| o.as_str()));
        let (gone, comes) = changed(with.as_deref(), old, new);
        if gone {
            // What it asked, no one waits for.
            let _ = news.try_send(News::Gone);
            with = None;
        }
        if comes {
            with = Some(register(&bus, &session)?);
        }
    }
}

/// What a change of polkit's owner from `old` to `new` means to the agent registered `with` one:
/// whether that one is gone, and whether there is one to register with. The one it is registered
/// with may be news still: registering starts polkit where it doesn't run yet, as after the login,
/// and a second time would be refused.
fn changed(with: Option<&str>, old: Option<&str>, new: Option<&str>) -> (bool, bool) {
    let gone = with.is_some() && with == old;
    (gone, new.is_some() && (gone || with.is_none()))
}

/// The graphical session of this user, as polkit finds it for a program that systemd started for
/// the user: such a program is in no session itself.
fn session(bus: &blocking::Connection) -> zbus::Result<String> {
    let user = blocking::Proxy::new(
        bus,
        "org.freedesktop.login1",
        "/org/freedesktop/login1/user/self",
        "org.freedesktop.login1.User",
    )?;
    let (id, _): (String, OwnedObjectPath) = user.get_property("Display")?;
    if id.is_empty() {
        return Err(zbus::Error::Failure("there is no graphical session".into()));
    }
    Ok(id)
}

/// Gives the name on the bus of the polkit it is registered with.
fn register(bus: &blocking::Connection, session: &str) -> zbus::Result<String> {
    let authority = blocking::Proxy::new(
        bus,
        POLKIT,
        "/org/freedesktop/PolicyKit1/Authority",
        "org.freedesktop.PolicyKit1.Authority",
    )?;
    let subject = (
        "unix-session",
        HashMap::from([("session-id", Value::from(session))]),
    );
    let done = authority.call_method("RegisterAuthenticationAgent", &(subject, locale(), PATH))?;
    let header = done.header();
    let polkit = header.sender().ok_or(zbus::Error::MissingField)?;
    Ok(polkit.to_string())
}

/// The language polkit's messages are wanted in.
fn locale() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
        .unwrap_or_else(|| "C.UTF-8".into())
}

/// The requests by their cookies.
#[derive(Debug, Default)]
struct Asked {
    next: u64,
    ids: HashMap<String, u64>,
    early: VecDeque<String>,
}

#[derive(Debug)]
struct Agent {
    news: Sender<News>,
    asked: Arc<Mutex<Asked>>,
    /// Takes calls from anyone, as from the peer that stands in for polkit in a test.
    anyone: bool,
}

/// A request that polkit waits for: forgotten when the call ends, however it does.
struct Waits {
    asked: Arc<Mutex<Asked>>,
    cookie: String,
}

impl Drop for Waits {
    fn drop(&mut self) {
        lock(&self.asked).ids.remove(&self.cookie);
    }
}

fn lock(asked: &Mutex<Asked>) -> MutexGuard<'_, Asked> {
    asked.lock().unwrap_or_else(|e| e.into_inner())
}

impl Agent {
    /// Refuses a caller that isn't polkit.
    async fn check_sender(&self, header: &Header<'_>, bus: &zbus::Connection) -> Result<(), Error> {
        if self.anyone {
            return Ok(());
        }
        let owner = fdo::DBusProxy::new(bus)
            .await?
            .get_name_owner(POLKIT.try_into().map_err(zbus::Error::from)?)
            .await
            .map_err(zbus::Error::from)?;
        if header.sender().is_some_and(|sender| *sender == *owner) {
            Ok(())
        } else {
            Err(Error::NotAuthorized("only polkit asks here".into()))
        }
    }

    /// The ID of the request that `cookie` names, from now on; `None` when it is withdrawn already.
    fn begin(&self, cookie: &str) -> Result<Option<(u64, Waits)>, Error> {
        let mut asked = lock(&self.asked);
        if let Some(at) = asked.early.iter().position(|early| early == cookie) {
            asked.early.remove(at);
            return Ok(None);
        }
        if asked.ids.contains_key(cookie) {
            return Err(Error::Failed("that is being asked already".into()));
        }
        asked.next += 1;
        let id = asked.next;
        asked.ids.insert(cookie.to_owned(), id);
        let waits = Waits {
            asked: self.asked.clone(),
            cookie: cookie.to_owned(),
        };
        Ok(Some((id, waits)))
    }
}

#[zbus::interface(name = "org.freedesktop.PolicyKit1.AuthenticationAgent")]
impl Agent {
    #[allow(clippy::too_many_arguments)] // polkit's.
    async fn begin_authentication(
        &self,
        action_id: &str,
        message: &str,
        _icon_name: &str,
        details: HashMap<String, String>,
        cookie: &str,
        identities: Vec<(String, HashMap<String, OwnedValue>)>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> Result<(), Error> {
        let dismissed = || Err(Error::Cancelled("the request was dismissed".into()));
        self.check_sender(&header, bus).await?;
        let identities: Identities = identities;
        let Some(request) = Request::new(action_id, message, &details, cookie, &identities) else {
            return Err(Error::Failed(
                "it asks for nobody whose password can be asked for".into(),
            ));
        };
        let Some((id, _waits)) = self.begin(cookie)? else {
            return dismissed();
        };
        let (reply, answered) = async_channel::bounded(1);
        let ask = Ask { id, request, reply };
        if self.news.try_send(News::Asked(Box::new(ask))).is_err() {
            return Err(Error::Failed("nobody can be asked".into()));
        }
        match answered.recv().await {
            Ok(Reply::Authenticated) => Ok(()),
            Ok(Reply::Failed) => Err(Error::Failed("the password was wrong".into())),
            Ok(Reply::Dismissed) | Err(_) => dismissed(),
        }
    }

    async fn cancel_authentication(
        &self,
        cookie: &str,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> Result<(), Error> {
        self.check_sender(&header, bus).await?;
        let mut asked = lock(&self.asked);
        if let Some(id) = asked.ids.get(cookie) {
            let _ = self.news.try_send(News::Withdrawn(*id));
        } else {
            if asked.early.len() == EARLY {
                asked.early.pop_front();
            }
            asked.early.push_back(cookie.to_owned());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;

    use async_channel::Receiver;

    use super::*;
    use crate::request::tests::{my_uid, user};

    /// The agent at one end, and what stands in for polkit at the other.
    fn connected() -> (
        blocking::Connection,
        blocking::Connection,
        Receiver<News>,
        Arc<Mutex<Asked>>,
    ) {
        let (news, comes) = async_channel::unbounded();
        let asked: Arc<Mutex<Asked>> = Arc::default();
        let agent = Agent {
            news,
            asked: asked.clone(),
            anyone: true,
        };
        let (ours, theirs) = UnixStream::pair().unwrap();
        let guid = zbus::Guid::generate();
        let served = thread::spawn(move || {
            blocking::connection::Builder::async_io_unix_stream(ours)
                .server(guid)
                .unwrap()
                .p2p()
                .serve_at(PATH, agent)
                .unwrap()
                .build()
                .unwrap()
        });
        let polkit = blocking::connection::Builder::async_io_unix_stream(theirs)
            .p2p()
            .build()
            .unwrap();
        (served.join().unwrap(), polkit, comes, asked)
    }

    fn call(polkit: &blocking::Connection, method: &str, cookie: &str) -> zbus::Result<()> {
        let interface = Some("org.freedesktop.PolicyKit1.AuthenticationAgent");
        let done = if method == "BeginAuthentication" {
            let details = HashMap::from([("polkit.subject-pid", std::process::id().to_string())]);
            let body = (
                "ai.skyarch.test",
                "Install a package",
                "",
                details,
                cookie,
                vec![user(my_uid())],
            );
            polkit.call_method(None::<&str>, PATH, interface, method, &body)
        } else {
            polkit.call_method(None::<&str>, PATH, interface, method, &(cookie,))
        };
        done.map(drop)
    }

    fn error_name(called: zbus::Result<()>) -> String {
        match called {
            Err(zbus::Error::MethodError(name, ..)) => name.to_string(),
            other => panic!("{other:?}"),
        }
    }

    fn asks(
        polkit: &blocking::Connection,
        cookie: &'static str,
    ) -> thread::JoinHandle<zbus::Result<()>> {
        let polkit = polkit.clone();
        thread::spawn(move || call(&polkit, "BeginAuthentication", cookie))
    }

    #[test]
    fn it_registers_once_with_each_polkit() {
        // Registering started it, and the news of that comes after.
        assert_eq!(changed(Some(":1.5"), None, Some(":1.5")), (false, false));
        // It ended, and a new one came.
        assert_eq!(changed(Some(":1.5"), Some(":1.5"), None), (true, false));
        assert_eq!(changed(None, None, Some(":1.9")), (false, true));
        // Both in one.
        assert_eq!(
            changed(Some(":1.5"), Some(":1.5"), Some(":1.9")),
            (true, true)
        );
        // What one before the one it is registered with did.
        assert_eq!(changed(Some(":1.9"), None, Some(":1.5")), (false, false));
        assert_eq!(changed(Some(":1.9"), Some(":1.5"), None), (false, false));
    }

    #[test]
    fn polkit_hears_how_it_went() {
        let (_agent, polkit, comes, asked) = connected();
        for (reply, error) in [
            (Some(Reply::Authenticated), None),
            (Some(Reply::Failed), Some("Failed")),
            (Some(Reply::Dismissed), Some("Cancelled")),
            (None, Some("Cancelled")),
        ] {
            let called = asks(&polkit, "7-abc");
            let Ok(News::Asked(ask)) = comes.recv_blocking() else {
                panic!("no request")
            };
            assert_eq!(ask.request.action, "ai.skyarch.test");
            assert_eq!(ask.request.cookie, "7-abc");
            assert!(ask.request.person.me && ask.request.asker.is_some());
            match reply {
                Some(reply) => ask.reply(reply),
                None => drop(ask),
            }
            let called = called.join().unwrap();
            match error {
                None => called.unwrap(),
                Some(error) => assert_eq!(
                    error_name(called),
                    format!("org.freedesktop.PolicyKit1.Error.{error}")
                ),
            }
            assert!(lock(&asked).ids.is_empty());
        }
    }

    #[test]
    fn a_withdrawal_names_the_request_even_when_it_comes_first() {
        let (_agent, polkit, comes, asked) = connected();
        let called = asks(&polkit, "one");
        let Ok(News::Asked(ask)) = comes.recv_blocking() else {
            panic!("no request")
        };
        assert_eq!(
            error_name(call(&polkit, "BeginAuthentication", "one")),
            "org.freedesktop.PolicyKit1.Error.Failed",
            "the same one twice"
        );
        call(&polkit, "CancelAuthentication", "one").unwrap();
        assert!(matches!(comes.recv_blocking(), Ok(News::Withdrawn(id)) if id == ask.id));
        drop(ask);
        assert!(called.join().unwrap().is_err());

        call(&polkit, "CancelAuthentication", "two").unwrap();
        assert_eq!(
            error_name(call(&polkit, "BeginAuthentication", "two")),
            "org.freedesktop.PolicyKit1.Error.Cancelled"
        );
        assert!(comes.is_empty());
        for n in 0..100 {
            call(&polkit, "CancelAuthentication", &format!("c{n}")).unwrap();
        }
        assert_eq!(lock(&asked).early.len(), EARLY);
    }

    #[test]
    fn who_isnt_polkit_is_refused() {
        let (news, comes) = async_channel::unbounded();
        let agent = Agent {
            news,
            asked: Arc::default(),
            anyone: false,
        };
        let (ours, theirs) = UnixStream::pair().unwrap();
        let guid = zbus::Guid::generate();
        let served = thread::spawn(move || {
            blocking::connection::Builder::async_io_unix_stream(ours)
                .server(guid)
                .unwrap()
                .p2p()
                .serve_at(PATH, agent)
                .unwrap()
                .method_timeout(Duration::from_millis(200))
                .build()
                .unwrap()
        });
        let caller = blocking::connection::Builder::async_io_unix_stream(theirs)
            .p2p()
            .build()
            .unwrap();
        let _agent = served.join().unwrap();
        // No bus says that the caller is polkit.
        assert!(call(&caller, "BeginAuthentication", "x").is_err());
        assert!(comes.is_empty());
    }
}
