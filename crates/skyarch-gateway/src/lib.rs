//! The way from an agent to a model that the person has a key for.
//!
//! An agent that is to use such a model gets this address and a token made up for one process of its. The
//! request goes on, byte for byte, to the one service the token is for, with the person's key in the
//! token's place; the answer comes back as it is. Nothing is translated, and nobody pretends to be anybody
//! (docs/reports/shared-models.md says what the makers' terms have to do with it).
//!
//! It is a process of its own (`skyarchd --gateway`), which only knows the keys of the agents that run now.
//! It reads what anybody on this computer sends to a port, which the daemon, who may do anything on the
//! desktop, had better not; its memory is in no core dump and can't be read by the user's other programs;
//! and it ends with the daemon, as its standard input does.
//!
//! - It listens on 127.0.0.1 alone, at a port the system picks.
//! - Orders come as lines of JSON on its standard input ([`Order`]), so a key is never an argument or a
//!   variable; what it has to tell goes to its standard output ([`Told`]).
//! - A token is for one process and those it starts, one service and one model, and what asking a model
//!   takes: no files, no lists, no accounts. Web pages are refused whatever they have.
//! - After so many requests it holds the next one and tells the daemon, which asks the person.
//! - When the service refuses the key it says so and asks no more, however often the agent tries.
//! - No request, answer, key or token is ever logged.

mod http;
mod process;
mod upstream;

use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;

use http::{Bad, Request};
use upstream::Outcome;
pub use upstream::Roots;

/// The argument that has `skyarchd` be this.
pub const ARGUMENT: &str = "--gateway";

/// The most connections at once.
const CONNECTIONS: usize = 64;
/// How long a process may take to be named after its token was.
const BOUND_WITHIN: Duration = Duration::from_secs(5);
/// How often a request that is held looks whether its agent still waits.
const LOOK: Duration = Duration::from_millis(300);

/// How a model is asked, and so where.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Speaks {
    Messages,
    Responses,
    Chat,
    Gemini,
}

/// The header a service takes its key in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum KeyIn {
    /// `Authorization: Bearer …`
    Bearer,
    XApiKey,
    XGoogApiKey,
}

/// What a token is for.
#[derive(Clone, Serialize, Deserialize)]
pub struct Grant {
    pub token: String,
    /// The person's key. None: the server takes none.
    pub key: Option<String>,
    pub key_in: KeyIn,
    /// The service's address; what the agent asks for comes after it.
    pub url: String,
    /// It has no `/v1` of its own: what the agent asks for goes there without.
    #[serde(default)]
    pub bare: bool,
    pub speaks: Speaks,
    pub model: String,
    /// How many requests until the person is asked.
    pub requests: u32,
}

impl std::fmt::Debug for Grant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Grant")
            .field("url", &self.url)
            .field("speaks", &self.speaks)
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

/// What the daemon says. A grant is named by a number, not by its token.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    Allow {
        id: u32,
        grant: Grant,
    },
    /// The process it is for, once it has started. Until then its requests wait.
    Bind {
        id: u32,
        pid: u32,
    },
    /// So many requests from now on.
    More {
        id: u32,
        requests: u32,
    },
    /// The person said no: what waits is refused, and all that comes.
    NoMore {
        id: u32,
    },
    /// Its process has ended.
    End {
        id: u32,
    },
}

/// What the daemon is told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Told {
    /// Where it listens.
    Port(u16),
    /// The grant is known here: a request with its token is no longer refused as nobody's.
    Allowed { id: u32 },
    /// The requests are used up, and the agent waits for the next one's answer.
    UsedUp { id: u32 },
    /// The service refused the key.
    KeyRefused { id: u32 },
    /// The service answered a request: it can be asked this way. Once a grant.
    Spoken { id: u32 },
    /// The service has no such address: it can't be asked this way. Once a grant.
    NotSpoken { id: u32 },
}

/// A grant, and what became of it.
#[derive(Debug)]
struct Given {
    grant: Grant,
    pid: Option<u32>,
    left: u32,
    /// Whether the daemon was told that they are used up.
    asked: bool,
    /// Whether the daemon was told if the service can be asked this way.
    heard: bool,
    over: Option<Over>,
}

/// Why a grant is of no more use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Over {
    KeyRefused,
    NoMore,
}

type Tell = Box<dyn Fn(Told) + Send + Sync>;

/// What the connections share.
struct Gate {
    given: Mutex<HashMap<u32, Given>>,
    /// Something in it changed.
    changed: Condvar,
    port: u16,
    roots: Roots,
    tell: Tell,
    open: AtomicUsize,
}

/// The program `skyarchd --gateway`: serves until its standard input ends.
pub fn program() -> io::Result<()> {
    serve(Roots::system().map_err(io::Error::other)?)
}

/// The same, trusting `roots`.
pub fn serve(roots: Roots) -> io::Result<()> {
    process::keep_private()?;
    let tell = |told: Told| {
        let line = serde_json::to_string(&told).expect("it serializes");
        let mut out = io::stdout().lock();
        // Without the daemon there is nobody to tell, and the end of its input ends this.
        let _ = writeln!(out, "{line}").and_then(|()| out.flush());
    };
    let gate = listen(roots, Box::new(tell))?;
    for line in io::stdin().lock().lines() {
        // The line has a key: nothing of it is told.
        match serde_json::from_str::<Order>(&line?) {
            Ok(order) => {
                let allowed = match &order {
                    Order::Allow { id, .. } => Some(*id),
                    _ => None,
                };
                gate.order(order);
                if let Some(id) = allowed {
                    (gate.tell)(Told::Allowed { id });
                }
            }
            Err(_) => eprintln!("skyarchd: gateway: an order it doesn't know"),
        }
    }
    Ok(())
}

/// Starts to listen, on threads of its own.
fn listen(roots: Roots, tell: Tell) -> io::Result<Arc<Gate>> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    let gate = Arc::new(Gate {
        given: Mutex::default(),
        changed: Condvar::new(),
        port,
        roots,
        tell,
        open: AtomicUsize::new(0),
    });
    (gate.tell)(Told::Port(port));
    let serving = gate.clone();
    thread::Builder::new()
        .name("gateway".into())
        .spawn(move || {
            for client in listener.incoming() {
                let Ok(client) = client else {
                    // Too many open files: they become fewer.
                    thread::sleep(LOOK);
                    continue;
                };
                let one = Connection::of(&serving);
                let started = thread::Builder::new().spawn(move || {
                    let gate = one.0.clone();
                    if gate.open.load(Ordering::SeqCst) > CONNECTIONS {
                        http::refuse(&client, Bad(503, "too many at once"));
                    } else if let Err(bad) = gate.answer(&client) {
                        eprintln!("skyarchd: gateway: {} {}", bad.0, bad.1);
                        http::refuse(&client, bad);
                    }
                    drop(one);
                });
                drop(started);
            }
        })?;
    Ok(gate)
}

/// Counts as open until dropped.
struct Connection(Arc<Gate>);

impl Connection {
    fn of(gate: &Arc<Gate>) -> Connection {
        gate.open.fetch_add(1, Ordering::SeqCst);
        Connection(gate.clone())
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.0.open.fetch_sub(1, Ordering::SeqCst);
    }
}

const ENDED: Bad = Bad(401, "no such token");
const REFUSED: Bad = Bad(401, "the service refused the key");
const NO_MORE: Bad = Bad(403, "the person wants no more requests in this run");

impl Gate {
    fn given(&self) -> MutexGuard<'_, HashMap<u32, Given>> {
        self.given.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn order(&self, order: Order) {
        let mut given = self.given();
        match order {
            Order::Allow { id, grant } => {
                let left = grant.requests;
                let new = Given {
                    grant,
                    pid: None,
                    left,
                    asked: false,
                    heard: false,
                    over: None,
                };
                given.insert(id, new);
            }
            Order::Bind { id, pid } => {
                if let Some(one) = given.get_mut(&id) {
                    one.pid = Some(pid);
                }
            }
            Order::More { id, requests } => {
                if let Some(one) = given.get_mut(&id) {
                    one.left = requests;
                    one.asked = false;
                    one.over.take_if(|over| *over == Over::NoMore);
                }
            }
            Order::NoMore { id } => {
                if let Some(one) = given.get_mut(&id) {
                    one.over.get_or_insert(Over::NoMore);
                }
            }
            Order::End { id } => {
                given.remove(&id);
            }
        }
        drop(given);
        self.changed.notify_all();
    }

    /// Answers the one request of a connection, or says why not.
    fn answer(&self, client: &TcpStream) -> Result<(), Bad> {
        let request = Request::read(client)?;
        // A page in the browser says who it is; and one whose own name leads here (DNS rebinding) asks for
        // that name.
        if request.is_of_a_page() {
            return Err(Bad(403, "web pages can't ask"));
        }
        if request.header("host") != Some(&format!("127.0.0.1:{}", self.port)) {
            return Err(Bad(403, "not by this name"));
        }
        let id = self.token(&request)?;
        let grant = self.of_its_process(id, client)?;
        if !http::is_for(grant.speaks, &request.method, &request.path, &grant.model) {
            return Err(Bad(404, "only what asks the model"));
        }
        let body = request.body(client)?;
        if grant.speaks != Speaks::Gemini && !http::names(&body, &grant.model) {
            return Err(Bad(403, "this run is for another model"));
        }
        self.count(id, client)?;
        let outcome = upstream::pass(client, &request, &body, &grant, &self.roots)?;
        let mut given = self.given();
        let Some(one) = given.get_mut(&id) else {
            return Ok(());
        };
        let told = match outcome {
            Outcome::KeyRefused => (one.over.replace(Over::KeyRefused) != Some(Over::KeyRefused))
                .then_some(Told::KeyRefused { id }),
            Outcome::Answered => {
                (!std::mem::replace(&mut one.heard, true)).then_some(Told::Spoken { id })
            }
            // Nor every one has this beside.
            Outcome::NoSuchAddress if request.path.contains("/count_tokens") => None,
            Outcome::NoSuchAddress => {
                (!std::mem::replace(&mut one.heard, true)).then_some(Told::NotSpoken { id })
            }
            Outcome::Failed => None,
        };
        drop(given);
        if let Some(told) = told {
            (self.tell)(told);
        }
        Ok(())
    }

    /// The grant that the request's token is of. All are compared, in the same time whatever it is.
    fn token(&self, request: &Request) -> Result<u32, Bad> {
        let token = request.token().ok_or(ENDED)?.as_bytes();
        let mut found = None;
        for (id, one) in self.given().iter() {
            if bool::from(one.grant.token.as_bytes().ct_eq(token)) {
                found = Some(*id);
            }
        }
        found.ok_or(ENDED)
    }

    /// The grant `id`, if `client` is its process or one that this started.
    fn of_its_process(&self, id: u32, client: &TcpStream) -> Result<Grant, Bad> {
        let until = Instant::now() + BOUND_WITHIN;
        let mut given = self.given();
        let (grant, pid) = loop {
            let one = given.get(&id).ok_or(ENDED)?;
            if let Some(pid) = one.pid {
                break (one.grant.clone(), pid);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Bad(403, "a process of its own is missing"));
            }
            given = self
                .changed
                .wait_timeout(given, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        };
        drop(given);
        if process::is_of(client, pid) {
            Ok(grant)
        } else {
            Err(Bad(403, "a token of another process"))
        }
    }

    /// Takes one of the requests of `id`; without any left it waits for the person's word, for as long as
    /// the agent does.
    fn count(&self, id: u32, client: &TcpStream) -> Result<(), Bad> {
        let mut given = self.given();
        loop {
            let one = given.get_mut(&id).ok_or(ENDED)?;
            match one.over {
                Some(Over::KeyRefused) => return Err(REFUSED),
                Some(Over::NoMore) => return Err(NO_MORE),
                None => {}
            }
            if one.left > 0 {
                one.left -= 1;
                return Ok(());
            }
            let tell = !std::mem::replace(&mut one.asked, true);
            if tell {
                drop(given);
                (self.tell)(Told::UsedUp { id });
                given = self.given();
                continue;
            }
            given = self
                .changed
                .wait_timeout(given, LOOK)
                .unwrap_or_else(|e| e.into_inner())
                .0;
            if process::has_left(client) {
                return Err(Bad(408, "the agent no longer waits"));
            }
        }
    }
}

#[cfg(test)]
mod tests;
